//! 默认 Agent 外层循环：P → R → E，直至结束。
//!
//! 迭代开头守卫、上下文准备、工具表选择与反思分支拆到私有辅助，以降低 `run_agent_outer_loop` 圈复杂度。
//! 单次迭代体为 [`run_outer_loop_single_iteration`]，结束去向由 [`OuterLoopIterationExit`] 显式表达（替代仅依赖 `break`/`continue` 读懂控制流）。

use std::sync::Arc;
use std::sync::atomic::Ordering;

use log::debug;

use super::check_abort::check_abort;

use crate::agent::per_coord::PerCoordinator;
use crate::agent::turn_budget::TurnBudgetDeny;
use crate::sse::{
    SsePayload, TurnSegmentEndBody, TurnSegmentStartBody, send_sse_control_payload_optional,
};
use crate::types::{
    Message, USER_CANCELLED_FINISH_REASON, is_execution_constraint_ephemeral_system,
};

use super::outer_loop_reflect::{
    map_reflect_outcome_to_branch_ctl, outer_loop_inject_missing_final_answer_feedback_after_tools,
    outer_loop_inject_truncated_feedback_after_tools,
};
use super::turn_completion::{
    redundant_tool_names_for_log, turn_early_stop_allowed_with_judge,
    turn_redundant_tools_after_completion_allowed,
};
use crate::agent::agent_turn::errors::{AgentTurnSubPhase, RunAgentTurnError, TurnAbortReason};
use crate::agent::agent_turn::execute_tools::{
    ExecuteToolsBatchOutcome, WebExecuteCtx, per_execute_tools_web,
};
use crate::agent::agent_turn::params::{OuterLoopPlanCallModelRole, RunLoopParams};
use crate::agent::agent_turn::plan::{PerPlanCallModelParams, per_plan_call_model_retrying};
use crate::agent::agent_turn::policy::outer_loop_driver::OuterLoopDriver;
use crate::agent::agent_turn::policy::outer_loop_fsm::{
    OuterLoopIterationExit, OuterLoopIterationPhase, ReflectBranchCtl,
};
use crate::agent::agent_turn::policy::outer_loop_iteration_reduce::{
    outer_loop_iteration_exit_from_reflect_reduce, reduce_outer_loop_post_tools_exit_with_feedback,
};
use crate::agent::agent_turn::reflect::ReflectOnAssistantOutcome;
use crate::agent::agent_turn::reflect::per_reflect_after_assistant;
use crate::cm_agent::step_executor_policy::filter_tool_defs_for_executor_kind;
use crate::cm_agent::task_state::{
    TaskBudgetSnapshot, TaskEvidenceRef, TaskPauseReason, TaskState, TaskStateStore,
};

/// 预算拒绝 → 回合错误：统一映射为 [`RunAgentTurnError::TurnBudgetExhausted`]，原因由 `deny` 携带。
///
/// 不按原因分变体：对外码 / HTTP 状态 / 用户文案的分流集中在 `errors.rs` 一处，调用方只需知道
/// 「这是预算耗尽」（`delegation` 就是这种视角）。
///
/// 独立成纯函数以便单测映射：`check_shared_turn_budget` 依赖 `RunLoopParams`（字段繁多、含运行期状态）不便构造。
fn turn_budget_deny_to_turn_error(
    deny: TurnBudgetDeny,
    cfg: &crate::cm_config::TurnBudgetConfig,
) -> RunAgentTurnError {
    RunAgentTurnError::TurnBudgetExhausted {
        phase: AgentTurnSubPhase::Planner,
        deny,
        message: deny.user_message(cfg),
    }
}

fn check_shared_turn_budget(p: &RunLoopParams<'_>) -> Result<(), RunAgentTurnError> {
    let cfg = &p.ctx.core.cfg.turn_budget;
    let autonomy = &p.ctx.core.cfg.autonomy;
    let caps = crate::agent::turn_budget::CumulativeCaps {
        llm_calls: autonomy.max_cumulative_llm_calls,
        tokens: autonomy.max_cumulative_tokens,
        secs: autonomy.max_cumulative_secs,
    };
    // 两组上限**严格分开**：单轮用本回合增量、累计用累计值。若把它们混用，
    // 「开 autonomy」就会静默改写 `max_turn_*` 的语义（见 `CumulativeCaps` 文档）。
    // 依次判、谁先触发用谁的原因；组合逻辑收在 `deny_llm_call_or_cumulative`，
    // 由单测钉住「单轮已拒 + 累计未设上限（默认全 0）**不得**被吞掉」。
    let verdict = p.turn.turn_budget.deny_llm_call_or_cumulative(cfg, &caps);
    if let Err(deny) = verdict {
        // 暂停信号：**无条件**置位。它是回合事实（预算耗尽就是耗尽），与 `autonomy_enabled`
        // 无关；C 步据此决定要不要续跑，开关判断留在那里（见设计文档判据 6）。
        if let Ok(mut slot) = p.turn.paused_reason.lock() {
            *slot = Some(TaskPauseReason::from(deny));
        }
        // 落盘是**旁路**：即使写盘失败，回合仍按原语义中止（见 `cm_agent::task_state` 模块文档）。
        record_budget_paused(p, deny);
        return Err(turn_budget_deny_to_turn_error(deny, cfg));
    }
    Ok(())
}

/// 预算耗尽时把「到哪一步」落盘（`#1386` S2 / `#1455` A 步）。
///
/// **不做续跑**：这里只写 `.crabmate/tasks/<scope>.json`，没有任何消费者据此发起新回合。
///
/// 三条保守取舍：
/// 1. `autonomy_enabled = false`（默认）或工作区未设置 ⇒ 立即返回，**零 IO**；
/// 2. 无会话作用域 id ⇒ 不落盘：没有作用域，「续跑哪一条」就没有定义；
/// 3. IO / 序列化失败只 `warn`，**绝不**升级为回合错误——落盘不参与回合成败判定。
fn record_budget_paused(p: &RunLoopParams<'_>, deny: TurnBudgetDeny) {
    let agent_cfg = p.ctx.core.cfg.as_ref();
    if !agent_cfg.autonomy.enabled || !p.ctx.core.workspace_is_set {
        return;
    }
    // 作用域 id 复用记忆作用域（`conversation_id` 或 CLI 的固定 `cli`）：它与「会话」同源，
    // 也是续跑时唯一需要的定位键。B 步若需要更严格的会话身份，再提升为独立字段。
    let Some(scope_id) = p.ctx.attach.long_term_memory_scope_id.as_deref() else {
        return;
    };
    let Some(goal) = last_user_goal(p.turn.messages_buf) else {
        return;
    };
    // 累计口径 vs 本次增量（`#1455` B 步）：注入跨回合起点后，`turn_budget` 的读数
    // **本身就是累计值**，所以「本回合用了多少」必须减去起点。
    let base = p.turn.turn_budget.spent_base();
    let cumulative = TaskBudgetSnapshot {
        llm_calls: p.turn.turn_budget.llm_calls(),
        outer_loop_iterations: p.turn.turn_budget.outer_loop_iterations(),
        estimated_tokens: p.turn.turn_budget.estimated_tokens(),
        elapsed_secs: p.turn.turn_budget.elapsed_secs(),
    };
    let this_turn = TaskBudgetSnapshot {
        llm_calls: cumulative.llm_calls.saturating_sub(base.llm_calls),
        outer_loop_iterations: cumulative.outer_loop_iterations,
        estimated_tokens: cumulative
            .estimated_tokens
            .saturating_sub(base.estimated_tokens),
        elapsed_secs: cumulative.elapsed_secs.saturating_sub(base.elapsed_secs),
    };
    // `#1496`：把「本会话被工具写过的路径」一并落盘。来源与 `SubTaskReport.key_paths` 同源
    // （changelist 的 `record_mutation` 累积），不解析工具入参——那条路每加一个写工具就要
    // 同步一次提取器。未启用 changelist / 工作区未设置 ⇒ 空列表（fail-open，与其它字段同口径）。
    let files = crate::context::agent_turn_prep::workspace_changelist_for_turn(
        agent_cfg,
        &p.ctx.obs.process_handles,
        Some(scope_id),
    )
    .map(|changelist| changelist.touched_paths())
    .unwrap_or_default();
    let state = TaskState::new_paused(
        scope_id,
        &goal,
        TaskPauseReason::from(deny),
        this_turn,
        task_evidence_refs(p.turn.messages_buf),
    )
    .with_cumulative(cumulative)
    .with_files(files);
    let store = TaskStateStore::new(p.ctx.core.effective_working_dir, &agent_cfg.autonomy);
    match store.save(&state) {
        Ok(path) => debug!(
            target: "crabmate::autonomy",
            "paused task state written: {} (reason={})",
            path.display(),
            state.pause_reason.as_str()
        ),
        Err(e) => log::warn!(
            target: "crabmate::autonomy",
            "paused task state write failed (turn outcome unaffected): {e}"
        ),
    }
}

/// 最后一条**真实**用户输入即任务目标。
///
/// 跳过 UI 分隔线与空正文：它们是回合分隔标记，不是任务描述；把它当目标写进状态文件
/// 会让续跑（C 步）拿到一堆没意义的分隔符。
fn last_user_goal(messages: &[Message]) -> Option<String> {
    messages
        .iter()
        .rev()
        .filter(|m| {
            m.role == "user"
                && !crate::cm_types::is_chat_ui_separator(m)
                // **运行时注入**的 user 消息（暂停摘要 / 续跑指令 / LTM / 变更集 / 上下文摘要…）
                // 不是用户目标：取到它们会让 `goal` 自我嵌套（续跑回合把上一份摘要当新目标抄进去），
                // 真机验证 2026-12-18 实测。
                && !crate::cm_types::server_injected_user::is_server_injected_user_message(m)
        })
        .filter_map(|m| crate::cm_types::message_content_as_str(&m.content))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

/// 把本回合工具消息归一为**证据指针**（id / 工具 / 成败 / 退出码）。
///
/// 复用第 ① 层 [`EvidenceSet`](crate::agent::agent_turn::policy::task_level_evidence::EvidenceSet)：
/// `paused` 状态里的 `ev_N` 必须与判定层看到的是同一套 id，否则续跑时回引会对不上。
/// **不带输出正文**——见 `cm_agent::task_state` 不变量 1。
fn task_evidence_refs(messages: &[Message]) -> Vec<TaskEvidenceRef> {
    crate::agent::agent_turn::policy::task_level_evidence::EvidenceSet::collect(messages)
        .items()
        .iter()
        .map(|e| TaskEvidenceRef {
            id: e.id.clone(),
            kind: e.kind.as_str().to_string(),
            tool: e.tool.clone(),
            ok: e.ok,
            exit_code: e.exit_code,
        })
        .collect()
}

fn outer_loop_iteration_guard(p: &RunLoopParams<'_>) -> Result<(), RunAgentTurnError> {
    let max_iter = crate::agent::turn_budget::DEFAULT_MAX_OUTER_LOOP_ITERATIONS;
    if p.turn.turn_budget.outer_loop_iterations_exceeded(max_iter) {
        return Err(RunAgentTurnError::Other {
            phase: AgentTurnSubPhase::Planner,
            message: crate::agent::turn_budget::turn_outer_loop_iterations_limit_user_message(
                max_iter,
            ),
        });
    }
    check_shared_turn_budget(p)?;
    check_abort!(p.ctx.io, AgentTurnSubPhase::Planner);
    Ok(())
}

/// 本轮最终下发的工具定义。持有独立副本，使 Token 预算与请求构造使用同一切片。
struct PlannerRoundTools {
    definitions: Vec<crate::types::Tool>,
}

impl PlannerRoundTools {
    fn as_slice(&self) -> &[crate::types::Tool] {
        &self.definitions
    }
}

fn build_planner_round_tools(p: &RunLoopParams<'_>) -> PlannerRoundTools {
    let mut definitions = match p.turn.turn_planner_hints.step_executor_constraint {
        Some(k) => {
            let mut v = filter_tool_defs_for_executor_kind(
                p.ctx.core.tools_defs,
                p.ctx.core.cfg.as_ref(),
                k,
            );
            if let Some(ref allow) = p.ctx.attach.turn_allowed_tool_names {
                v.retain(|t| {
                    crate::agent_role_turn::tool_allowed_for_turn(
                        t.function.name.as_str(),
                        Some(allow.as_ref()),
                    )
                });
            }
            v
        }
        None => p.ctx.core.tools_defs.to_vec(),
    };
    // 权限等级可见性（S2）：L0 → 空表；L1 → 只留只读正列表内的；L2–L4 → 不裁剪。
    // 与 early-deny 共用策略端口的 `allows_tool`（内部即 `tool_allowed_by_caps`），不留第二套判据。
    let caps = &p.ctx.attach.permission;
    definitions.retain(|t| {
        crate::cm_agent::permission::PolicyEngine::allows_tool(caps, t.function.name.as_str())
    });
    PlannerRoundTools { definitions }
}

async fn outer_loop_prepare_planner_context(
    p: &mut RunLoopParams<'_>,
    per_coord: &mut PerCoordinator,
) -> Result<PlannerRoundTools, RunAgentTurnError> {
    if let Some(hint) = p.turn.take_execution_constraint_hint() {
        p.turn
            .push_message(Message::system_execution_constraint_hint(hint));
    }
    if let Some(ref ltm) = p.ctx.attach.long_term_memory {
        // 长期记忆注入 `retain` 旧条后**插在历史开头**（边界之前）：这一步也要平移边界，
        // 否则默认配置（`long_term_memory_enabled = true`）下边界每回合落后 1 → 写回时把
        // seed 的最后一条当新增再写一遍。
        let len_before = p.turn.messages().len();
        ltm.prepare_messages(
            p.ctx.core.cfg.as_ref(),
            p.ctx.attach.long_term_memory_scope_id.as_deref(),
            p.turn.messages_buffer_mut(),
        );
        p.turn.shift_turn_added_start_after_compaction(len_before);
    }
    let planner_tools = build_planner_round_tools(p);
    p.prepare_turn_messages_for_model(planner_tools.as_slice(), Some(per_coord))
        .await
        .map_err(|e| {
            p.turn
                .retain_messages(|m| !is_execution_constraint_ephemeral_system(m));
            RunAgentTurnError::Other {
                phase: AgentTurnSubPhase::Planner,
                message: e.to_string(),
            }
        })?;
    Ok(planner_tools)
}

async fn outer_loop_reflect_branch(
    p: &mut RunLoopParams<'_>,
    per_coord: &mut PerCoordinator,
    finish_reason: &str,
    msg: &Message,
) -> Result<ReflectBranchCtl, RunAgentTurnError> {
    let outcome = per_reflect_after_assistant(p, per_coord, finish_reason, msg).await;
    if matches!(outcome, ReflectOnAssistantOutcome::UserCancelled) {
        return Err(RunAgentTurnError::TurnAborted {
            phase: crate::agent::agent_turn::AgentTurnSubPhase::Reflect,
            reason: crate::agent::agent_turn::errors::TurnAbortReason::UserCancelled,
        });
    }
    Ok(map_reflect_outcome_to_branch_ctl(p, per_coord, msg, outcome).await)
}

async fn outer_loop_execute_tools_round(
    p: &mut RunLoopParams<'_>,
    per_coord: &mut PerCoordinator,
    msg: &Message,
) -> Result<(), RunAgentTurnError> {
    let tool_calls = msg
        .tool_calls
        .as_ref()
        .ok_or_else(|| RunAgentTurnError::Other {
            phase: AgentTurnSubPhase::Executor,
            message: "无 tool_calls".to_string(),
        })?;
    p.turn.sub_phase = AgentTurnSubPhase::Executor;
    let step_executor_constraint = p.turn.turn_planner_hints.step_executor_constraint;
    let exec_outcome = per_execute_tools_web(
        tool_calls,
        per_coord,
        p.turn.messages_buffer_mut(),
        WebExecuteCtx {
            env: p.ctx.core.env(),
            read_file_turn_cache: p.ctx.attach.read_file_turn_cache.clone(),
            control: p.ctx.io.control.clone(),
            cancel: p.ctx.io.cancel.clone(),
            web_tool_ctx: p.ctx.attach.web_tool_ctx,
            mcp_turn: p.ctx.attach.mcp_turn.as_ref(),
            workspace_changelist: p.ctx.attach.workspace_changelist.as_ref(),
            request_chrome_trace: p.ctx.obs.request_chrome_trace.clone(),
            step_executor_constraint,
            turn_allow: p
                .ctx
                .attach
                .turn_allowed_tool_names
                .as_ref()
                .map(|a| a.as_ref()),
            permission: &p.ctx.attach.permission,
            long_term_memory: p.ctx.attach.long_term_memory.clone(),
            long_term_memory_scope_id: p.ctx.attach.long_term_memory_scope_id.clone(),
            tracing_chat_turn: p.ctx.obs.tracing_chat_turn.clone(),
            request_audit: p.ctx.obs.request_audit.clone(),
            tool_outcome_recorder: Arc::clone(&p.ctx.obs.process_handles.tool_outcome_recorder),
            handler_lookup: p.ctx.obs.process_handles.handler_lookup.clone(),
            sync_default_sandbox_backend: Arc::clone(
                &p.ctx.obs.process_handles.sync_default_sandbox_backend,
            ),
            readonly_tool_ttl_cache: Arc::clone(&p.ctx.obs.process_handles.readonly_tool_ttl_cache),
            tool_job_registry: p.ctx.obs.tool_job_registry.clone(),
        },
    )
    .await;
    if matches!(exec_outcome, ExecuteToolsBatchOutcome::AbortedSse) {
        return Err(RunAgentTurnError::TurnAborted {
            phase: AgentTurnSubPhase::Executor,
            reason: TurnAbortReason::SseDisconnected,
        });
    }
    if let Some(f) = p.ctx.attach.per_flight.as_ref() {
        f.sync_from_per_coord(per_coord);
    }
    Ok(())
}

fn completed_goal_with_redundant_tool_calls(
    p: &mut RunLoopParams<'_>,
    per_coord: &PerCoordinator,
    msg: &Message,
) -> bool {
    let Some(tool_calls) = msg.tool_calls.as_ref().filter(|calls| !calls.is_empty()) else {
        return false;
    };
    // 复用早停门写下的结论：本门是同步路径、拿不到 judge，自判会与早停门给出相反结果（#1415）。
    turn_redundant_tools_after_completion_allowed(
        tool_calls,
        p.turn.messages(),
        per_coord.completion_confirmed(),
    )
}

fn drop_redundant_tool_calls_after_active_goal_completed(p: &mut RunLoopParams<'_>, msg: &Message) {
    let popped = p.turn.pop_message();
    let kept = popped
        .as_ref()
        .filter(|m| m.role == "assistant" && m.tool_calls == msg.tool_calls);
    if let Some(m) = kept {
        let has_body =
            crate::types::message_content_as_str(&m.content).is_some_and(|s| !s.trim().is_empty());
        if has_body {
            let mut without_tools = m.clone();
            without_tools.tool_calls = None;
            p.turn.push_assistant_merging_trailing_empty(without_tools);
        }
    } else if let Some(m) = popped {
        p.turn.push_assistant_merging_trailing_empty(m);
    }
}

/// 非首轮：通知前端结束上一 answer 段并开启新段。
///
/// 只负责分段边界，**不**在此下发 `AssistantAnswerPhase`：该轮是否以及何时进入
/// 正文相，由 `cm_llm` 的 SSE 解析在**该轮首个正文 delta** 时判定
/// （见 `cm_llm::api::sse_parser::ingest_sse_content_from_delta`）。若某轮只有
/// reasoning + tool_calls、没有正文，则不发 phase（正确）；否则提前发会把前端
/// 思维链阶段误推入正文相，使紧随其后的 `reasoning_*` 增量被当作正文渲染。
async fn outer_loop_emit_answer_segment_transition(p: &RunLoopParams<'_>, iteration_count: u32) {
    if iteration_count <= 1 {
        return;
    }
    send_sse_control_payload_optional(
        p.ctx.io.control.out,
        None,
        SsePayload::TurnSegmentEnd {
            end: TurnSegmentEndBody {
                segment_id: format!("seg-model-round-{}", iteration_count - 1),
            },
        },
        "outer_loop::prev_answer_segment_end",
        p.ctx.io.control.sse_encoder.as_ref(),
    )
    .await;
    send_sse_control_payload_optional(
        p.ctx.io.control.out,
        None,
        SsePayload::TurnSegmentStart {
            start: TurnSegmentStartBody {
                segment_id: format!("seg-model-round-{iteration_count}"),
                kind: "answer".to_string(),
                before_tool_call_id: None,
            },
        },
        "outer_loop::new_answer_segment_start",
        p.ctx.io.control.sse_encoder.as_ref(),
    )
    .await;
}

/// 目标已完成且本轮工具均为冗余探针时：丢弃工具调用并停外循环。
fn try_stop_on_completed_goal_redundant_tools(
    p: &mut RunLoopParams<'_>,
    per_coord: &PerCoordinator,
    msg: &Message,
) -> Option<OuterLoopIterationExit> {
    if !completed_goal_with_redundant_tool_calls(p, per_coord, msg) {
        return None;
    }
    let messages = p.turn.messages();
    let goal_preview = crate::types::last_real_user_task_content(messages, false)
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>();
    let redundant_tools = msg
        .tool_calls
        .as_ref()
        .map(|calls| redundant_tool_names_for_log(calls.as_slice()))
        .unwrap_or_default();
    tracing::info!(
        target: "crabmate::agent_turn",
        goal_preview = %goal_preview,
        ?redundant_tools,
        "当前用户目标已有完成证据，静默跳过冗余探针/重复 run_command"
    );
    drop_redundant_tool_calls_after_active_goal_completed(p, msg);
    Some(OuterLoopIterationExit::StopOuterLoop)
}

async fn outer_loop_post_tools_exit(
    p: &mut RunLoopParams<'_>,
    per_coord: &mut PerCoordinator,
    msg: &Message,
    driver: &mut OuterLoopDriver,
    iteration_count: u32,
) -> Result<OuterLoopIterationExit, RunAgentTurnError> {
    driver.record_phase(OuterLoopIterationPhase::ToolsExecute);
    tracing::debug!(
        target: "crabmate::agent_turn",
        outer_loop_fsm = "single_agent_outer",
        outer_loop_step = driver.phase_str(),
        iteration = iteration_count,
        "outer_loop tools execute"
    );
    outer_loop_execute_tools_round(p, per_coord, msg).await?;
    // 「截断 + 工具调用」经 `ProceedToExecuteTools` 跳过 stop-turn 纠偏；
    // 工具结果回到下一轮模型前补注入续写纠偏，并强制继续外循环以消费之。
    let truncated_feedback_injected =
        outer_loop_inject_truncated_feedback_after_tools(p, per_coord);
    let task_level_early_stop = turn_early_stop_allowed_with_judge(p, per_coord).await;
    // #1414：早停放行 ≠ 可以停轮。工具轮的 assistant 往往只带 `tool_calls`、正文为空，
    // 此时 `StopOuterLoop` 会让回合静默结束（收尾层只能回退思维链片段）。先要终答。
    let missing_final_answer_feedback_injected = task_level_early_stop
        && !truncated_feedback_injected
        && outer_loop_inject_missing_final_answer_feedback_after_tools(p, per_coord);
    if task_level_early_stop
        && !truncated_feedback_injected
        && !missing_final_answer_feedback_injected
    {
        tracing::info!(
            target: "crabmate::agent_turn",
            "当前用户目标已有完成证据且允许早停，外循环收敛停轮"
        );
    }
    Ok(reduce_outer_loop_post_tools_exit_with_feedback(
        truncated_feedback_injected,
        missing_final_answer_feedback_injected,
        task_level_early_stop,
    ))
}

async fn outer_loop_call_planner_and_push(
    p: &mut RunLoopParams<'_>,
    planner_tools: &[crate::types::Tool],
    exec_api_base: Option<&str>,
    exec_api_key: Option<&str>,
) -> Result<(Message, String), RunAgentTurnError> {
    let provider_usage = std::sync::Arc::clone(&p.turn.provider_usage);
    if let Ok(mut slot) = provider_usage.lock() {
        *slot = None;
    }
    let (msg, finish_reason) = per_plan_call_model_retrying(PerPlanCallModelParams {
        llm_backend: p.ctx.core.llm_backend,
        client: p.ctx.core.client,
        api_key: p.ctx.core.api_key,
        cfg: p.ctx.core.cfg.as_ref(),
        tools_defs: planner_tools,
        messages: p.turn.messages(),
        out: p.ctx.io.control.out,
        no_stream: p.ctx.io.no_stream,
        cancel: p.ctx.io.cancel.as_deref(),
        temperature_override: p.turn.temperature_override,
        seed_override: p.turn.seed_override,
        request_chrome_trace: p.ctx.obs.request_chrome_trace.clone(),
        model_override: p.effective_model(),
        executor_api_base: exec_api_base,
        executor_api_key: exec_api_key,
        turn_budget: Some(&p.turn.turn_budget),
        provider_usage_sink: Some(&provider_usage),
    })
    .await
    .map_err(|e| {
        p.turn
            .retain_messages(|m| !is_execution_constraint_ephemeral_system(m));
        RunAgentTurnError::from_llm(AgentTurnSubPhase::Planner, e)
    })?;
    p.turn
        .retain_messages(|m| !is_execution_constraint_ephemeral_system(m));
    if let Some(input_tokens) = provider_usage
        .lock()
        .ok()
        .and_then(|usage| usage.as_ref().and_then(|usage| usage.input_tokens))
        && let Some(artifact) = p.turn.model_context_artifacts.last_mut()
    {
        artifact.compaction.provider_input_tokens = Some(input_tokens);
    }
    if let Some(f) = p.ctx.attach.per_flight.as_ref() {
        f.awaiting_plan_rewrite_model
            .store(false, Ordering::Relaxed);
        // 层 1：记录本轮最后一次 assistant 输出是否为截断，供 `stream_ended` 终态区分。
        f.last_assistant_finish_truncated.store(
            crate::types::llm_finish_reason_is_truncation(&finish_reason),
            Ordering::Relaxed,
        );
    }
    debug!(
        target: "crabmate",
        "模型轮次输出 finish_reason={} message_count_before_push={} assistant_preview={}",
        finish_reason,
        p.turn.messages().len(),
        crate::redact::assistant_message_preview_for_log(&msg)
    );
    p.turn.push_assistant_merging_trailing_empty(msg.clone());
    Ok((msg, finish_reason))
}

/// Reflect 后：若已决定退出则 `Some`；否则继续工具阶段时返回 `None`。
async fn outer_loop_reflect_exit_if_any(
    p: &mut RunLoopParams<'_>,
    per_coord: &mut PerCoordinator,
    driver: &mut OuterLoopDriver,
    finish_reason: &str,
    msg: &Message,
    iteration_count: u32,
) -> Result<Option<OuterLoopIterationExit>, RunAgentTurnError> {
    let reflect_ctl = outer_loop_reflect_branch(p, per_coord, finish_reason, msg).await?;
    let reflect_reduce = driver.record_reflect_branch(reflect_ctl);
    driver.record_phase(OuterLoopIterationPhase::ReflectDecided);
    tracing::debug!(
        target: "crabmate::agent_turn",
        outer_loop_fsm = "single_agent_outer",
        outer_loop_step = driver.phase_str(),
        iteration = iteration_count,
        reflect_branch = reflect_reduce.as_str(),
        "outer_loop reflect branch"
    );
    Ok(outer_loop_iteration_exit_from_reflect_reduce(
        reflect_reduce,
    ))
}

/// 执行单次 **P → R →（可选）E** 迭代；返回 [`OuterLoopIterationExit`] 供外层循环决策。
async fn run_outer_loop_single_iteration(
    p: &mut RunLoopParams<'_>,
    per_coord: &mut PerCoordinator,
    driver: &mut OuterLoopDriver,
) -> Result<OuterLoopIterationExit, RunAgentTurnError> {
    outer_loop_iteration_guard(p)?;
    let iteration_count = p.turn.turn_budget.outer_loop_iterations();
    let plan_model_role = OuterLoopPlanCallModelRole::from_outer_loop_iteration(iteration_count);
    p.apply_outer_loop_plan_call_model_role(plan_model_role);
    let (exec_api_base, exec_api_key) = p.plan_call_executor_endpoint_cloned();

    driver.record_phase(OuterLoopIterationPhase::IterationEnter);
    tracing::debug!(
        target: "crabmate::agent_turn",
        outer_loop_fsm = "single_agent_outer",
        outer_loop_step = driver.phase_str(),
        iteration = iteration_count,
        use_executor_model = p.turn.use_executor_model,
        outer_loop_plan_model_role = plan_model_role.as_trace_str(),
        "outer_loop iteration enter"
    );
    p.turn.sub_phase = AgentTurnSubPhase::Planner;
    if let Some(ref t) = p.ctx.obs.tracing_chat_turn {
        t.on_outer_loop_iteration();
    }

    let planner_tools = outer_loop_prepare_planner_context(p, per_coord).await?;

    driver.record_phase(OuterLoopIterationPhase::PrepareContextDone);
    tracing::debug!(
        target: "crabmate::agent_turn",
        outer_loop_fsm = "single_agent_outer",
        outer_loop_step = driver.phase_str(),
        iteration = iteration_count,
        "outer_loop planner context prepared"
    );

    outer_loop_emit_answer_segment_transition(p, iteration_count).await;

    let (msg, finish_reason) = outer_loop_call_planner_and_push(
        p,
        planner_tools.as_slice(),
        exec_api_base.as_deref(),
        exec_api_key.as_deref(),
    )
    .await?;

    driver.record_phase(OuterLoopIterationPhase::AfterPlannerModel);
    tracing::debug!(
        target: "crabmate::agent_turn",
        outer_loop_fsm = "single_agent_outer",
        outer_loop_step = driver.phase_str(),
        iteration = iteration_count,
        finish_reason = finish_reason.as_str(),
        "outer_loop assistant pushed"
    );

    if finish_reason == USER_CANCELLED_FINISH_REASON {
        let exit = OuterLoopIterationExit::StopOuterLoop;
        driver.record_iteration_exit(exit);
        return Ok(exit);
    }

    if let Some(exit) = outer_loop_reflect_exit_if_any(
        p,
        per_coord,
        driver,
        finish_reason.as_str(),
        &msg,
        iteration_count,
    )
    .await?
    {
        driver.record_iteration_exit(exit);
        return Ok(exit);
    }

    if let Some(exit) = try_stop_on_completed_goal_redundant_tools(p, per_coord, &msg) {
        driver.record_iteration_exit(exit);
        return Ok(exit);
    }

    let exit = outer_loop_post_tools_exit(p, per_coord, &msg, driver, iteration_count).await?;
    driver.record_iteration_exit(exit);
    Ok(exit)
}

pub(crate) async fn run_agent_outer_loop(
    p: &mut RunLoopParams<'_>,
    per_coord: &mut PerCoordinator,
) -> Result<(), RunAgentTurnError> {
    let mut driver = OuterLoopDriver::new();
    loop {
        p.turn.turn_budget.record_outer_loop_iteration();
        let exit = run_outer_loop_single_iteration(p, per_coord, &mut driver).await?;
        let iteration_count = p.turn.turn_budget.outer_loop_iterations();
        tracing::debug!(
            target: "crabmate::agent_turn",
            outer_loop_fsm = "single_agent_outer",
            outer_loop_iteration_exit = exit.as_trace_str(),
            outer_loop_last_reflect = driver
                .last_reflect_branch()
                .map(|c| c.as_trace_str())
                .unwrap_or("none"),
            iteration = iteration_count,
            "outer_loop iteration exit decision"
        );
        match exit {
            OuterLoopIterationExit::ContinueNextIteration => {}
            OuterLoopIterationExit::StopOuterLoop => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{OuterLoopIterationExit, turn_budget_deny_to_turn_error};
    use crate::agent::agent_turn::errors::{AgentTurnSubPhase, RunAgentTurnError};
    use crate::agent::agent_turn::policy::completion_suppression::{
        tool_call_is_redundant_after_completion, tool_calls_are_redundant_after_completion,
    };
    use crate::agent::turn_budget::{
        TurnBudgetDeny, turn_llm_calls_limit_user_message, turn_tokens_limit_user_message,
        turn_wall_clock_limit_user_message,
    };
    use crate::types::{FunctionCall, ToolCall};

    /// 三种预算原因映射到**同一个**变体，原因由 `deny` 携带、消息来自 `deny.user_message`。
    ///
    /// 这条用例同时钉住「新增预算维度不必改本函数」：循环遍历 `TurnBudgetDeny` 全部分支。
    #[test]
    fn turn_budget_deny_maps_every_reason_to_budget_exhausted() {
        let mut cfg = crate::cm_config::load_config(None).expect("embed default config");
        cfg.turn_budget.max_turn_duration_seconds = 33;
        cfg.turn_budget.max_llm_calls_per_turn = 7;
        cfg.turn_budget.max_turn_tokens = 4096;
        for (deny, expected_message) in [
            (
                TurnBudgetDeny::WallClock,
                turn_wall_clock_limit_user_message(33),
            ),
            (
                TurnBudgetDeny::LlmCalls,
                turn_llm_calls_limit_user_message(7),
            ),
            (TurnBudgetDeny::Tokens, turn_tokens_limit_user_message(4096)),
        ] {
            match turn_budget_deny_to_turn_error(deny, &cfg.turn_budget) {
                RunAgentTurnError::TurnBudgetExhausted {
                    phase,
                    deny: got,
                    message,
                } => {
                    assert_eq!(phase, AgentTurnSubPhase::Planner);
                    assert_eq!(got, deny, "原因必须原样透传");
                    assert_eq!(message, expected_message);
                }
                other => panic!("{deny:?} 应映射为 TurnBudgetExhausted，实际：{other:?}"),
            }
        }
    }

    #[test]
    fn outer_loop_iteration_exit_trace_str_stable() {
        assert_eq!(
            OuterLoopIterationExit::ContinueNextIteration.as_trace_str(),
            "continue_next_iteration"
        );
        assert_eq!(
            OuterLoopIterationExit::StopOuterLoop.as_trace_str(),
            "stop_outer_loop"
        );
    }

    /// 任务目标取**最后一条非空 user 正文**：更早的 user 可能是既有上下文的一部分，
    /// 空正文（`""` 占位）与 UI 分隔线都不是任务描述。
    #[test]
    fn last_user_goal_takes_the_latest_non_empty_user_text() {
        use crate::types::Message;

        let messages = vec![
            Message::user_only("第一轮目标"),
            Message::assistant_only("中间回复"),
            Message::user_only("   "),
            Message::user_only("最终目标"),
        ];
        assert_eq!(
            super::last_user_goal(&messages).as_deref(),
            Some("最终目标")
        );

        let blank = vec![Message::user_only("   ")];
        assert_eq!(super::last_user_goal(&blank), None);
        assert_eq!(super::last_user_goal(&[]), None);
    }

    /// 运行时注入的 user 消息**不是**用户目标：取到它们会让 `TaskState.goal` 自我嵌套
    /// （续跑回合把上一份暂停摘要当新目标抄进去）。真机验证 2026-12-18 实测。
    #[test]
    fn last_user_goal_skips_server_injected_user_messages() {
        use crate::types::Message;

        let messages = vec![
            Message::user_only("真实目标"),
            Message::user_server_injection(
                crate::cm_types::CRABMATE_PAUSED_TASK_NAME,
                "[任务上下文] … 目标：真实目标",
            ),
            Message::user_server_injection(
                crate::cm_types::CRABMATE_AUTO_RESUME_NAME,
                "继续上次未完成的任务",
            ),
        ];
        assert_eq!(
            super::last_user_goal(&messages).as_deref(),
            Some("真实目标")
        );
    }

    fn tc(name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: "call_1".into(),
            typ: "function".into(),
            function: FunctionCall {
                name: name.into(),
                arguments: arguments.into(),
            },
        }
    }

    #[test]
    fn completed_gate_marks_readonly_probe_tools_redundant() {
        let calls = vec![
            tc("read_file", r#"{"path":"README.md"}"#),
            tc(
                "run_command",
                r#"{"command":"ls","args":["-lh","target/bin/app"]}"#,
            ),
        ];
        assert!(tool_calls_are_redundant_after_completion(&calls));
    }

    #[test]
    fn completed_gate_marks_run_probe_commands_redundant() {
        assert!(tool_call_is_redundant_after_completion(&tc(
            "run_command",
            r#"{"command":"bash","args":["-c","cd app && ./bin/app --help"]}"#,
        )));
        assert!(tool_call_is_redundant_after_completion(&tc(
            "run_command",
            r#"{"command":"bash","args":["-c","timeout 30 ./bin/app 2>&1"]}"#,
        )));
        assert!(tool_call_is_redundant_after_completion(&tc(
            "run_command",
            r#"{"command":"stat","args":["target/bin/app"]}"#,
        )));
    }

    #[test]
    fn completed_gate_marks_search_family_probe_tools_redundant() {
        // 查找类（#1204）：与列举/读取同族，完成证据齐备时同样算冗余探针。
        assert!(tool_call_is_redundant_after_completion(&tc(
            "glob_files",
            r#"{"pattern":"**/*.rs"}"#,
        )));
        assert!(tool_call_is_redundant_after_completion(&tc(
            "search_in_files",
            r#"{"pattern":"TODO"}"#,
        )));
    }

    #[test]
    fn completed_gate_does_not_mark_new_build_command_redundant() {
        let calls = vec![tc(
            "run_command",
            r#"{"command":"make","args":["arch=Linux_Serial","-C","hpcg"]}"#,
        )];
        assert!(!tool_calls_are_redundant_after_completion(&calls));
    }
}
