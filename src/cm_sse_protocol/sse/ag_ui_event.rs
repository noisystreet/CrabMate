//! AG-UI 标准事件枚举（CrabMate 使用的子集）。
//!
//! 遵循 [AG-UI 协议](https://docs.ag-ui.com/concepts/events) 标准事件类型。
//! CrabMate 特有的非标准事件通过 `Custom` 变体承载。

use serde::Serialize;

/// AG-UI 标准事件（仅覆盖 CrabMate 需要的子集）。
///
/// 部分变体（RunStarted、TextMessage*、ReasoningMessage*、State*）暂未在 V2Encoder
/// conversion 中构造，将在后续 Phase（消息生命周期、状态同步）接入。
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum AgUiEvent {
    // ── 生命周期 ──
    RunStarted {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "runId")]
        run_id: String,
    },
    RunFinished {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "runId")]
        run_id: String,
        /// CrabMate 扩展：与 v1 `stream_ended.tiktoken_prompt_tokens` 同源；成功路径通常已先发
        /// `CUSTOM conversation_saved`，本字段作后备。
        #[serde(
            rename = "tiktokenPromptTokens",
            skip_serializing_if = "Option::is_none"
        )]
        tiktoken_prompt_tokens: Option<crate::cm_types::TiktokenPromptTokensSnapshot>,
        /// CrabMate 扩展：与 v1 `stream_ended.reason` 同源（#1472）。
        ///
        /// AG-UI 标准的 `RUN_FINISHED` **不携带结束原因**，不补这一字段的话 v2 客户端根本
        /// 看不到 `partial`（默认编码器就是 v2）。承载方式与上方 `tiktokenPromptTokens` 一致。
        reason: crate::cm_sse_protocol::StreamEndReason,
        /// CrabMate 扩展：`reason == partial` 时「还差什么」，与 v1 `stream_ended.missing` 同源。
        /// 为空时不序列化，因此对既有 v2 帧是纯增量。
        #[serde(skip_serializing_if = "Vec::is_empty")]
        missing: Vec<String>,
    },
    RunError {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "runId")]
        run_id: String,
        error: AgUiErrorBody,
    },

    // ── 文本消息 ──
    TextMessageStart {
        #[serde(rename = "messageId")]
        message_id: String,
        role: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Value>,
    },
    TextMessageContent {
        #[serde(rename = "messageId")]
        message_id: String,
        delta: String,
    },
    TextMessageEnd {
        #[serde(rename = "messageId")]
        message_id: String,
    },

    // ── 工具调用 ──
    ToolCallStart {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        name: String,
        #[serde(rename = "parentMessageId")]
        parent_message_id: String,
        /// CrabMate 扩展：与 v1 `tool_call.summary` 同源；Client 在 START 帧即可渲染卡片标题。
        #[serde(skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        /// CrabMate 扩展：与 v1 `tool_call.arguments_preview` 同源的参数预览。
        #[serde(rename = "argsPreview", skip_serializing_if = "Option::is_none")]
        args_preview: Option<String>,
        /// CrabMate 扩展：与 v1 `tool_call.arguments` 同源的完整参数 JSON（受
        /// `sse_tool_call_include_arguments` 控制，可能缺省）。
        #[serde(skip_serializing_if = "Option::is_none")]
        arguments: Option<String>,
        /// CrabMate 扩展：与 v1 `tool_call.permission_level` 同源的本回合权限等级（设计 §11.3）；
        /// 缺省省略，旧客户端忽略即可。
        #[serde(rename = "permissionLevel", skip_serializing_if = "Option::is_none")]
        permission_level: Option<String>,
    },
    ToolCallArgs {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        args: String,
    },
    ToolCallEnd {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
    },
    ToolCallResult {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        content: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Value>,
    },

    // ── Reasoning（思维链） ──
    ReasoningMessageStart {
        #[serde(rename = "messageId")]
        message_id: String,
    },
    ReasoningMessageContent {
        #[serde(rename = "messageId")]
        message_id: String,
        delta: String,
    },
    ReasoningMessageEnd {
        #[serde(rename = "messageId")]
        message_id: String,
    },

    // ── 状态同步 ──
    StateSnapshot {
        state: serde_json::Value,
    },
    StateDelta {
        state: serde_json::Value,
    },

    // ── CrabMate 扩展 ──
    Custom {
        #[serde(rename = "customType")]
        custom_type: String,
        data: serde_json::Value,
    },
}

/// AG-UI 错误体。
#[derive(Debug, Clone, Serialize)]
pub(crate) struct AgUiErrorBody {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// 与 HTTP `x-request-id` 对齐；旧客户端忽略。
    #[serde(rename = "requestId", skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// SSE `plan_artifact`（`#1660`）→ AG-UI `CUSTOM`：`data` 用 camelCase（与 `conversation_saved` 同一约定）。
///
/// 放在本模块而不是 `ag_ui_convert`：后者已在 fn-nloc 的文件行数上限（920）边上，塞不进一段
/// 独立构造；语义上它也只是为一个 `Custom` 变体备料。
pub(crate) fn plan_artifact_custom(plan_artifact: &super::protocol::PlanArtifactBody) -> AgUiEvent {
    AgUiEvent::Custom {
        custom_type: "plan_artifact".into(),
        data: serde_json::json!({
            "planId": plan_artifact.plan_id,
            "noTask": plan_artifact.no_task,
            "steps": plan_artifact
                .steps
                .iter()
                .map(|s| serde_json::json!({"id": s.id, "description": s.description}))
                .collect::<Vec<_>>(),
            "revision": plan_artifact.revision,
        }),
    }
}
