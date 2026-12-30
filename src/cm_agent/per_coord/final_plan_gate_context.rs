//! 终答 Gate **只读 Context**：`require_plan` 与来源 reason 的单点解析。
//! 与工作流反思的衔接见 **`docs/design/run_loop_state_ownership.md`** 与金样
//! `workflow_to_plan_requirement_golden`。

use super::final_plan_gate::FinalPlanGatePhase;
use super::{FinalPlanRequirementMode, PlanRequirementSource};

/// 为何当前终答须（或无须）嵌入结构化规划。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FinalPlanRequirePlanReason {
    PolicyNever,
    PolicyAlways,
    WorkflowReflectionActive,
    /// `#1660` 切片 A：Plan 模式的结构化要求（**不**启用工作流层语义，且耗尽**降级**）。
    SessionModePlan,
    NoActiveRequirement,
}

impl FinalPlanRequirePlanReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::PolicyNever => "policy_never",
            Self::PolicyAlways => "policy_always",
            Self::WorkflowReflectionActive => "workflow_reflection_active",
            Self::SessionModePlan => "session_mode_plan",
            Self::NoActiveRequirement => "no_active_requirement",
        }
    }
}

/// 进入 [`super::final_plan_gate::run_final_plan_gate`] 前的只读快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FinalPlanGateContext {
    pub require_plan: bool,
    pub phase: FinalPlanGatePhase,
    pub require_plan_reason: FinalPlanRequirePlanReason,
}

impl FinalPlanGateContext {
    pub(crate) fn apply_layer_semantics(self) -> bool {
        matches!(
            self.require_plan_reason,
            FinalPlanRequirePlanReason::WorkflowReflectionActive
        )
    }
}

pub(crate) fn build_final_plan_gate_context(
    policy: FinalPlanRequirementMode,
    source: PlanRequirementSource,
) -> FinalPlanGateContext {
    let (require_plan, reason) = match policy {
        FinalPlanRequirementMode::Never => (false, FinalPlanRequirePlanReason::PolicyNever),
        FinalPlanRequirementMode::Always => (true, FinalPlanRequirePlanReason::PolicyAlways),
        FinalPlanRequirementMode::WorkflowReflection => match source {
            PlanRequirementSource::WorkflowReflection => {
                (true, FinalPlanRequirePlanReason::WorkflowReflectionActive)
            }
            // `#1660` 切片 A：Plan 模式的默认策略本就是 `workflow_reflection`，这里让它对
            // **Plan 回合**也生效（`never` 显式关闭时不生效，走上面那一支）。
            PlanRequirementSource::SessionModePlan => {
                (true, FinalPlanRequirePlanReason::SessionModePlan)
            }
            PlanRequirementSource::None | PlanRequirementSource::ConfigAlways => {
                (false, FinalPlanRequirePlanReason::NoActiveRequirement)
            }
        },
    };
    let phase = if require_plan {
        FinalPlanGatePhase::CheckStructuredPlan
    } else {
        FinalPlanGatePhase::NoRequirement
    };
    FinalPlanGateContext {
        require_plan,
        phase,
        require_plan_reason: reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_reflection_only_when_source_active() {
        let ctx = build_final_plan_gate_context(
            FinalPlanRequirementMode::WorkflowReflection,
            PlanRequirementSource::WorkflowReflection,
        );
        assert!(ctx.require_plan);
        assert_eq!(
            ctx.require_plan_reason,
            FinalPlanRequirePlanReason::WorkflowReflectionActive
        );
        assert!(ctx.apply_layer_semantics());
    }

    #[test]
    fn workflow_reflection_policy_without_source() {
        let ctx = build_final_plan_gate_context(
            FinalPlanRequirementMode::WorkflowReflection,
            PlanRequirementSource::None,
        );
        assert!(!ctx.require_plan);
        assert_eq!(ctx.phase, FinalPlanGatePhase::NoRequirement);
    }
}
