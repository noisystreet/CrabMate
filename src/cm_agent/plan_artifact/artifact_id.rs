//! 计划产物指纹（SSE `plan_artifact.plan_id`）：把一份 `agent_reply_plan` v1 折成短 id。
//!
//! 口径见 **`docs/design/plan_artifact_confirmation.md`**：`plan_id` 由 **内容** 派生（不是序号、
//! 不是随机数），因此服务端收到 `plan_confirmation.plan_id` 后能**重算并核对**，不需要额外的
//! 存储列。

use std::hash::{Hash, Hasher};

use super::AgentReplyPlanV1;

/// 与其它 id 空间（`tooljob_…`、`msg-…`）同风格的**可读前缀**。
pub(super) const PLAN_ID_PREFIX: &str = "pa_";
/// `plan_id` 里十六进制段的长度（**唯一**来源；`confirmation.rs` 的校验与这里同源）。
pub(super) const PLAN_ID_HEX_LEN: usize = 16;

/// 计划指纹：`pa_` + 16 位十六进制。
///
/// 参与 hash 的只有 `no_task` 与每步的 `id` / `description` —— **不含** `workflow_node_id`
/// 与 `executor_kind`：Plan 模式的产物不带工作流节点绑定（那两个字段是工作流反思路径的校验件）。
///
/// 用 `DefaultHasher`：std **不保证**算法跨 Rust 版本稳定，故这个 id 只在**同一构建**内可比。
/// 升级服务端后旧 `plan_id` 会对不上（判为找不到该计划，fail-closed）——这与
/// [`crate::cm_llm::vendor_messages::hash_text_for_cache`] 的取舍一致。
pub fn plan_artifact_id(plan: &AgentReplyPlanV1) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    plan.no_task.hash(&mut h);
    plan.steps.len().hash(&mut h);
    for step in &plan.steps {
        step.id.hash(&mut h);
        step.description.hash(&mut h);
    }
    format!(
        "{PLAN_ID_PREFIX}{:0width$x}",
        h.finish(),
        width = PLAN_ID_HEX_LEN
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_agent::plan_artifact::PlanStepV1;

    fn plan(steps: &[(&str, &str)], no_task: bool) -> AgentReplyPlanV1 {
        AgentReplyPlanV1 {
            plan_type: "agent_reply_plan".into(),
            version: 1,
            no_task,
            steps: steps
                .iter()
                .map(|(id, description)| PlanStepV1 {
                    id: (*id).into(),
                    description: (*description).into(),
                    workflow_node_id: None,
                    executor_kind: None,
                })
                .collect(),
        }
    }

    #[test]
    fn id_is_stable_and_prefixed() {
        let p = plan(&[("s1", "读 README")], false);
        let id = plan_artifact_id(&p);
        assert!(id.starts_with(PLAN_ID_PREFIX), "id={id}");
        assert_eq!(id.len(), PLAN_ID_PREFIX.len() + 16, "id={id}");
        assert_eq!(id, plan_artifact_id(&p), "同一份计划须给出同一个 id");
    }

    #[test]
    fn id_changes_when_a_step_description_changes() {
        let before = plan(&[("s1", "读 README"), ("s2", "改代码")], false);
        let after = plan(&[("s1", "读 README"), ("s2", "改代码并跑测试")], false);
        assert_ne!(plan_artifact_id(&before), plan_artifact_id(&after));
    }

    #[test]
    fn id_changes_when_step_order_changes() {
        // 顺序**不**忽略：它决定执行次序，是计划的一部分。
        let a = plan(&[("s1", "a"), ("s2", "b")], false);
        let b = plan(&[("s2", "b"), ("s1", "a")], false);
        assert_ne!(plan_artifact_id(&a), plan_artifact_id(&b));
    }

    #[test]
    fn id_ignores_workflow_node_binding() {
        let mut with_binding = plan(&[("s1", "do")], false);
        with_binding.steps[0].workflow_node_id = Some("node.a".into());
        assert_eq!(
            plan_artifact_id(&with_binding),
            plan_artifact_id(&plan(&[("s1", "do")], false)),
            "Plan 模式的产物不带工作流绑定，绑不绑节点不该改 id"
        );
    }

    #[test]
    fn no_task_flag_participates() {
        assert_ne!(
            plan_artifact_id(&plan(&[], true)),
            plan_artifact_id(&plan(&[], false))
        );
    }
}
