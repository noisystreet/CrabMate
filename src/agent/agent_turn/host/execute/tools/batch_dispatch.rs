//! 并行/串行工具批共用：信封上下文与结果 SSE 下发。

use crate::agent::per_coord::PerCoordinator;
use crate::types::Message;

use super::EmitToolResultParams;
use super::emit::emit_tool_result_sse_and_append;
use super::emit_common::{summarize_tool_call_args, tool_envelope_context};

pub(super) struct EmitToolBatchResultParams<'a> {
    pub messages: &'a mut Vec<Message>,
    pub per_coord: &'a mut PerCoordinator,
    pub cfg: &'a std::sync::Arc<crate::config::AgentConfig>,
    pub tool_outcome_recorder: &'a std::sync::Arc<crate::tool_stats::ToolOutcomeRecorder>,
    pub control: crate::agent::agent_turn::TurnControlSink<'a>,
    pub name: &'a str,
    pub args: &'a str,
    pub id: &'a str,
    pub result: String,
    /// 执行层直给的成败事实（#1430）；早退 / 缓存路径传 `unknown()`。
    pub facts: crate::cm_tool_result::ToolOutcomeFacts,
    pub reflection_inject: Option<serde_json::Value>,
    pub execution_mode: &'static str,
    pub parallel_batch_id: Option<&'a str>,
}

/// 串行/并行批共用：带执行模式信封的 tool 结果 SSE + messages 追加。
pub(super) async fn emit_tool_batch_result(
    p: EmitToolBatchResultParams<'_>,
    encoder: &dyn crate::sse::SseEncoder,
) {
    let envelope_ctx = tool_envelope_context(p.id, p.execution_mode, p.parallel_batch_id);
    emit_tool_result_sse_and_append(
        p.messages,
        p.per_coord,
        EmitToolResultParams {
            cfg: p.cfg,
            tool_outcome_recorder: p.tool_outcome_recorder,
            control: p.control,
            name: p.name,
            args: p.args,
            id: p.id,
            result: p.result,
            facts: p.facts,
            reflection_inject: p.reflection_inject,
            envelope_ctx: Some(envelope_ctx),
        },
        encoder,
    )
    .await;
}

/// 工具调用摘要（解析 args JSON 后走 `summarize_tool_call_parsed`）。
///
/// 推不出来就是 `None`（SSE 缺键），**不**用 `tool: <name>` 这类假文案兜底：
/// 那句看着像真文案，消费方无法区分「信号缺失」与「真实值」（#1604）。
pub(super) fn tool_call_summary_from_args(name: &str, args: &str) -> Option<String> {
    summarize_tool_call_args(name, args)
}

#[cfg(test)]
mod tests {
    use super::tool_call_summary_from_args;

    /// #1604：推不出来是 `None`，不得回退成 `tool: <name>` 这类占位文案。
    #[test]
    fn summary_is_none_instead_of_placeholder() {
        // `date_calc` 在 `specs/misc_basic.inc.rs` 声明 `summary: none`。
        assert_eq!(tool_call_summary_from_args("date_calc", "{}"), None);
        // args 不是 JSON（或类型不符）同样推不出来，同样 `None`。
        assert_eq!(tool_call_summary_from_args("read_file", "not-json"), None);
        // 推得出来时照旧给摘要，且内容是真实参数而非占位串。
        let real = tool_call_summary_from_args("read_file", r#"{"path":"README.md"}"#);
        let real = real.expect("read_file with a path must still summarize");
        assert!(!real.trim().is_empty());
        assert!(!real.starts_with("tool: "), "placeholder leaked: {real}");
    }
}
