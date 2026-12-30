//! 终答 `agent_reply_plan` v1 门控：**显式状态 / 路由** 表述 `(FinalPlanGatePhase, FinalPlanGateEvent) → 终端路由`
//! （见 `docs/design/per_state_machine_consolidation.md`）。
//! **不**修改 `messages`；侧向语义 LLM 仍由调用方在收到 `StopTurnPendingPlanConsistencyLlm` 后执行。
//!
//! 入口为 [`run_final_plan_gate`]：先根据配置解析相位，再对单次事件做一步转移。
//! 侧向 LLM 完成后经 [`run_final_plan_gate_semantic_completed`]（对应设计稿中的 **`PendingSemanticLlm`** 相位的一步转移）。

use crate::cm_agent::plan_artifact::{self, AgentReplyPlanV1};
use crate::cm_agent::plan_rewrite;
use crate::cm_agent::plan_semantic::PlanSemanticLlmOutcome;
use crate::cm_config::AgentConfig;
use crate::cm_types::Message;

use super::final_plan_gate_context::{FinalPlanGateContext, build_final_plan_gate_context};
use super::final_plan_gate_reason::FinalPlanGateDecisionReason;
#[cfg_attr(not(test), expect(unused_imports, reason = "仅用于 #[cfg(test)]"))]
use super::{AfterFinalAssistant, FinalPlanRequirementMode, PlanRequirementSource};

// --- Types（终答门控 FSM；见 `docs/design/per_state_machine_consolidation.md`） ---

/// 进入门控瞬间所处「编排相位」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalPlanGatePhase {
    /// 当前策略下不要求终答嵌入结构化规划。
    NoRequirement,
    /// 已确认需要规划：校验本轮 assistant 正文中的 `agent_reply_plan` v1。
    CheckStructuredPlan,
    /// 静态规则已通过，侧向语义一致性 LLM 已调度；**下一步**仅适用 [`run_final_plan_gate_semantic_completed`]（不由 [`run_final_plan_gate`] 与 `FinalAssistantArrived` 组合驱动）。
    PendingSemanticLlm,
}

/// 单次门控处理的事件（当前仅一种：模型给出终答 assistant）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalPlanGateEvent {
    FinalAssistantArrived,
}

/// 本次判定采用的结构性路径（用于日志 / 单测；与 `AfterFinalAssistant` 对齐）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalPlanGateRoute {
    StopNoRequirement,
    AcceptStructuredPlanOk,
    PendingSemanticConsistencyLlm,
    SemanticsFailedRequestRewrite,
    SemanticsFailedRewriteExhausted,
    /// `#1660` 切片 A：Plan 模式结构化要求耗尽 ⇒ 降级交付正文（`after == StopTurn`）。
    SemanticsFailedRewriteExhaustedDegraded,
    /// 侧向语义 LLM 判定规划与工具摘要一致。
    SemanticConsistencyAcceptedStop,
    /// 侧向语义不一致且允许再发起一轮重写 user。
    SemanticMismatchRequestRewrite,
    /// 侧向语义不一致且已达重写上限。
    SemanticMismatchRewriteExhausted,
}

/// [`step_check_structured_plan`] 的完整输出（含可选的重写计数递增）。
pub struct FinalPlanGateStepOutcome {
    pub route: FinalPlanGateRoute,
    pub(crate) decision_reason: FinalPlanGateDecisionReason,
    pub after: AfterFinalAssistant,
    pub next_plan_rewrite_count: Option<usize>,
}

/// 将门控一步输出的 `next_plan_rewrite_count` 写入协调器（静态终答与语义 LLM 路径共用）。
pub fn apply_plan_rewrite_count_from_gate(
    per: &mut super::PerCoordinator,
    outcome: &FinalPlanGateStepOutcome,
) {
    if let Some(n) = outcome.next_plan_rewrite_count {
        per.counters.plan_rewrite_attempts = n;
    }
}

pub struct FinalPlanGateArgs<'a> {
    pub msg: &'a Message,
    pub messages: &'a [Message],
    pub cfg: &'a AgentConfig,
    pub workspace_is_set: bool,
    pub(crate) gate_context: FinalPlanGateContext,
    /// `#1660` 切片 A：本回合 `session_mode == plan`（**回合属性**，不随 `plan_requirement_source`
    /// 变化 —— 用 reason 判会在「工作流反思又置位 source」时把降级路径丢掉）。
    pub plan_mode_active: bool,
    pub final_plan_require_strict_workflow_node_coverage: bool,
    pub final_plan_semantic_check_enabled: bool,
    pub final_plan_semantic_check_max_non_readonly_tools: usize,
    /// 已由 `PerCoordinator::workflow_validate_layer_need` 解析；与 `messages` 长度缓存一致。
    pub layer_need: Option<usize>,
    pub validate_only_binding_ids: Option<Vec<String>>,
    pub plan_rewrite_attempts: usize,
    pub plan_rewrite_max_attempts: usize,
}

impl FinalPlanGateArgs<'_> {
    fn apply_layer_semantics(&self) -> bool {
        self.gate_context.apply_layer_semantics()
    }
}

// --- FSM 门面（单事件一步：终答 assistant 到达后的单次判定） ---

/// `(相位, 事件) → 一步结果`。`NoRequirement` 通常由调用方提前返回 `StopTurn`；若误传入此相位，仍返回安全默认以免遗漏分支。
pub fn run_final_plan_gate(
    phase: FinalPlanGatePhase,
    event: FinalPlanGateEvent,
    args: FinalPlanGateArgs<'_>,
) -> FinalPlanGateStepOutcome {
    match (phase, event) {
        (FinalPlanGatePhase::NoRequirement, FinalPlanGateEvent::FinalAssistantArrived) => {
            tracing::info!(
                target: "crabmate::per",
                outcome = "stop_no_requirement",
                gate_route = ?FinalPlanGateRoute::StopNoRequirement,
                gate_phase = ?phase,
                sub_phase = "reflect",
                "after_final_assistant outcome"
            );
            FinalPlanGateStepOutcome {
                route: FinalPlanGateRoute::StopNoRequirement,
                decision_reason: FinalPlanGateDecisionReason::PolicyNoRequirement,
                after: AfterFinalAssistant::StopTurn,
                next_plan_rewrite_count: None,
            }
        }
        (FinalPlanGatePhase::CheckStructuredPlan, FinalPlanGateEvent::FinalAssistantArrived) => {
            step_check_structured_plan(args)
        }
        (FinalPlanGatePhase::PendingSemanticLlm, FinalPlanGateEvent::FinalAssistantArrived) => {
            tracing::warn!(
                target: "crabmate::per",
                gate_phase = ?phase,
                gate_event = ?event,
                sub_phase = "reflect",
                "final_plan_gate unexpected: PendingSemanticLlm requires run_final_plan_gate_semantic_completed"
            );
            FinalPlanGateStepOutcome {
                route: FinalPlanGateRoute::SemanticConsistencyAcceptedStop,
                decision_reason:
                    FinalPlanGateDecisionReason::UnexpectedPendingSemanticOnFinalArrived,
                after: AfterFinalAssistant::StopTurn,
                next_plan_rewrite_count: None,
            }
        }
    }
}

/// **`PendingSemanticLlm`** 相位：侧向语义 LLM 已完成，映射为终答路由（`reflect_impl` 侧直接消费返回的 `FinalPlanGateStepOutcome`）。
pub fn run_final_plan_gate_semantic_completed(
    outcome: &PlanSemanticLlmOutcome,
    plan_rewrite_attempts: usize,
    plan_rewrite_max_attempts: usize,
) -> FinalPlanGateStepOutcome {
    use crate::cm_agent::plan_rewrite::PlanRewriteExhaustedReason;

    tracing::debug!(
        target: "crabmate::per",
        gate_phase = ?FinalPlanGatePhase::PendingSemanticLlm,
        consistent = outcome.consistent,
        plan_rewrite_attempts,
        plan_rewrite_max_attempts,
        sub_phase = "reflect",
        "final_plan_gate semantic_completed step"
    );

    if outcome.consistent {
        tracing::info!(
            target: "crabmate::per",
            outcome = "semantic_consistency_ok",
            gate_route = ?FinalPlanGateRoute::SemanticConsistencyAcceptedStop,
            gate_phase = ?FinalPlanGatePhase::PendingSemanticLlm,
            sub_phase = "reflect",
            "after_final_assistant semantic consistency LLM accepted"
        );
        return FinalPlanGateStepOutcome {
            route: FinalPlanGateRoute::SemanticConsistencyAcceptedStop,
            decision_reason: FinalPlanGateDecisionReason::SemanticConsistencyAccepted,
            after: AfterFinalAssistant::StopTurn,
            next_plan_rewrite_count: None,
        };
    }

    if plan_rewrite_attempts >= plan_rewrite_max_attempts {
        tracing::warn!(
            target: "crabmate::per",
            outcome = "semantic_consistency_exhausted",
            gate_route = ?FinalPlanGateRoute::SemanticMismatchRewriteExhausted,
            gate_phase = ?FinalPlanGatePhase::PendingSemanticLlm,
            sub_phase = "reflect",
            "after_final_assistant semantic inconsistency but plan_rewrite exhausted"
        );
        return FinalPlanGateStepOutcome {
            route: FinalPlanGateRoute::SemanticMismatchRewriteExhausted,
            decision_reason: FinalPlanGateDecisionReason::SemanticInconsistencyRewriteExhausted,
            after: AfterFinalAssistant::StopTurnPlanRewriteExhausted {
                reason: PlanRewriteExhaustedReason::PlanSemanticInconsistent,
            },
            next_plan_rewrite_count: None,
        };
    }

    let next_attempt = plan_rewrite_attempts + 1;
    let rewrite_msg = super::PerCoordinator::plan_semantic_mismatch_rewrite_message_with_feedback(
        outcome.violation_codes.as_slice(),
        outcome.rationale.as_deref(),
    );
    tracing::info!(
        target: "crabmate::per",
        outcome = "semantic_consistency_rewrite",
        gate_route = ?FinalPlanGateRoute::SemanticMismatchRequestRewrite,
        gate_phase = ?FinalPlanGatePhase::PendingSemanticLlm,
        attempt = next_attempt,
        sub_phase = "reflect",
        "after_final_assistant semantic inconsistency requesting rewrite"
    );
    FinalPlanGateStepOutcome {
        route: FinalPlanGateRoute::SemanticMismatchRequestRewrite,
        decision_reason: FinalPlanGateDecisionReason::SemanticInconsistencyRewrite,
        after: AfterFinalAssistant::RequestPlanRewrite(rewrite_msg),
        next_plan_rewrite_count: Some(next_attempt),
    }
}

#[derive(Debug)]
enum StaticSemanticsOutcome {
    PassStopTurn,
    PassPendingSemanticLlm {
        plan: AgentReplyPlanV1,
        tool_digest: Option<String>,
    },
    Fail {
        /// 机器可读短反馈，注入重写 user（错误码风格）。
        feedback: String,
    },
}

fn static_semantics_layers_ok(
    plan: &AgentReplyPlanV1,
    apply_layer_semantics: bool,
    layer_need: Option<usize>,
) -> bool {
    match layer_need {
        Some(n) if n > 0 && apply_layer_semantics => plan.steps.len() >= n,
        _ => true,
    }
}

/// 返回 `(workflow_node_ids 子集合法, 严格覆盖合法)`。
fn static_semantics_workflow_id_checks(
    plan: &AgentReplyPlanV1,
    args: &FinalPlanGateArgs<'_>,
    wf_ids: &Option<Vec<String>>,
) -> (bool, bool) {
    let workflow_subset_ok = match wf_ids.as_ref() {
        Some(ids) => plan_artifact::validate_plan_workflow_node_ids_subset(plan, ids).is_ok(),
        None => true,
    };
    let workflow_cover_ok = if args.final_plan_require_strict_workflow_node_coverage {
        match wf_ids.as_ref() {
            Some(ids) => {
                plan_artifact::validate_plan_covers_all_workflow_node_ids(plan, ids).is_ok()
            }
            None => true,
        }
    } else {
        true
    };
    (workflow_subset_ok, workflow_cover_ok)
}

fn static_semantics_validate_only_binding_ok(
    plan: &AgentReplyPlanV1,
    apply_layer_semantics: bool,
    validate_only_binding_ids: Option<&Vec<String>>,
) -> bool {
    if apply_layer_semantics {
        match validate_only_binding_ids {
            Some(ids) if !ids.is_empty() => {
                plan_artifact::validate_plan_binds_workflow_validate_nodes(plan, ids).is_ok()
            }
            _ => true,
        }
    } else {
        true
    }
}

fn static_semantics_fail_codes(
    layers_ok: bool,
    workflow_subset_ok: bool,
    workflow_cover_ok: bool,
    validate_only_binding_ok: bool,
    plan_steps: usize,
    layer_need: Option<usize>,
) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    if !layers_ok {
        let need = layer_need.unwrap_or(0);
        codes.push(format!(
            "plan_layer_count_mismatch need={need} got={plan_steps}"
        ));
    }
    if !workflow_subset_ok {
        codes.push("plan_workflow_node_ids_invalid".to_string());
    }
    if !workflow_cover_ok {
        codes.push("plan_workflow_node_coverage_incomplete".to_string());
    }
    if !validate_only_binding_ok {
        codes.push("plan_validate_only_node_binding_mismatch".to_string());
    }
    codes
}

fn static_semantics_pass_outcome(
    plan: &AgentReplyPlanV1,
    args: &FinalPlanGateArgs<'_>,
    layer_need: Option<usize>,
) -> StaticSemanticsOutcome {
    let digest = plan_rewrite::summarize_messages_for_final_plan_semantic_check(
        args.messages,
        &|name| crate::cm_kernel::is_readonly_tool(args.cfg, name),
        args.workspace_is_set,
        args.final_plan_semantic_check_max_non_readonly_tools,
    );
    let want_llm =
        args.final_plan_semantic_check_enabled && args.apply_layer_semantics() && digest.is_some();
    if want_llm {
        tracing::info!(
            target: "crabmate::per",
            outcome = "pending_plan_consistency_llm",
            plan_steps = plan.steps.len(),
            layer_need = ?layer_need,
            sub_phase = "reflect",
            "after_final_assistant pending semantic consistency LLM"
        );
        StaticSemanticsOutcome::PassPendingSemanticLlm {
            plan: plan.clone(),
            tool_digest: digest,
        }
    } else {
        tracing::info!(
            target: "crabmate::per",
            outcome = "stop_plan_ok",
            plan_steps = plan.steps.len(),
            layer_need = ?layer_need,
            sub_phase = "reflect",
            "after_final_assistant plan ok stop turn"
        );
        StaticSemanticsOutcome::PassStopTurn
    }
}

fn evaluate_static_semantics(
    plan: &AgentReplyPlanV1,
    args: &FinalPlanGateArgs<'_>,
    apply_layer_semantics: bool,
    layer_need: Option<usize>,
    validate_only_binding_ids: Option<&Vec<String>>,
) -> StaticSemanticsOutcome {
    let layers_ok = static_semantics_layers_ok(plan, apply_layer_semantics, layer_need);
    let wf_ids = plan_rewrite::last_workflow_tool_node_ids(args.messages);
    let (workflow_subset_ok, workflow_cover_ok) =
        static_semantics_workflow_id_checks(plan, args, &wf_ids);
    let workflow_ids_ok = workflow_subset_ok && workflow_cover_ok;
    let validate_only_binding_ok = static_semantics_validate_only_binding_ok(
        plan,
        apply_layer_semantics,
        validate_only_binding_ids,
    );
    if !(layers_ok && workflow_ids_ok && validate_only_binding_ok) {
        let codes = static_semantics_fail_codes(
            layers_ok,
            workflow_subset_ok,
            workflow_cover_ok,
            validate_only_binding_ok,
            plan.steps.len(),
            layer_need,
        );
        tracing::info!(
            target: "crabmate::per",
            outcome = "plan_schema_ok_semantics_fail",
            plan_steps = plan.steps.len(),
            layer_need = ?layer_need,
            workflow_subset_ok,
            workflow_cover_ok,
            validate_only_binding_ok = validate_only_binding_ok,
            feedback = %codes.join(";"),
            sub_phase = "reflect",
            "after_final_assistant static semantics failed"
        );
        return StaticSemanticsOutcome::Fail {
            feedback: codes.join("; "),
        };
    }
    static_semantics_pass_outcome(plan, args, layer_need)
}

fn plan_rewrite_strict_node_coverage_suffix(require_strict: bool, ids: &[String]) -> String {
    if !require_strict {
        return String::new();
    }
    format!(
        "\n- 若**任一步**填写了 `workflow_node_id`，则须覆盖下列**全部**节点 id（每 id 至少一步）：{}。",
        ids.join(", ")
    )
}

fn plan_rewrite_text_for_semantics_failure(
    base: String,
    layer_need: Option<usize>,
    apply_layer_semantics: bool,
    messages: &[crate::cm_types::Message],
    require_strict: bool,
) -> String {
    let n = layer_need.filter(|&n| n > 0 && apply_layer_semantics);
    let ids = plan_rewrite::last_workflow_tool_node_ids(messages);
    match (n, ids.as_ref().filter(|v| !v.is_empty())) {
        (Some(n), Some(ids)) => {
            let strict = plan_rewrite_strict_node_coverage_suffix(require_strict, ids);
            format!(
                "{base}\n\n补充：\n- 最近一次 `workflow_validate_only` 结果为 **{n}** 个执行层（`spec.layer_count`）。你的 `agent_reply_plan.steps` 条数须 **不少于 {n}**，且每条 `description` 应能对应到具体层或节点意图。\n- 若步骤中填写了 `workflow_node_id`，其值须为下列 **workflow 节点 id** 之一的子集（与 `nodes[].id` 对齐）：{}。{strict}",
                ids.join(", "),
            )
        }
        (Some(n), None) => format!(
            "{base}\n\n补充：最近一次 `workflow_validate_only` 结果为 **{n}** 个执行层（`spec.layer_count`）。你的 `agent_reply_plan.steps` 条数须 **不少于 {n}**，且每条 `description` 应能对应到具体层或节点意图。"
        ),
        (None, Some(ids)) => {
            let strict = plan_rewrite_strict_node_coverage_suffix(require_strict, ids);
            format!(
                "{base}\n\n补充：若步骤中填写了 `workflow_node_id`，其值须为下列 **workflow 节点 id** 之一的子集（与最近一次 `workflow_execute` 工具结果中 `nodes[].id` 对齐）：{}。{strict}",
                ids.join(", "),
            )
        }
        (None, None) => base,
    }
}

fn outcome_after_semantics_failure(
    args: FinalPlanGateArgs<'_>,
    issue: Option<&str>,
) -> FinalPlanGateStepOutcome {
    let apply_layer_semantics = args.apply_layer_semantics();
    let layer_need = args.layer_need;
    let validate_only_binding_ids = &args.validate_only_binding_ids;

    if args.plan_rewrite_attempts >= args.plan_rewrite_max_attempts {
        // `#1660` 切片 A：**Plan 模式**的结构化要求是「尽力而为」——耗尽时**降级**为普通正文，
        // 不返回 `StopTurnPlanRewriteExhausted`（那会让整轮以 SSE 错误收场）。用户至少拿到方案文本；
        // `plan_artifact` 帧自然也不会发（没有可解析的计划）。
        if args.plan_mode_active {
            tracing::warn!(
                target: "crabmate::per",
                outcome = "plan_mode_plan_requirement_degraded",
                plan_rewrite_attempts = args.plan_rewrite_attempts,
                sub_phase = "reflect",
                "plan mode: structured plan exhausted, degrade to plain answer"
            );
            return FinalPlanGateStepOutcome {
                route: FinalPlanGateRoute::SemanticsFailedRewriteExhaustedDegraded,
                decision_reason: FinalPlanGateDecisionReason::PlanRewriteExhaustedDegraded,
                after: AfterFinalAssistant::StopTurn,
                next_plan_rewrite_count: None,
            };
        }
        let reason = plan_rewrite::classify_exhausted_reason(
            args.msg,
            args.messages,
            layer_need,
            apply_layer_semantics,
            args.final_plan_require_strict_workflow_node_coverage,
        );
        tracing::warn!(
            target: "crabmate::per",
            outcome = "plan_rewrite_exhausted",
            layer_need = ?layer_need,
            reason = ?reason,
            sub_phase = "reflect",
            "after_final_assistant plan rewrite exhausted"
        );
        return FinalPlanGateStepOutcome {
            route: FinalPlanGateRoute::SemanticsFailedRewriteExhausted,
            decision_reason: FinalPlanGateDecisionReason::PlanRewriteExhausted,
            after: AfterFinalAssistant::StopTurnPlanRewriteExhausted { reason },
            next_plan_rewrite_count: None,
        };
    }
    let next_attempt = args.plan_rewrite_attempts + 1;
    let validate_only_bind_ids = validate_only_binding_ids.as_ref().filter(|v| !v.is_empty());
    let bind_suffix = validate_only_bind_ids
        .map(|ids| plan_rewrite::validate_only_plan_binding_rewrite_suffix(ids.as_slice()))
        .unwrap_or_default();
    let plan_mode = args.plan_mode_active;
    let base = match issue.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if plan_mode => plan_rewrite::plan_rewrite_user_text_with_issue_plan_mode(s),
        Some(s) => plan_rewrite::plan_rewrite_user_text_with_issue(s),
        None if plan_mode => plan_rewrite::plan_rewrite_user_text_base_plan_mode(),
        None => plan_rewrite::plan_rewrite_user_text_base(),
    };
    let rewrite_text = plan_rewrite_text_for_semantics_failure(
        base,
        layer_need,
        apply_layer_semantics,
        args.messages,
        args.final_plan_require_strict_workflow_node_coverage,
    );
    let rewrite_text = format!("{rewrite_text}{bind_suffix}");
    tracing::info!(
        target: "crabmate::per",
        outcome = "request_plan_rewrite",
        attempt = next_attempt,
        layer_need = ?layer_need,
        sub_phase = "reflect",
        "after_final_assistant request plan rewrite"
    );
    FinalPlanGateStepOutcome {
        route: FinalPlanGateRoute::SemanticsFailedRequestRewrite,
        decision_reason: FinalPlanGateDecisionReason::StaticSemanticsFailed,
        after: AfterFinalAssistant::RequestPlanRewrite(Message::user_plan_rewrite_injection(
            rewrite_text,
        )),
        next_plan_rewrite_count: Some(next_attempt),
    }
}

/// 在 **`CheckStructuredPlan`** 相位处理 **`FinalAssistantArrived`**（解析 JSON + 静态语义 + 重写 / 挂起侧向 LLM）。
/// 调用方须在返回 `RequestPlanRewrite` 后自行将 `plan_rewrite_attempts` 与之一致（本函数**不**修改计数：先判断耗尽再 `+=1`）。
pub fn step_check_structured_plan(args: FinalPlanGateArgs<'_>) -> FinalPlanGateStepOutcome {
    tracing::debug!(
        target: "crabmate::per",
        gate_phase = ?FinalPlanGatePhase::CheckStructuredPlan,
        gate_event = ?FinalPlanGateEvent::FinalAssistantArrived,
        sub_phase = "reflect",
        "final_plan_gate step"
    );

    let apply_layer_semantics = args.apply_layer_semantics();
    let layer_need = args.layer_need;
    let validate_only_binding_ids = args.validate_only_binding_ids.as_ref();

    let content = crate::cm_types::message_content_as_str(&args.msg.content).unwrap_or("");
    // `#1660` 切片 A：Plan 模式走放宽步数的解析口 —— 别处的 `agent_reply_plan` v1 是**固定单步**，
    // 用它会把 Plan 回合的「分步方案」卡成 1 步（甚至判为过多步骤而反复重写）。
    let parsed = if args.plan_mode_active {
        plan_artifact::parse_agent_reply_plan_v1_plan_mode(content)
    } else {
        plan_artifact::parse_agent_reply_plan_v1_with_validate_only_binding_ids(
            content,
            validate_only_binding_ids.map(|v| v.as_slice()),
        )
    };
    match parsed {
        Ok(plan) => match evaluate_static_semantics(
            &plan,
            &args,
            apply_layer_semantics,
            layer_need,
            args.validate_only_binding_ids.as_ref(),
        ) {
            StaticSemanticsOutcome::PassStopTurn => FinalPlanGateStepOutcome {
                route: FinalPlanGateRoute::AcceptStructuredPlanOk,
                decision_reason: FinalPlanGateDecisionReason::StructuredPlanAccepted,
                after: AfterFinalAssistant::StopTurn,
                next_plan_rewrite_count: None,
            },
            StaticSemanticsOutcome::PassPendingSemanticLlm { plan, tool_digest } => {
                FinalPlanGateStepOutcome {
                    route: FinalPlanGateRoute::PendingSemanticConsistencyLlm,
                    decision_reason: FinalPlanGateDecisionReason::PendingSemanticConsistencyLlm,
                    after: AfterFinalAssistant::StopTurnPendingPlanConsistencyLlm {
                        plan,
                        tool_digest,
                    },
                    next_plan_rewrite_count: None,
                }
            }
            StaticSemanticsOutcome::Fail { feedback } => {
                outcome_after_semantics_failure(args, Some(feedback.as_str()))
            }
        },
        Err(e) => {
            let parse_err = plan_artifact::plan_artifact_error_log_summary(&e);
            let mut outcome = outcome_after_semantics_failure(args, Some(parse_err.as_str()));
            if matches!(
                outcome.route,
                FinalPlanGateRoute::SemanticsFailedRequestRewrite
            ) {
                outcome.decision_reason = FinalPlanGateDecisionReason::PlanParseFailed;
            }
            outcome
        }
    }
}

/// 对一次终答 assistant 运行完整门控（**始终**经 [`run_final_plan_gate`]；`NoRequirement` 相位下 `layer_need` 等字段不读取）。
pub fn after_final_assistant(
    per: &mut super::PerCoordinator,
    msg: &Message,
    messages: &[Message],
    cfg: &AgentConfig,
    workspace_is_set: bool,
) -> AfterFinalAssistant {
    let gate_context =
        build_final_plan_gate_context(per.final_plan_policy, per.plan_requirement_source);
    let phase = gate_context.phase;
    let require_plan = gate_context.require_plan;
    let reflection_stage_round = per.reflection.stage_round();

    tracing::info!(
        target: "crabmate::per",
        final_plan_policy = ?per.final_plan_policy,
        require_plan = require_plan,
        require_plan_reason = gate_context.require_plan_reason.as_str(),
        plan_requirement_source = ?per.plan_requirement_source,
        reflection_stage_round = reflection_stage_round,
        plan_rewrite_attempts = per.counters.plan_rewrite_attempts,
        plan_rewrite_max = per.plan_rewrite_max_attempts,
        gate_phase = ?phase,
        sub_phase = "reflect",
        "after_final_assistant enter"
    );

    let (layer_need, validate_only_binding_ids) = if require_plan {
        (
            per.workflow_validate_layer_need(messages),
            plan_rewrite::last_workflow_validate_binding_plan_node_ids(messages),
        )
    } else {
        (None, None)
    };

    let outcome = run_final_plan_gate(
        phase,
        FinalPlanGateEvent::FinalAssistantArrived,
        FinalPlanGateArgs {
            msg,
            messages,
            cfg,
            workspace_is_set,
            gate_context,
            plan_mode_active: per.plan_mode_active,
            final_plan_require_strict_workflow_node_coverage: per
                .final_plan_require_strict_workflow_node_coverage,
            final_plan_semantic_check_enabled: per.final_plan_semantic_check_enabled,
            final_plan_semantic_check_max_non_readonly_tools: per
                .final_plan_semantic_check_max_non_readonly_tools,
            layer_need,
            validate_only_binding_ids,
            plan_rewrite_attempts: per.counters.plan_rewrite_attempts,
            plan_rewrite_max_attempts: per.plan_rewrite_max_attempts,
        },
    );
    tracing::debug!(
        target: "crabmate::per",
        gate_route = ?outcome.route,
        gate_decision_reason = outcome.decision_reason.as_str(),
        gate_phase = ?phase,
        sub_phase = "reflect",
        "final_plan_gate transition"
    );
    apply_plan_rewrite_count_from_gate(per, &outcome);
    outcome.after
}

#[cfg(test)]
#[path = "final_plan_gate_tests.rs"]
mod tests;
