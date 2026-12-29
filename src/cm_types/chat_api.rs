//! Chat 请求体、非流式/流式响应、`Tool` 定义及取消常量。

use serde::{Deserialize, Serialize};

use super::message::Message;

/// 工具定义（传给 API）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tool {
    #[serde(rename = "type")]
    pub typ: String,
    pub function: FunctionDef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// OpenAI 兼容 **`chat/completions`** 请求体的核心字段（模型、消息、工具与采样）。
#[derive(Debug, Clone, Serialize)]
pub struct ChatRequestCore {
    pub model: String,
    pub messages: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<Tool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<String>,
    pub max_tokens: u32,
    pub temperature: f32,
    /// OpenAI 兼容 **`seed`**；`None` 则 JSON 省略该字段（由供应商默认随机性决定）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
}

/// 网关 / 厂商扩展字段（仍扁平序列化进同一 JSON 对象，见 [`ChatRequest`]）。
#[derive(Debug, Clone, Default, Serialize)]
pub struct ChatRequestVendorExtensions {
    /// MiniMax OpenAI 兼容扩展：为 `true` 时流式/非流式可将思维链与正文分离（`delta.reasoning_details` / `message.reasoning_details`）。
    #[serde(skip_serializing_if = "Option::is_none", rename = "reasoning_split")]
    pub reasoning_split: Option<bool>,
    /// 供应商扩展：**`thinking`**（智谱 GLM-5、Moonshot **kimi-k2.5**、[DeepSeek 思考模式](https://api-docs.deepseek.com/zh-cn/guides/thinking_mode) 的 **`{"type":"enabled|disabled"}`** 等）；由厂商适配器与配置拼装（见 `docs/配置说明.md`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<serde_json::Value>,
    /// DeepSeek [思考模式](https://api-docs.deepseek.com/zh-cn/guides/thinking_mode) OpenAI 兼容：**`reasoning_effort`**（如 **`high`** / **`max`**）；与显式 **`thinking: enabled`** 一并下发；省略时由网关默认。
    #[serde(skip_serializing_if = "Option::is_none", rename = "reasoning_effort")]
    pub reasoning_effort: Option<String>,
    /// OpenAI 兼容 **`response_format`**（如 DeepSeek [JSON Output](https://api-docs.deepseek.com/zh-cn/guides/json_mode) 的 `{"type":"json_object"}`）；`None` 则省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_format: Option<serde_json::Value>,
}

/// 发往供应商的 **`chat/completions`** 请求体（[`ChatRequestCore`] + [`ChatRequestVendorExtensions`]，`serde` 双层 **`flatten`** 保持原有 JSON 扁平形状）。
#[derive(Debug, Clone, Serialize)]
pub struct ChatRequest {
    #[serde(flatten)]
    pub core: ChatRequestCore,
    #[serde(flatten)]
    pub vendor: ChatRequestVendorExtensions,
}

impl std::ops::Deref for ChatRequest {
    type Target = ChatRequestCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl std::ops::DerefMut for ChatRequest {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

// ---------- 非流式响应（`stream: false` 时 chat/completions 返回体） ----------

/// `usage` 对象中的缓存统计（DeepSeek 等供应商返回）。
#[derive(Debug, Clone, Copy, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Usage {
    #[serde(alias = "prompt_tokens")]
    pub input_tokens: Option<u64>,
    #[serde(alias = "completion_tokens")]
    pub output_tokens: Option<u64>,
    /// 本次请求输入中缓存命中的 token 数。
    pub prompt_cache_hit_tokens: Option<u64>,
    /// 本次请求输入中缓存未命中的 token 数。
    pub prompt_cache_miss_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct ChatResponse {
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub usage: Option<Usage>,
}

#[derive(Debug, Deserialize)]
pub struct Choice {
    pub message: Message,
    #[serde(default)]
    pub finish_reason: String,
}

// ---------- 流式 chunk ----------

/// 流式 chunk 中的 delta（OpenAI 兼容）
#[derive(Debug, Default, Deserialize)]
pub struct StreamDelta {
    pub content: Option<String>,
    /// 推理模型流式思维链（OpenAI/DeepSeek 多为 **`reasoning_content`**；Ollama 等对 Qwen 等常为 **`reasoning`**）。
    #[serde(default, alias = "reasoning")]
    pub reasoning_content: Option<String>,
    /// MiniMax 在 **`reasoning_split: true`** 时流式返回；元素常为 `{"text": "…"}`，`text` 多为**累积**全文。
    #[serde(default)]
    pub reasoning_details: Option<Vec<serde_json::Value>>,
    #[allow(dead_code)]
    pub role: Option<String>,
    #[serde(default)]
    pub tool_calls: Option<Vec<StreamToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
pub struct StreamToolCallDelta {
    /// 流**内全局**下标（`merge_tool_call_deltas` 按它合并分片）。
    ///
    /// **故意不加 `#[serde(default)]`**：缺 `index` 时按 0 处理会把多个并行工具调用的
    /// `arguments` 拼进同一个（参数 JSON 崩掉，还看不出来）。宁可整帧被丢弃并计入
    /// `dropped_chunks` 让人看见。
    pub index: usize,
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub typ: Option<String>,
    pub function: Option<StreamFunctionDelta>,
}

#[derive(Debug, Default, Deserialize)]
pub struct StreamFunctionDelta {
    pub name: Option<String>,
    pub arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StreamChoice {
    /// 部分 OpenAI 兼容流会省略 `index`；缺省按 0 处理，避免整段 SSE 解析失败导致无输出。
    #[serde(default)]
    #[allow(dead_code)]
    pub index: u32,
    /// 部分网关的**收尾帧**只给 `finish_reason`、不带 `delta`；缺省按空 delta 处理。
    ///
    /// 没有这个 `default` 时，整帧会因反序列化失败被丢弃（静默）→ `finish_reason` 丢失 →
    /// 流被误判成「被切断」。该计数见 `sse_parser` 的 `dropped_chunks` 与那条 warn。
    #[serde(default)]
    pub delta: StreamDelta,
    pub finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StreamChunk {
    pub choices: Option<Vec<StreamChoice>>,
    /// SSE 末尾帧可能携带 usage（choices 为空时）。
    #[serde(default)]
    pub usage: Option<Usage>,
}

// TUI 中用于“人工审批”的决策结果：拒绝/允许一次/永久允许。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandApprovalDecision {
    Deny,
    AllowOnce,
    AllowAlways,
}

/// 流式输出被用户中止时 `stream_chat` 返回的 `finish_reason` 占位（非上游 API 原义）。
pub const USER_CANCELLED_FINISH_REASON: &str = "user_cancelled";

/// 层 1：流在 `[DONE]` 之前被切断且上游未给 `finish_reason` 时，`stream_chat` 返回的占位（非上游 API 原义）。
pub const STREAM_TRUNCATED_FINISH_REASON: &str = "stream_truncated";

/// 层 1：判定 `finish_reason` 是否表示「输出被截断」。命中 `length`（token 上限）或流未正常收尾的占位。
pub fn llm_finish_reason_is_truncation(finish_reason: &str) -> bool {
    finish_reason == STREAM_TRUNCATED_FINISH_REASON || finish_reason.eq_ignore_ascii_case("length")
}

/// 用户取消时协作路径使用的错误消息（与 `llm::LlmCompleteError::Cancelled` / `RunAgentTurnError` 识别一致）。
pub const LLM_CANCELLED_ERROR: &str = "已取消";

/// `/chat/stream` 任务被取消且 SSE 仍可投递时，控制面 `SsePayload::Error` 的 **`code`**（与 `docs/SSE协议.md` 一致）。
pub const SSE_STREAM_CANCELLED_CODE: &str = "STREAM_CANCELLED";

#[cfg(test)]
mod usage_tests {
    use super::Usage;

    #[test]
    fn usage_accepts_openai_prompt_and_completion_names() {
        let usage: Usage = serde_json::from_value(serde_json::json!({
            "prompt_tokens": 123,
            "completion_tokens": 45
        }))
        .expect("deserialize OpenAI usage aliases");
        assert_eq!(usage.input_tokens, Some(123));
        assert_eq!(usage.output_tokens, Some(45));
    }
}
