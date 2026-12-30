use std::collections::{HashMap, HashSet};

use super::types::{AgentReplyPlanV1, PlanArtifactError, plan_step_id_syntax_ok};

/// 校验规划中出现的 `workflow_node_id` 均为 `workflow_node_ids` 的子集（通常来自最近一次 `workflow_execute` 工具结果的 `nodes[].id`）。
pub fn validate_plan_workflow_node_ids_subset(
    plan: &AgentReplyPlanV1,
    workflow_node_ids: &[String],
) -> Result<(), PlanArtifactError> {
    let set: HashSet<&str> = workflow_node_ids.iter().map(|s| s.as_str()).collect();
    for (i, s) in plan.steps.iter().enumerate() {
        let Some(ref w) = s.workflow_node_id else {
            continue;
        };
        let w = w.trim();
        if !set.contains(w) {
            return Err(PlanArtifactError::InvalidStep {
                index: i,
                reason: "workflow_node_id 不在最近一次工作流工具结果的 nodes 列表中",
            });
        }
    }
    Ok(())
}

/// 若规划中**至少一步**含 `workflow_node_id`，则 `steps` 中出现的 `workflow_node_id` 须**覆盖** `workflow_node_ids` 全部节点（每 id 至少一步引用）。
pub fn validate_plan_covers_all_workflow_node_ids(
    plan: &AgentReplyPlanV1,
    workflow_node_ids: &[String],
) -> Result<(), PlanArtifactError> {
    if workflow_node_ids.is_empty() {
        return Ok(());
    }
    let any_linked = plan.steps.iter().any(|s| s.workflow_node_id.is_some());
    if !any_linked {
        return Ok(());
    }
    let mut covered: HashSet<&str> = HashSet::new();
    for s in &plan.steps {
        if let Some(ref w) = s.workflow_node_id {
            covered.insert(w.trim());
        }
    }
    let mut missing = Vec::new();
    for id in workflow_node_ids {
        let t = id.as_str();
        if !covered.contains(t) {
            missing.push(t.to_string());
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(PlanArtifactError::WorkflowNodesNotFullyCovered { missing })
    }
}

/// 在 **`workflow_validate_only`** 路径上强制规划与 **`nodes[].id` 绑定**：`steps.len() == nodes.len()`、每步均有 `workflow_node_id`、二者多重集合一致（顺序可不同）。
///
/// `validate_only_node_ids` 通常来自历史中最近一次 `report_type == workflow_validate_result` 的 `nodes[].id`；为空切片时不校验（无节点则不做绑定）。
pub fn validate_plan_binds_workflow_validate_nodes(
    plan: &AgentReplyPlanV1,
    validate_only_node_ids: &[String],
) -> Result<(), PlanArtifactError> {
    if validate_only_node_ids.is_empty() {
        return Ok(());
    }
    if plan.steps.len() != validate_only_node_ids.len() {
        return Err(PlanArtifactError::ValidateOnlyPlanNodeBindingMismatch {
            detail: "steps_len_must_equal_nodes_len",
        });
    }
    let mut expected: HashMap<&str, usize> = HashMap::new();
    for id in validate_only_node_ids {
        *expected.entry(id.as_str()).or_insert(0) += 1;
    }
    let mut actual: HashMap<&str, usize> = HashMap::new();
    for s in &plan.steps {
        let Some(ref w) = s.workflow_node_id else {
            return Err(PlanArtifactError::ValidateOnlyPlanNodeBindingMismatch {
                detail: "each_step_requires_workflow_node_id",
            });
        };
        let t = w.trim();
        if t.is_empty() {
            return Err(PlanArtifactError::ValidateOnlyPlanNodeBindingMismatch {
                detail: "each_step_requires_workflow_node_id",
            });
        }
        *actual.entry(t).or_insert(0) += 1;
    }
    if actual == expected {
        Ok(())
    } else {
        Err(PlanArtifactError::ValidateOnlyPlanNodeBindingMismatch {
            detail: "workflow_node_id_multiset_must_match_nodes",
        })
    }
}

pub(super) fn validate_agent_reply_plan_v1(p: &AgentReplyPlanV1) -> Result<(), PlanArtifactError> {
    validate_agent_reply_plan_v1_with_validate_only_binding_ids(p, None)
}

fn invalid_plan_step(index: usize, reason: &'static str) -> PlanArtifactError {
    PlanArtifactError::InvalidStep { index, reason }
}

fn validate_plan_step_id(
    raw_id: &str,
    step_index: usize,
    seen_step_ids: &mut HashSet<String>,
) -> Result<(), PlanArtifactError> {
    if raw_id != raw_id.trim() {
        return Err(invalid_plan_step(step_index, "id 首尾不得含空白"));
    }
    let id = raw_id.trim();
    if id.is_empty() {
        return Err(invalid_plan_step(step_index, "id 为空"));
    }
    if !plan_step_id_syntax_ok(id) {
        return Err(invalid_plan_step(
            step_index,
            "id 语法不合法（须 ASCII 字母数字起头，仅含 - _ . /，总长不超过 128）",
        ));
    }
    if !seen_step_ids.insert(id.to_string()) {
        return Err(invalid_plan_step(step_index, "id 重复"));
    }
    Ok(())
}

fn validate_optional_workflow_node_id(
    workflow_node_id: Option<&str>,
    step_index: usize,
) -> Result<(), PlanArtifactError> {
    let Some(raw_w) = workflow_node_id else {
        return Ok(());
    };
    if raw_w != raw_w.trim() {
        return Err(invalid_plan_step(
            step_index,
            "workflow_node_id 首尾不得含空白",
        ));
    }
    let w = raw_w.trim();
    if w.is_empty() {
        return Err(invalid_plan_step(
            step_index,
            "workflow_node_id 若出现须为非空字符串（否则请省略该字段）",
        ));
    }
    if !plan_step_id_syntax_ok(w) {
        return Err(invalid_plan_step(step_index, "workflow_node_id 语法不合法"));
    }
    Ok(())
}

fn validate_single_plan_step_v1(
    step_index: usize,
    s: &super::PlanStepV1,
    seen_step_ids: &mut HashSet<String>,
) -> Result<(), PlanArtifactError> {
    validate_plan_step_id(s.id.as_str(), step_index, seen_step_ids)?;
    if s.description.trim().is_empty() {
        return Err(invalid_plan_step(step_index, "description 为空"));
    }
    validate_optional_workflow_node_id(s.workflow_node_id.as_deref(), step_index)?;
    Ok(())
}

/// `Ok(true)`：`no_task` 且 `steps` 为空，校验已完成。`Ok(false)`：继续校验步骤。
fn validate_agent_reply_plan_v1_header(p: &AgentReplyPlanV1) -> Result<bool, PlanArtifactError> {
    if p.plan_type != "agent_reply_plan" {
        return Err(PlanArtifactError::WrongType(p.plan_type.clone()));
    }
    if p.version != 1 {
        return Err(PlanArtifactError::WrongVersion(p.version));
    }
    if p.no_task {
        if !p.steps.is_empty() {
            return Err(PlanArtifactError::NoTaskWithNonEmptySteps);
        }
        return Ok(true);
    }
    if p.steps.is_empty() {
        return Err(PlanArtifactError::EmptySteps);
    }
    Ok(false)
}

fn plan_allows_workflow_bound_multi_step(
    p: &AgentReplyPlanV1,
    validate_only_binding_ids: Option<&[String]>,
    max_steps: usize,
) -> bool {
    let every_step_bound = p.steps.iter().all(|s| {
        s.workflow_node_id
            .as_deref()
            .is_some_and(|w| !w.trim().is_empty())
    });
    let has_validate_only_binding_context =
        validate_only_binding_ids.is_some_and(|ids| !ids.is_empty());
    p.steps.len() > max_steps && every_step_bound && has_validate_only_binding_context
}

pub fn validate_agent_reply_plan_v1_with_validate_only_binding_ids(
    p: &AgentReplyPlanV1,
    validate_only_binding_ids: Option<&[String]>,
) -> Result<(), PlanArtifactError> {
    const PLAN_FIXED_MAX_STEPS: usize = 1;
    if validate_agent_reply_plan_v1_header(p)? {
        return Ok(());
    }
    // 固定单步：默认只允许 1 步。
    // 绑定优先例外：若每步都显式绑定 `workflow_node_id`，且存在 validate-only 绑定上下文，
    // 允许多步交由 `validate_plan_binds_workflow_validate_nodes` 做严格的一一对应校验。
    if p.steps.len() > PLAN_FIXED_MAX_STEPS
        && !plan_allows_workflow_bound_multi_step(
            p,
            validate_only_binding_ids,
            PLAN_FIXED_MAX_STEPS,
        )
    {
        return Err(PlanArtifactError::TooManySteps {
            max: PLAN_FIXED_MAX_STEPS,
            got: p.steps.len(),
        });
    }
    let mut seen_step_ids = HashSet::<String>::new();
    for (i, s) in p.steps.iter().enumerate() {
        validate_single_plan_step_v1(i, s, &mut seen_step_ids)?;
    }
    Ok(())
}

/// **Plan 模式**（`session_mode == plan`）终答计划允许的最大步数。
///
/// 别处的 `agent_reply_plan` v1 是**固定单步**（`PLAN_FIXED_MAX_STEPS = 1`，多步仅限「每步
/// 绑定 `workflow_node_id` + 有 validate-only 绑定上下文」的例外）；Plan 模式的产物是给人
/// **看与确认**的分步方案，没有工作流节点可绑，因此单独放宽步数上限（`#1660` 切片 A）。
pub const PLAN_MODE_MAX_STEPS: usize = 12;

/// Plan 模式的校验：头部（`type` / `version` / `no_task`）同 `validate_agent_reply_plan_v1`，
/// 但步数上限放宽到 [`PLAN_MODE_MAX_STEPS`]，且**不**要求 `workflow_node_id` 绑定
/// （Plan 模式是只读回合，没有 `workflow_validate_only` 上下文）。
pub fn validate_agent_reply_plan_v1_plan_mode(
    p: &AgentReplyPlanV1,
) -> Result<(), PlanArtifactError> {
    if validate_agent_reply_plan_v1_header(p)? {
        return Ok(());
    }
    if p.steps.len() > PLAN_MODE_MAX_STEPS {
        return Err(PlanArtifactError::TooManySteps {
            max: PLAN_MODE_MAX_STEPS,
            got: p.steps.len(),
        });
    }
    let mut seen_step_ids = HashSet::<String>::new();
    for (i, s) in p.steps.iter().enumerate() {
        validate_single_plan_step_v1(i, s, &mut seen_step_ids)?;
    }
    Ok(())
}

#[cfg(test)]
mod plan_mode_validation_tests {
    use super::super::types::{AgentReplyPlanV1, PlanArtifactError, PlanStepV1};
    use super::{PLAN_MODE_MAX_STEPS, validate_agent_reply_plan_v1_plan_mode};

    fn multi(n: usize) -> AgentReplyPlanV1 {
        AgentReplyPlanV1 {
            plan_type: "agent_reply_plan".into(),
            version: 1,
            no_task: false,
            steps: (0..n)
                .map(|i| PlanStepV1 {
                    id: format!("s{}", i + 1),
                    description: format!("step {i}"),
                    workflow_node_id: None,
                    executor_kind: None,
                })
                .collect(),
        }
    }

    #[test]
    fn plan_mode_allows_multi_step_without_workflow_binding() {
        assert!(
            validate_agent_reply_plan_v1_plan_mode(&multi(3)).is_ok(),
            "Plan 模式的步骤不带 workflow_node_id 也必须能多步"
        );
    }

    #[test]
    fn plan_mode_caps_step_count() {
        assert!(validate_agent_reply_plan_v1_plan_mode(&multi(PLAN_MODE_MAX_STEPS)).is_ok());
        let err = validate_agent_reply_plan_v1_plan_mode(&multi(PLAN_MODE_MAX_STEPS + 1))
            .expect_err("超过上限须拒绝");
        assert!(matches!(
            err,
            PlanArtifactError::TooManySteps { max, .. } if max == PLAN_MODE_MAX_STEPS
        ));
    }

    #[test]
    fn plan_mode_still_checks_step_fields_and_no_task() {
        let mut dup = multi(2);
        dup.steps[1].id = "s1".into();
        assert!(
            validate_agent_reply_plan_v1_plan_mode(&dup).is_err(),
            "id 重复"
        );

        let mut empty_desc = multi(2);
        empty_desc.steps[0].description = "   ".into();
        assert!(
            validate_agent_reply_plan_v1_plan_mode(&empty_desc).is_err(),
            "description 为空"
        );

        let no_task_with_steps = AgentReplyPlanV1 {
            no_task: true,
            ..multi(1)
        };
        assert!(
            validate_agent_reply_plan_v1_plan_mode(&no_task_with_steps).is_err(),
            "no_task 与 steps 互斥"
        );

        let no_task_empty = AgentReplyPlanV1 {
            no_task: true,
            steps: Vec::new(),
            ..multi(0)
        };
        assert!(validate_agent_reply_plan_v1_plan_mode(&no_task_empty).is_ok());
    }
}

#[cfg(test)]
mod validate_workflow_binding_tests {
    use super::super::types::{AgentReplyPlanV1, PlanArtifactError, PlanStepV1};

    use super::{
        validate_plan_binds_workflow_validate_nodes, validate_plan_workflow_node_ids_subset,
    };

    fn step(id: &str, desc: &str, wf: Option<&str>) -> PlanStepV1 {
        PlanStepV1 {
            id: id.into(),
            description: desc.into(),
            workflow_node_id: wf.map(str::to_string),
            executor_kind: None,
        }
    }

    #[test]
    fn validate_subset_trims_workflow_node_id_in_plan() {
        let plan = AgentReplyPlanV1 {
            plan_type: "agent_reply_plan".into(),
            version: 1,
            steps: vec![step("s1", "x", Some("  n1  "))],
            no_task: false,
        };
        assert!(validate_plan_workflow_node_ids_subset(&plan, &["n1".into()]).is_ok());
    }

    #[test]
    fn validate_only_binding_multiset_mismatch_detail() {
        let plan = AgentReplyPlanV1 {
            plan_type: "agent_reply_plan".into(),
            version: 1,
            steps: vec![step("a", "1", Some("x")), step("b", "2", Some("y"))],
            no_task: false,
        };
        let err = validate_plan_binds_workflow_validate_nodes(&plan, &["x".into(), "x".into()])
            .expect_err("multiset mismatch");
        assert!(matches!(
            err,
            PlanArtifactError::ValidateOnlyPlanNodeBindingMismatch {
                detail: "workflow_node_id_multiset_must_match_nodes"
            }
        ));
    }
}
