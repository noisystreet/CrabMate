//! `#1660` 切片 C：`plan_confirmation` 的请求期校验与 canonical 核对（`turn_build` 的单测）。
//!
//! 单独成文件：`turn_build.rs` 已贴着 fn-nloc 的文件行数上限（920）。

use super::{normalize_plan_confirmation_from_body, verify_plan_confirmation_against_seed};
use crate::cm_agent::plan_artifact::{parse_agent_reply_plan_v1_plan_mode, plan_artifact_id};
use crate::cm_api_contract::error_codes;
use crate::types::Message;
use crate::web::app_state::ConversationTurnSeed;
use crate::web::http_types::chat::ChatRequestBody;

fn body(json: serde_json::Value) -> ChatRequestBody {
    serde_json::from_value(json).expect("ChatRequestBody 反序列化")
}

fn confirm_json(session_mode: Option<&str>) -> serde_json::Value {
    let mut v = serde_json::json!({
        "message": "",
        "plan_confirmation": {
            "plan_id": "pa_0123456789abcdef",
            "expected_revision": 42,
            "steps": [{"id": "s1", "description": "读 README"}]
        }
    });
    if let Some(m) = session_mode {
        v["session_mode"] = serde_json::json!(m);
    }
    v
}

fn code_of(json: serde_json::Value) -> String {
    let b = body(json);
    let err = normalize_plan_confirmation_from_body(&b).expect_err("应当被拒绝");
    err.1.0.code.to_string()
}

#[test]
fn accepts_confirm_when_act_declared() {
    let b = body(confirm_json(Some("act")));
    let pc = normalize_plan_confirmation_from_body(&b)
        .ok()
        .expect("校验通过")
        .expect("应归一化出 plan_confirmation");
    assert_eq!(pc.plan_id, "pa_0123456789abcdef");
    assert_eq!(pc.expected_revision, Some(42));
    assert_eq!(pc.steps.len(), 1);
    // 没带 plan_confirmation ⇒ 直接 None（不影响既有请求）
    let plain = body(serde_json::json!({"message": "hi"}));
    assert!(normalize_plan_confirmation_from_body(&plain).is_ok());
    assert!(
        normalize_plan_confirmation_from_body(&plain)
            .ok()
            .flatten()
            .is_none()
    );
}

#[test]
fn requires_act_but_does_not_misreport_invalid_mode() {
    // 没声明 / 声明成其它模式 ⇒ PLAN_CONFIRMATION_REQUIRES_ACT（服务端不替你切模式）
    assert_eq!(
        code_of(confirm_json(None)),
        error_codes::PLAN_CONFIRMATION_REQUIRES_ACT
    );
    assert_eq!(
        code_of(confirm_json(Some("plan"))),
        error_codes::PLAN_CONFIRMATION_REQUIRES_ACT
    );
    // 模式本身就是非法值 ⇒ 仍报 INVALID_SESSION_MODE（别把两种错混成一种）
    assert_eq!(
        code_of(confirm_json(Some("yolo"))),
        error_codes::INVALID_SESSION_MODE
    );
}

#[test]
fn rejects_malformed_steps_with_plan_invalid() {
    let mut v = confirm_json(Some("act"));
    v["plan_confirmation"]["steps"] = serde_json::json!([]);
    assert_eq!(code_of(v), error_codes::PLAN_INVALID);

    let mut v = confirm_json(Some("act"));
    v["plan_confirmation"]["plan_id"] = serde_json::json!("pa_xyz");
    assert_eq!(code_of(v), error_codes::PLAN_INVALID);
}

fn seed(messages: Vec<Message>, rev: Option<u64>) -> ConversationTurnSeed {
    ConversationTurnSeed {
        messages,
        expected_revision: rev,
        persisted_active_agent_role: None,
        persisted_active_session_mode: None,
        persisted_active_permission_level: None,
        persisted_title: None,
        layout: None,
    }
}

fn plan_message() -> (Message, String) {
    let text = "先看再改。\n```json\n{\"type\":\"agent_reply_plan\",\"version\":1,\"steps\":[{\"id\":\"s1\",\"description\":\"读 README\"}]}\n```";
    let plan = parse_agent_reply_plan_v1_plan_mode(text).expect("plan");
    (Message::assistant_only(text), plan_artifact_id(&plan))
}

#[test]
fn verifies_plan_against_canonical_and_revision() {
    let (assistant, plan_id) = plan_message();
    let messages = vec![Message::user_only("帮我改 README"), assistant];
    let pc =
        |pid: &str, rev: Option<u64>| crate::cm_agent::plan_artifact::PlanConfirmationNormalized {
            plan_id: pid.to_string(),
            expected_revision: rev,
            steps: Vec::new(),
        };

    assert!(
        verify_plan_confirmation_against_seed(
            &seed(messages.clone(), Some(42)),
            &pc(&plan_id, Some(42))
        )
        .is_ok()
    );
    // revision 落后 ⇒ PLAN_STALE
    let e = verify_plan_confirmation_against_seed(
        &seed(messages.clone(), Some(43)),
        &pc(&plan_id, Some(42)),
    )
    .expect_err("应当过期");
    assert_eq!(e.code(), error_codes::PLAN_STALE);
    // plan_id 对不上 ⇒ PLAN_NOT_FOUND
    let e = verify_plan_confirmation_against_seed(
        &seed(messages, Some(42)),
        &pc("pa_ffffffffffffffff", Some(42)),
    )
    .expect_err("应当找不到");
    assert_eq!(e.code(), error_codes::PLAN_NOT_FOUND);
    // 历史里没有计划（例如被 /chat/branch 截断）⇒ PLAN_NOT_FOUND
    let e = verify_plan_confirmation_against_seed(
        &seed(vec![Message::user_only("随便聊聊")], Some(42)),
        &pc(&plan_id, None),
    )
    .expect_err("应当找不到");
    assert_eq!(e.code(), error_codes::PLAN_NOT_FOUND);
}
