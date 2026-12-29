//! `e2e_scenario` 的单元测试：**最终回复口径**（[`super::final_assistant_text`]）。
//!
//! 回归来源：一次真机工具回合（GLM-5.4）跑出「成功 ✅ / 期望输出匹配 ❌ / 末条角色 system」
//! ——关键词匹配与预览取的是 `messages.last()`，而回合末尾追加了 `context_inject` 的
//! system 标记。`success` 只看 `turn_result.is_ok()`，于是报告自相矛盾。

use super::*;

use crate::test_fixtures::msg;

/// 工具回合的真实消息形状（摘自 `messages_final.json`）：工具链 → 短答纠偏注入的 user
/// → 完整终答 assistant → 末尾的 `context_inject` system 标记。
fn tool_turn_messages() -> Vec<Message> {
    vec![
        msg("system", "你是运行在用户本地环境中的通用助手"),
        msg("user", "请读取工作区里的 hello.txt"),
        msg("assistant", "GLM_TOOL_OK"),
        msg(
            "user",
            "【编排纠偏】本轮工具已执行并产生结果，但助手终答为空或过短",
        ),
        msg("assistant", "已读取 hello.txt，文件内容为 GLM_TOOL_OK。"),
        msg(
            "system",
            r#"{"kind":"context_inject","title":"本轮已注入上下文"}"#,
        ),
    ]
}

fn scenario_expecting(keyword: &str) -> TestScenario {
    TestScenario {
        name: "t".to_string(),
        user_message: "u".to_string(),
        workspace_files: Vec::new(),
        expected_output_contains: vec![keyword.to_string()],
        expected_tool_used: None,
        allowed_tools: None,
    }
}

#[test]
fn final_reply_skips_trailing_bookkeeping_messages() {
    let messages = tool_turn_messages();
    assert_eq!(
        final_assistant_text(&messages),
        Some("已读取 hello.txt，文件内容为 GLM_TOOL_OK。"),
        "最终回复 = 最后一条**带正文的 assistant**；末条是 system 簿记消息，不能当回复读"
    );
}

/// 修复前 `expected_output_matched` 判在 `messages.last()`（那条 system 标记）上 → 恒 false。
#[test]
fn expected_output_matches_the_final_assistant_reply() {
    let metrics = extract_metrics(
        &scenario_expecting("GLM_TOOL_OK"),
        &tool_turn_messages(),
        true,
        0,
        None,
    );
    assert!(
        metrics.expected_output_matched,
        "关键词在最终回复里（不在末条 system 里）"
    );
    assert!(
        metrics.final_output_preview.starts_with("已读取"),
        "{:?}",
        metrics.final_output_preview
    );
    // `last_role` 仍是**字面**末条（诊断用），与「最终回复」口径分开，别拿它判断回复角色。
    assert_eq!(metrics.last_role, "system");
}

/// 没有 assistant 正文（回合直接失败 / 只有空白正文）→ 预览空、匹配 false，且不 panic。
#[test]
fn no_assistant_text_yields_empty_preview_and_no_match() {
    let messages = vec![
        msg("system", "s"),
        msg("user", "u"),
        msg("assistant", "   "),
        msg("system", r#"{"kind":"context_inject"}"#),
    ];
    assert_eq!(final_assistant_text(&messages), None, "纯空白正文不算回复");
    let metrics = extract_metrics(
        &scenario_expecting("x"),
        &messages,
        false,
        0,
        Some("boom".to_string()),
    );
    assert_eq!(metrics.final_output_preview, "");
    assert!(!metrics.expected_output_matched);
}

/// 无期望关键词时恒为匹配（既有语义，别被上面的修复带偏）。
#[test]
fn empty_expectation_always_matches() {
    let mut scenario = scenario_expecting("x");
    scenario.expected_output_contains.clear();
    let metrics = extract_metrics(&scenario, &tool_turn_messages(), true, 0, None);
    assert!(metrics.expected_output_matched);
}
