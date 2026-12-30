//! 单轮 Agent 循环的步骤拆分：与「规划–执行–反思」命名对齐的调用边界（P/E/R）。
//!
//! **命名说明**：此处的 **P（Plan）** 指「向模型要本轮输出」——即一次 `llm::complete_chat_retrying`（内部 `llm::api::stream_chat`），由模型产出正文或 `tool_calls`，
//! **不是**独立的符号规划器。**E** 为执行工具；**R** 为终答阶段是否满足结构化规划等（见 `per_coord::after_final_assistant`）。
//!
//! 被 crate 根 [`crate::run_agent_turn`]（Web/CLI）与 Axum handler 共用。
//!
//! **目录分组**：
//! - `turn_loop`：外循环 IO、分发、完成纠偏包装
//! - `plan_reflect`：P / R / 回合起点 Act 启发式
//! - `host`：工具执行宿主、`RunLoopParams`、TurnSink、错误类型
//! - `policy`：外循环 FSM / 完成判定核等**纯逻辑**（不触 IO；只依赖 `cm_agent` 的纯类型）
//!
//! `policy/*` 经本文件的同名再导出，保持 `crate::agent::agent_turn::…` 既有路径可用。
//!
//! **与 `llm` 的边界**：本目录内对模型的调用须经 **`llm::complete_chat_retrying`**（见 **`docs/开发文档.md`**「`agent_turn` 与 `llm`：唯一入口与禁止事项」）；**禁止**直接调用 **`llm::api::stream_chat`**。
//!
//! **编排接线**：回合模式分发见 **`run_dispatch`**；ReAct driver 见 **`react_turn`**；主文件保留入口日志、分隔线、`PerCoordinator` 构造与分支调用。

use log::debug;
use tracing::info;

use crate::agent::per_coord::{PerCoordinator, PerCoordinatorInit};

use self::orchestration_entry::{TurnOrchestrationTransition, log_orchestration_transition};

pub(crate) mod host;
pub(crate) mod plan_reflect;
/// 纯逻辑（FSM / reduce / 完成判定核）：不触 IO，只依赖 `cm_agent` 的纯类型。
///
/// 与迁移前 `#[doc(hidden)] pub mod cm_agent::agent_turn` 保持等价可见性 —— 公开可达但不进 rustdoc。
#[doc(hidden)]
pub mod policy;
pub(crate) mod turn_loop;

// ---- 稳定模块路径（对外 / `$crate::agent::agent_turn::…`）----
pub(crate) use host::{errors, execute, execute_tools, params, run_command_dedupe, turn_sink};
pub(crate) use plan_reflect::{intent, plan, reflect};
pub(crate) use policy::orchestration_entry;
pub(crate) use turn_loop::run_dispatch;
#[allow(unused_imports)] // 测试与文档链接：`crate::agent::agent_turn::turn_completion`
pub(crate) use turn_loop::turn_completion;

// 供 crate 内其它模块与文档链接；本文件自身不直接使用这些符号。
pub(crate) use errors::{AgentTurnJobOutcomeKind, AgentTurnSubPhase, RunAgentTurnError};
#[allow(unused_imports)]
pub(crate) use execute::tool_execution_host::{
    CrabmateParallelToolDispatch, ParallelHttpFetchParams,
};
#[allow(unused_imports)]
pub(crate) use execute_tools::{
    ExecuteToolsBatchOutcome, WebExecuteCtx, per_execute_tools_web, sse_sender_closed,
};
pub(crate) use intent::intent_at_turn_start;
pub(crate) use params::{
    RunLoopAttach, RunLoopCore, RunLoopCtx, RunLoopIo, RunLoopObs, RunLoopParams, RunLoopTurnState,
    TurnPlannerHints,
};
#[allow(unused_imports)]
pub(crate) use plan::{PerPlanCallModelParams, per_plan_call_model_retrying};
#[allow(unused_imports)]
pub(crate) use policy::messages::push_assistant_merging_trailing_empty_placeholder;
#[allow(unused_imports)]
pub(crate) use reflect::{ReflectOnAssistantOutcome, per_reflect_after_assistant};
pub(crate) use turn_sink::TurnControlSink;

#[cfg(test)]
mod http_sse_failure_path_golden;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turn_route_decision_golden;

pub(crate) async fn run_agent_turn_common(
    p: &mut RunLoopParams<'_>,
) -> Result<(), RunAgentTurnError> {
    debug!(
        target: "crabmate",
        "run_agent_turn 开始 message_count={} messages_revision={} last_user_preview={} work_dir={}",
        p.turn.messages().len(),
        p.turn.messages_buffer_revision(),
        crate::redact::last_user_message_preview_for_log(p.turn.messages()),
        p.ctx.core.effective_working_dir.display()
    );
    p.turn.insert_separator_after_last_user_for_turn();

    log_orchestration_transition(TurnOrchestrationTransition::EnterCommon, None, &[]);
    info!(
        target: "crabmate::agent_turn",
        session_mode = %p.ctx.attach.session_mode,
        "run_agent_turn_common enter"
    );

    let mut per_coord = PerCoordinator::new(PerCoordinatorInit {
        // `#1660` 切片 A：Plan 回合要求终答带结构化计划（`never` 时不要求、耗尽降级）。
        plan_mode_active: p.ctx.attach.session_mode == crate::cm_types::SessionMode::Plan,
        ..PerCoordinatorInit::from_agent_config(p.ctx.core.cfg.as_ref())
    });

    // `#1660`：收尾阶段（`chat_job_queue::plan_artifact_sse`）要读本回合**生效**的
    // `session_mode`，而它只在编排层拿得到 —— 经 flight 镜像，与 `completion_verdict` 同一通道。
    if let Some(flight) = p.ctx.attach.per_flight.as_ref() {
        flight.set_session_mode(p.ctx.attach.session_mode);
    }

    log_orchestration_transition(TurnOrchestrationTransition::DispatchReAct, None, &[]);
    let res = run_dispatch::dispatch_react_turn(p, &mut per_coord).await;
    // #1472：把完成判定第 ② 层的**结构化结论**搬到本回合共享镜像，供 `stream_finish`
    // 决定 `stream_ended.reason`。放在这里而不是判定处，是因为 `PerCoordinator` 是本函数
    // 的局部变量，而消费方在 `chat_job_queue`，只认识 `PerTurnFlight`。
    // 这里用 `let res = …` 接住结果，所以 **`Ok` 与 `Err` 两条路径都会执行这次搬运**；
    // 失败回合的终态走 SSE error 帧、不读本字段（`stream_job_outcome_after_agent_turn`
    // 的 `Err` 分支），写入因此无害。无 flight（CLI 路径）时写入被跳过，
    // 消费方本来就按 fail-open 处理。
    if let Some(flight) = p.ctx.attach.per_flight.as_ref() {
        flight.set_completion_verdict(per_coord.take_completion_verdict());
    }
    res
}
