//! `#1660` 切片 C：`POST /chat*` 的 **`plan_confirmation`** —— 用户确认（可编辑）后的计划。
//!
//! 契约见 **`docs/design/plan_artifact_confirmation.md`**（D4 / D5 / D8）。三件事：
//!
//! 1. [`normalize_plan_confirmation`]：形状与长度校验（非法 → `PLAN_INVALID`）；
//! 2. [`find_confirmed_plan_in_messages`]：把 `plan_id` 在会话 canonical 里**重算核对**
//!    （找不到 → `PLAN_NOT_FOUND`；`expected_revision` 不符 → `PLAN_STALE`，判据在调用方）；
//! 3. [`merge_user_text_with_plan_confirmation`]：把（可能被编辑过的）步骤注入本轮 user 文本。
//!
//! **`plan_id` 只用于「确认的是哪一份计划」**，不校验步骤未被改过 —— 用户改了也算确认（D5）。

use crate::cm_types::Message;

use super::artifact_id::{PLAN_ID_HEX_LEN, PLAN_ID_PREFIX};
use super::{AgentReplyPlanV1, PlanStepV1, parse_agent_reply_plan_v1_plan_mode, plan_artifact_id};

/// 单步 `description` 的字符上限（防畸形超长；正常步骤远小于此）。
const MAX_STEP_DESCRIPTION_CHARS: usize = 2000;

/// 归一化后的 `plan_confirmation`（校验通过；可直接用于核对与注入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanConfirmationNormalized {
    /// `pa_` + 16 位**小写**十六进制。
    pub plan_id: String,
    /// 客户端看到的会话 `revision`（`conversation_saved.revision`）；`None` = 没给 ⇒ 不做防过期比对。
    pub expected_revision: Option<u64>,
    /// 用户确认（可编辑）后的步骤。`workflow_node_id` / `executor_kind` 恒 `None`：Plan 产物不带。
    pub steps: Vec<PlanStepV1>,
}

fn plan_id_shape_ok(s: &str) -> bool {
    let Some(hex) = s.strip_prefix(PLAN_ID_PREFIX) else {
        return false;
    };
    hex.len() == PLAN_ID_HEX_LEN
        && hex
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'a'..='f'))
}

/// 校验并归一化 `plan_confirmation`；`Err(String)` 供 `PLAN_INVALID` 的 400 文案直接用。
pub fn normalize_plan_confirmation(
    plan_id: &str,
    expected_revision: Option<u64>,
    steps: &serde_json::Value,
) -> Result<PlanConfirmationNormalized, String> {
    let plan_id = plan_id.trim();
    if !plan_id_shape_ok(plan_id) {
        return Err(format!(
            "plan_confirmation.plan_id 非法（须为 `{PLAN_ID_PREFIX}` + {PLAN_ID_HEX_LEN} 位小写十六进制）"
        ));
    }
    let arr = steps
        .as_array()
        .ok_or_else(|| "plan_confirmation.steps 须为数组".to_string())?;
    if arr.is_empty() {
        return Err("plan_confirmation.steps 不能为空（至少 1 步）".to_string());
    }
    if arr.len() > super::PLAN_MODE_MAX_STEPS {
        return Err(format!(
            "plan_confirmation.steps 过多（上限 {} 步，收到 {}）",
            super::PLAN_MODE_MAX_STEPS,
            arr.len()
        ));
    }
    let mut seen: Vec<String> = Vec::with_capacity(arr.len());
    let mut out: Vec<PlanStepV1> = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        out.push(normalize_plan_confirmation_step(i, item, &mut seen)?);
    }
    Ok(PlanConfirmationNormalized {
        plan_id: plan_id.to_string(),
        expected_revision,
        steps: out,
    })
}

/// 单步校验（`id` 语法与去重、`description` 非空与长度、拒绝未知字段）。
fn normalize_plan_confirmation_step(
    index: usize,
    item: &serde_json::Value,
    seen: &mut Vec<String>,
) -> Result<PlanStepV1, String> {
    let Some(obj) = item.as_object() else {
        return Err(format!("plan_confirmation.steps[{index}] 须为对象"));
    };
    if let Some(k) = obj.keys().find(|k| *k != "id" && *k != "description") {
        return Err(format!(
            "plan_confirmation.steps[{index}] 含未知字段 `{k}`（只接受 id / description）"
        ));
    }
    let raw_id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
    if raw_id != raw_id.trim() {
        return Err(format!(
            "plan_confirmation.steps[{index}].id 首尾不得含空白"
        ));
    }
    let id = raw_id;
    if !super::types::plan_step_id_syntax_ok(id) {
        return Err(format!(
            "plan_confirmation.steps[{index}].id 非法（须 ASCII 字母数字开头、仅含 - _ . /、长度 ≤ 128）"
        ));
    }
    if seen.iter().any(|s| s == id) {
        return Err(format!("plan_confirmation.steps[{index}].id 重复：`{id}`"));
    }
    let description = obj
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if description.is_empty() {
        return Err(format!(
            "plan_confirmation.steps[{index}].description 不能为空"
        ));
    }
    if description.chars().count() > MAX_STEP_DESCRIPTION_CHARS {
        return Err(format!(
            "plan_confirmation.steps[{index}].description 过长（上限 {MAX_STEP_DESCRIPTION_CHARS} 字符）"
        ));
    }
    seen.push(id.to_string());
    Ok(PlanStepV1 {
        id: id.to_string(),
        description: description.to_string(),
        workflow_node_id: None,
        executor_kind: None,
    })
}

/// 在会话 canonical 里找与 `plan_id` 匹配的**最近**一份计划（从后往前扫 assistant **可见正文**）。
///
/// 与 SSE 下发同一口径（[`parse_agent_reply_plan_v1_plan_mode`]，**不**合并思维链）：帧是从可见正文
/// 算出来的，核对也只能按它重算，否则「正文里没有、思维链里有」的回合会莫名确认成功。
pub fn find_confirmed_plan_in_messages(
    messages: &[Message],
    plan_id: &str,
) -> Option<AgentReplyPlanV1> {
    for m in messages.iter().rev() {
        if m.role != "assistant" {
            continue;
        }
        let Some(text) = crate::cm_types::message_content_as_str(&m.content) else {
            continue;
        };
        let Ok(plan) = parse_agent_reply_plan_v1_plan_mode(text) else {
            continue;
        };
        if plan_artifact_id(&plan) == plan_id {
            return Some(plan);
        }
    }
    None
}

/// 把确认（可编辑）后的步骤合并进本轮 user 文本。
///
/// 用与模型既有约定同形的 `agent_reply_plan` JSON 围栏（模型已经在终答门控/重写里见过它），
/// 避免再教一套自造格式。
pub fn merge_user_text_with_plan_confirmation(
    expanded_user_text: String,
    confirmation: Option<&PlanConfirmationNormalized>,
) -> String {
    let Some(pc) = confirmation else {
        return expanded_user_text;
    };
    let plan = AgentReplyPlanV1 {
        plan_type: "agent_reply_plan".into(),
        version: 1,
        no_task: false,
        steps: pc.steps.clone(),
    };
    let json =
        super::agent_reply_plan_v1_to_json_string(&plan).unwrap_or_else(|_| "{}".to_string());
    let mut block = String::from("\n\n---\n**已确认的计划**（`plan_id=");
    block.push_str(&pc.plan_id);
    block.push_str(
        "`）—— 用户已确认，**按下列步骤依次执行**（顺序即执行顺序，勿再重排或裁剪）：\n\n```json\n",
    );
    block.push_str(&json);
    block.push_str("\n```\n");
    if expanded_user_text.trim().is_empty() {
        block.trim_start().to_string()
    } else {
        let mut out = expanded_user_text;
        out.push_str(&block);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_types::Message;

    fn id() -> String {
        "pa_0123456789abcdef".to_string()
    }

    fn steps_json() -> serde_json::Value {
        serde_json::json!([
            {"id": "s1", "description": "读 README"},
            {"id": "s2", "description": "改那一段"}
        ])
    }

    #[test]
    fn normalizes_two_steps() {
        let pc = normalize_plan_confirmation(&id(), Some(42), &steps_json()).expect("ok");
        assert_eq!(pc.plan_id, id());
        assert_eq!(pc.expected_revision, Some(42));
        assert_eq!(pc.steps.len(), 2);
        assert_eq!(pc.steps[1].description, "改那一段");
        assert!(pc.steps[0].workflow_node_id.is_none());
    }

    #[test]
    fn rejects_bad_plan_id_shape() {
        for bad in [
            "",
            "pa_",
            "pa_0123",
            "PA_0123456789abcdef",
            "pa_0123456789ABCDEF",
            "xx_0123456789abcdef",
        ] {
            assert!(
                normalize_plan_confirmation(bad, None, &steps_json()).is_err(),
                "应拒绝 plan_id={bad:?}"
            );
        }
    }

    #[test]
    fn rejects_bad_steps() {
        let cases: Vec<(&str, serde_json::Value)> = vec![
            ("非数组", serde_json::json!({"id": "s1"})),
            ("空数组", serde_json::json!([])),
            (
                "超上限",
                serde_json::Value::Array(
                    (0..=super::super::PLAN_MODE_MAX_STEPS)
                        .map(|i| serde_json::json!({"id": format!("s{i}"), "description": "x"}))
                        .collect(),
                ),
            ),
            (
                "id 非法",
                serde_json::json!([{"id": " bad", "description": "x"}]),
            ),
            (
                "id 重复",
                serde_json::json!([{"id": "s1", "description": "x"}, {"id": "s1", "description": "y"}]),
            ),
            (
                "description 空",
                serde_json::json!([{"id": "s1", "description": "   "}]),
            ),
            (
                "未知字段",
                serde_json::json!([{"id": "s1", "description": "x", "workflow_node_id": "n"}]),
            ),
        ];
        for (why, steps) in cases {
            assert!(
                normalize_plan_confirmation(&id(), None, &steps).is_err(),
                "应拒绝：{why}"
            );
        }
    }

    #[test]
    fn finds_plan_in_assistant_visible_content_only() {
        let plan = "```json\n{\"type\":\"agent_reply_plan\",\"version\":1,\"steps\":[{\"id\":\"s1\",\"description\":\"读 README\"}]}\n```";
        let parsed = parse_agent_reply_plan_v1_plan_mode(plan).expect("plan");
        let pid = plan_artifact_id(&parsed);

        let messages = vec![
            Message::user_only("帮我改 README"),
            Message::assistant_only(plan),
        ];
        assert!(find_confirmed_plan_in_messages(&messages, &pid).is_some());
        assert!(
            find_confirmed_plan_in_messages(&messages, "pa_ffffffffffffffff").is_none(),
            "plan_id 对不上就该找不到"
        );

        // 只在思维链里 ⇒ 找不到（与下发口径一致：正文里没有，用户也没看过）。
        let mut reasoning_only = Message::assistant_only("我先说明一下方案。");
        reasoning_only.reasoning_content = Some(plan.to_string());
        let messages = vec![Message::user_only("帮我改 README"), reasoning_only];
        assert!(find_confirmed_plan_in_messages(&messages, &pid).is_none());
    }

    #[test]
    fn artifact_id_passes_confirmation_shape_check() {
        // 下发的 `plan_id` 必须能通过确认侧的校验 —— 两边不同步会表现成「刚发的计划确认不了」。
        let pc = normalize_plan_confirmation(&id(), None, &steps_json()).expect("ok");
        let plan = AgentReplyPlanV1 {
            plan_type: "agent_reply_plan".into(),
            version: 1,
            no_task: false,
            steps: pc.steps.clone(),
        };
        let plan_id = plan_artifact_id(&plan);
        assert!(
            normalize_plan_confirmation(&plan_id, None, &steps_json()).is_ok(),
            "SSE 下发的 plan_id 须能通过确认侧校验：{plan_id}"
        );
    }

    #[test]
    fn merges_steps_into_user_text() {
        let pc = normalize_plan_confirmation(&id(), None, &steps_json()).expect("ok");
        let out = merge_user_text_with_plan_confirmation("开始做".to_string(), Some(&pc));
        assert!(out.starts_with("开始做"));
        assert!(out.contains("已确认的计划"));
        assert!(out.contains(&id()));
        assert!(
            out.contains("\"description\":\"改那一段\""),
            "steps 要带进上下文：{out}"
        );
        // 空 user 文本（只点「确认」）⇒ 块本身即消息（`trim_start` 后以 `---` 开头）
        let only = merge_user_text_with_plan_confirmation("   ".to_string(), Some(&pc));
        assert!(only.starts_with("---\n**已确认的计划**"), "{only}");
        // 没确认 ⇒ 原样返回
        assert_eq!(
            merge_user_text_with_plan_confirmation("开始做".to_string(), None),
            "开始做"
        );
    }
}
