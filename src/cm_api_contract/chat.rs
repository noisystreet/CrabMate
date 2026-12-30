//! `POST /chat*` 等 JSON 体（不含依赖运行时快照类型的会话消息响应）。

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

use crate::cm_api_contract::api::ApiError;
use crate::cm_api_contract::chat_keys::{
    reject_unknown_async_chat_body_keys, reject_unknown_chat_body_keys,
};
use crate::cm_api_contract::conversation_title::ConversationTitleSource;

fn schema_open_json_object(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "object",
        "additionalProperties": true,
        "description": "键为题目的 id，值为字符串（或 JSON 数字/布尔，服务端会规范为字符串）。"
    })
}

fn schema_session_mode(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": ["string", "null"],
        "enum": ["ask", "plan", "act"],
        "description": "Session capability mode (orthogonal to agent_role). ask/plan → readonly tools; act → full tools ∩ role allowlist. Default from config default_session_mode."
    })
}

fn schema_permission_level(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": ["string", "null"],
        "enum": ["chat", "read", "workspace", "approved", "unrestricted"],
        "description": "Session permission level intent (L0–L4). Never raises the effective level: it is clamped by `permission_level_max`, the role cap and the session mode. Omit to keep the conversation's persisted level. See docs/design/permission_levels.md."
    })
}

fn schema_open_object_array(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": true
        },
        "description": "OpenAI 兼容 chat messages 对象数组"
    })
}

/// 用户对澄清问卷的作答；与 SSE `clarification_questionnaire.questionnaire_id` 及题目 `id` 对齐。
#[derive(Deserialize, Serialize, Clone, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClarifyQuestionnaireAnswersBody {
    pub questionnaire_id: String,
    /// 键为题目的 `id`，值为字符串（或 JSON 数字/布尔，服务端会规范为字符串）。
    #[serde(default)]
    #[schemars(schema_with = "schema_open_json_object")]
    pub answers: serde_json::Value,
}

/// `POST /chat*` 的 **`plan_confirmation`**（`#1660` 切片 C）：把 SSE `plan_artifact` 帧给的
/// 计划**确认**回来（步骤可被用户编辑）。
///
/// 服务端用它做三件事：按 `plan_id` 在会话 canonical 里**重算核对**（`PLAN_NOT_FOUND` / `PLAN_STALE`
/// / `PLAN_INVALID`，见 `cm_agent::plan_artifact::confirmation`），再把 `steps` 注入本轮 user 文本。
/// 契约见 `docs/design/plan_artifact_confirmation.md`。
///
/// **不替你切模式**：带本字段的请求**必须**同时声明 `session_mode: "act"`（否则 400
/// `PLAN_CONFIRMATION_REQUIRES_ACT`）—— 服务端不因为「你确认了计划」就改会话模式或抬权限。
#[derive(Deserialize, Serialize, Clone, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanConfirmationBody {
    /// SSE `plan_artifact.plan_id`：`pa_` + 16 位小写十六进制（内容派生，服务端会重算比对）。
    pub plan_id: String,
    /// 客户端看到的会话 `revision`（`conversation_saved.revision`）；与当前不符 → `PLAN_STALE`。
    /// 省略 = 不做防过期比对（不推荐）。
    #[serde(default)]
    pub expected_revision: Option<u64>,
    /// 用户确认（可编辑）后的步骤数组：`[{"id": "…", "description": "…"}]`，1～12 步。
    #[serde(default)]
    #[schemars(schema_with = "schema_open_object_array")]
    pub steps: serde_json::Value,
}

/// 同步/流式对话共有字段。顶层 JSON 键白名单见 [`super::chat_keys`]；
/// 未知顶层键在自定义 [`Deserialize`] 中拒绝。
pub struct ChatRequestBody {
    pub message: String,
    pub conversation_id: Option<String>,
    pub agent_role: Option<String>,
    /// 本回合会话工作模式：`ask` / `plan` / `act`。
    pub session_mode: Option<String>,
    /// 本回合申请的会话权限等级（`chat` / `read` / `workspace` / `approved` / `unrestricted`）。
    ///
    /// **只收窄不提权**：生效值仍取 min(申请, 上限, 角色上限)，`ask` / `plan` 再钳到 ≤ `read`。
    /// 省略表示沿用该会话已持久化的等级（设计 `permission_levels.md` §16.1）。
    pub permission_level: Option<String>,
    pub approval_session_id: Option<String>,
    pub temperature: Option<f64>,
    pub seed: Option<i64>,
    pub seed_policy: Option<String>,
    pub client_llm: Option<ClientLlmBody>,
    pub executor_llm: Option<ExecutorLlmBody>,
    pub readonly_tool_ttl_cache_secs: Option<u64>,
    pub stream_resume: Option<StreamResumeBody>,
    pub client_sse_protocol: Option<u8>,
    pub image_urls: Vec<String>,
    pub clarify_questionnaire_answers: Option<ClarifyQuestionnaireAnswersBody>,
    /// `#1660` 切片 C：把 SSE `plan_artifact` 给的计划确认回来（步骤可编辑）。
    pub plan_confirmation: Option<PlanConfirmationBody>,
}

/// `POST /chat/async`：与 [`ChatRequestBody`] 同形，另可选 `webhook_url` / `webhook_secret`。
pub struct ChatAsyncRequestBody {
    pub chat: ChatRequestBody,
    /// 非空时：任务进入 **`completed`** / **`failed`** 后向该 URL **POST** JSON。
    pub webhook_url: Option<String>,
    /// 可选：与 Webhook 一并发送 **`X-Crabmate-Webhook-Secret`**（**勿**在日志中输出完整值）。
    pub webhook_secret: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct ChatAsyncSubmitResponseBody {
    pub job_id: u64,
    /// 初始状态恒为 **`pending`**。
    pub status: &'static str,
    pub conversation_id: String,
}

#[derive(Serialize, JsonSchema)]
pub struct ChatJobStatusResponseBody {
    pub job_id: u64,
    pub status: String,
    pub conversation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

#[derive(Deserialize, Serialize, Clone, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StreamResumeBody {
    pub job_id: u64,
    /// 已收到的最大 SSE `id`（无则 0）；可与 `Last-Event-ID` 合并取 max。
    #[serde(default)]
    pub after_seq: Option<u64>,
}

/// `ChatRequestBody::client_llm` 的 JSON 形状（与前端 `client_llm` 对象一致）。
#[derive(Deserialize, Serialize, Default, Clone, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClientLlmBody {
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    /// 可选：模型上下文窗口 token 上限（输入+输出），仅本回合。
    #[serde(default)]
    pub llm_context_tokens: Option<u64>,
    /// 可选：本回合覆盖供应商 **`thinking`** 相关开关；**`server`** / 省略表示跟随服务端配置。
    #[serde(default)]
    pub llm_thinking_mode: Option<String>,
}

/// `ChatRequestBody::executor_llm` 的 JSON 形状（与前端 `executor_llm` 对象一致）。
#[derive(Deserialize, Serialize, Default, Clone, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutorLlmBody {
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

/// `GET /conversation/messages` 响应中的 tiktoken 快照（OpenAPI / HTTP 契约）。
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq, JsonSchema)]
pub struct TiktokenPromptTokensOpenApi {
    pub prompt_tokens: u32,
    pub tiktoken_model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_input_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserved_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_schema_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counting_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_input_tokens: Option<u64>,
}

/// 与 Client `CURRENT_LAYOUT_SCHEMA_VERSION`（Web 块布局 **2**）对齐；有元数据时写入 [`ConversationLayoutMeta`]。
pub const CONVERSATION_LAYOUT_SCHEMA_VERSION_V2: u32 = 2;

/// 单条 canonical 段（B2/E2 可选 hydration 键；旧会话可整段省略）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct ConversationLayoutSegment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub segment_id: String,
    pub segment_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_tool_call_id: Option<String>,
    pub sequence: u32,
}

/// `GET /conversation/messages` 可选布局元数据。
///
/// **会话级**（与 `revision` 同范围），**不**随 `limit` / `before_index` 对 `messages` 分页切片。
/// 落盘 JSON 与本类型 serde 相同。新保存写入该对象；旧行可省略。
/// 官方 Web（B3）：双读本字段记差分（行数/角色序/文本 hash）；GET 还原的历史行保持 legacy id，
/// 不把流式活键（`turn-commentary-*` / `turn-final-answer`）stamp 到持久化水合行。无本字段则纯 legacy。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct ConversationLayoutMeta {
    pub layout_schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<ConversationLayoutSegment>,
}

/// `GET /conversation/messages` 响应 OpenAPI 形状（`messages` 为 OpenAI 兼容对象数组）。
#[derive(Serialize, JsonSchema)]
pub struct ConversationMessagesResponseBodyOpenApi {
    pub conversation_id: String,
    pub revision: u64,
    /// 生效会话标题（显式优先，否则从首条**真实**用户消息派生）；`title_source == "none"` 时省略，
    /// 占位文案由客户端决定。口径与 `PATCH /conversation/{conversation_id}` 同一份。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 标题来源：`explicit` / `derived` / `none`。
    pub title_source: ConversationTitleSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_agent_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_session_mode: Option<String>,
    /// 会话持久化的等级**意图**（设计 §16.1 的「写」段）；`None` = 从未指定，按配置默认。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_permission_level: Option<String>,
    /// 按**当前**配置重算的**生效**等级（`min()` 链之后）。
    ///
    /// 与 `active_*` 并列回传是必须的：等级会被 ceiling / 角色上限 / `ask`·`plan` 三重钳制，
    /// 只回显一个值就会出现「我明明切了 L4，怎么还是只读」且无从排查（设计 §16.1）。
    /// 注意它是**投影**而不是历史记录：`POST /config/reload` 把 `permission_level_max` 调低后，
    /// 既有会话此处的值会跟着变低；那一回合当时实际生效的等级不会被任何字段留存。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_permission_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiktoken_prompt_tokens: Option<TiktokenPromptTokensOpenApi>,
    /// 会话级布局元数据。**必填**（E4/S3 起）：缺失 / 不可用不是「字段省略」，而是服务端错误
    /// （`CONVERSATION_LAYOUT_MISSING`），由 `crabmate backfill-layout` 先回填。不随本页 `messages` 窗口切片。
    pub layout: ConversationLayoutMeta,
    /// 可选的模型视图回放配方；旧会话为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(schema_with = "schema_open_object_array")]
    pub context_artifacts: Vec<serde_json::Value>,
    /// 可选：该会话已归档（被移出 canonical）的原文行；仅查询带 `include_archive=true` 时非空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(schema_with = "schema_open_object_array")]
    pub archive: Vec<serde_json::Value>,
    #[schemars(schema_with = "schema_open_object_array")]
    pub messages: Vec<serde_json::Value>,
    /// 过滤后（客户端可见）的消息总条数，不随本页窗口变化。
    #[serde(default)]
    pub total_count: u32,
    /// 本页首条在过滤后序列中的下标；`has_older` 为真时可原样用作下一次的 `before_index`。
    #[serde(default)]
    pub window_start_index: u32,
    /// 是否还有更早的页（等价于 `window_start_index > 0`）。
    #[serde(default)]
    pub has_older: bool,
}

/// `POST /chat/async` OpenAPI 形状：与 [`ChatRequestBodyWire`] 同形扁平 JSON + 可选 webhook 字段。
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ChatAsyncRequestBodyOpenApi {
    #[schemars(flatten)]
    chat: ChatRequestBodyWire,
    /// 非空时：任务进入 `completed` / `failed` 后向该 URL POST JSON（须 http/https）。
    webhook_url: Option<String>,
    /// 可选：Webhook 请求头 `X-Crabmate-Webhook-Secret`（勿在日志输出完整值）。
    webhook_secret: Option<String>,
}

/// `POST /chat` / `POST /chat/stream` 请求的 JSON 线型（OpenAPI 与 [`ChatRequestBody`] 反序列化同源）。
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatRequestBodyWire {
    pub message: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default, rename = "agent_role")]
    pub agent_role: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "schema_session_mode")]
    pub session_mode: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "schema_permission_level")]
    pub permission_level: Option<String>,
    #[serde(default)]
    pub approval_session_id: Option<String>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub seed_policy: Option<String>,
    #[serde(default)]
    pub client_llm: Option<ClientLlmBody>,
    #[serde(default)]
    pub executor_llm: Option<ExecutorLlmBody>,
    #[serde(default)]
    pub readonly_tool_ttl_cache_secs: Option<u64>,
    #[serde(default)]
    pub stream_resume: Option<StreamResumeBody>,
    #[serde(default, rename = "client_sse_protocol")]
    pub client_sse_protocol: Option<u8>,
    #[serde(default)]
    pub image_urls: Vec<String>,
    #[serde(default)]
    pub clarify_questionnaire_answers: Option<ClarifyQuestionnaireAnswersBody>,
    /// `#1660` 切片 C：`plan_confirmation`（见 [`PlanConfirmationBody`]）。
    #[serde(default)]
    pub plan_confirmation: Option<PlanConfirmationBody>,
}

impl From<ChatRequestBodyWire> for ChatRequestBody {
    fn from(s: ChatRequestBodyWire) -> Self {
        ChatRequestBody {
            message: s.message,
            conversation_id: s.conversation_id,
            agent_role: s.agent_role,
            session_mode: s.session_mode,
            permission_level: s.permission_level,
            approval_session_id: s.approval_session_id,
            temperature: s.temperature,
            seed: s.seed,
            seed_policy: s.seed_policy,
            client_llm: s.client_llm,
            executor_llm: s.executor_llm,
            readonly_tool_ttl_cache_secs: s.readonly_tool_ttl_cache_secs,
            stream_resume: s.stream_resume,
            client_sse_protocol: s.client_sse_protocol,
            image_urls: s.image_urls,
            clarify_questionnaire_answers: s.clarify_questionnaire_answers,
            plan_confirmation: s.plan_confirmation,
        }
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatApprovalRequestBody {
    pub approval_session_id: String,
    pub decision: String,
}

#[derive(Serialize, JsonSchema)]
pub struct ChatApprovalResponseBody {
    pub ok: bool,
}

/// Web：将会话在服务端截断到第 `before_user_ordinal` 条**普通**用户消息之前。
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatBranchRequestBody {
    pub conversation_id: String,
    /// 从此序号对应的用户消息起（含）全部丢弃。
    pub before_user_ordinal: u64,
    /// 截断前客户端所知的 `revision`。
    pub expected_revision: u64,
}

#[derive(Serialize, JsonSchema)]
pub struct ChatBranchResponseBody {
    pub ok: bool,
    pub revision: u64,
}

#[derive(Serialize, JsonSchema)]
pub struct ChatResponseBody {
    pub reply: String,
    pub conversation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_revision: Option<u64>,
}

/// `GET /conversation/messages` 查询串。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationMessagesQuery {
    pub conversation_id: String,
    /// 分页：每页条数；省略或 `0` 表示返回过滤后的全量。
    #[serde(default)]
    pub limit: Option<u32>,
    /// 分页：取该下标**之前**的更早消息；省略表示取尾部一页。
    #[serde(default)]
    pub before_index: Option<u32>,
    /// 可选：为 `true` 时在响应 `archive` 字段返回该会话已归档（被移出 canonical）的原文；
    /// 默认 `false` 不返回（保持体积与旧客户端兼容）。
    #[serde(default)]
    pub include_archive: Option<bool>,
}

/// `GET /conversation/messages` 响应（消息行类型由调用方绑定）。
#[derive(serde::Serialize)]
pub struct ConversationMessagesResponseBody<M> {
    pub conversation_id: String,
    pub revision: u64,
    /// 生效会话标题（显式优先，否则派生）；`None` = `title_source == None`，客户端自定占位。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 标题来源：`explicit` / `derived` / `none`。
    pub title_source: ConversationTitleSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_agent_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_session_mode: Option<String>,
    /// 会话持久化的等级意图（`active_permission_level`）；`None` 表示从未指定。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_permission_level: Option<String>,
    /// 按当前配置重算的生效等级（`min()` 链之后；省略 = 未接线，仅测试路径）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_permission_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiktoken_prompt_tokens: Option<crate::cm_types::TiktokenPromptTokensSnapshot>,
    /// 会话级布局元数据。**必填**（E4/S3 起）：缺失 / 不可用不是「字段省略」，而是服务端错误
    /// （`CONVERSATION_LAYOUT_MISSING`），须先跑 `crabmate backfill-layout`。不随本页 `messages` 窗口切片。
    pub layout: ConversationLayoutMeta,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_artifacts: Vec<serde_json::Value>,
    /// 可选：该会话已归档（被移出 canonical）的原文行；仅查询带 `include_archive=true` 时非空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archive: Vec<M>,
    pub messages: Vec<M>,
    /// 过滤后（客户端可见）的消息总条数，不随本页窗口变化。
    #[serde(default)]
    pub total_count: u32,
    /// 本页首条在过滤后序列中的下标；`has_older` 为真时可原样用作下一次的 `before_index`。
    #[serde(default)]
    pub window_start_index: u32,
    /// 是否还有更早的页（等价于 `window_start_index > 0`）。
    #[serde(default)]
    pub has_older: bool,
}

fn chat_request_body_from_json(v: serde_json::Value) -> Result<ChatRequestBody, String> {
    let obj = v
        .as_object()
        .ok_or_else(|| "expected JSON object".to_string())?;
    reject_unknown_chat_body_keys(obj)?;
    let inner: ChatRequestBodyWire = serde_json::from_value(v).map_err(|e| e.to_string())?;
    Ok(inner.into())
}

fn chat_async_request_body_from_json(v: serde_json::Value) -> Result<ChatAsyncRequestBody, String> {
    let mut map = match v.as_object().cloned() {
        Some(m) => m,
        None => return Err("expected JSON object".to_string()),
    };
    reject_unknown_async_chat_body_keys(&map)?;
    let webhook_url = take_async_webhook_string(&mut map, "webhook_url")?;
    let webhook_secret = take_async_webhook_string(&mut map, "webhook_secret")?;
    let chat_val = serde_json::Value::Object(map);
    let inner: ChatRequestBodyWire = serde_json::from_value(chat_val).map_err(|e| e.to_string())?;
    Ok(ChatAsyncRequestBody {
        chat: inner.into(),
        webhook_url,
        webhook_secret,
    })
}

fn take_async_webhook_string(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &'static str,
) -> Result<Option<String>, String> {
    match map.remove(key) {
        None => Ok(None),
        Some(v) if v.is_null() => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{key} 须为 JSON 字符串或省略")),
    }
}

impl<'de> Deserialize<'de> for ChatRequestBody {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let v = serde_json::Value::deserialize(deserializer)?;
        chat_request_body_from_json(v).map_err(serde::de::Error::custom)
    }
}

impl<'de> Deserialize<'de> for ChatAsyncRequestBody {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let v = serde_json::Value::deserialize(deserializer)?;
        chat_async_request_body_from_json(v).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod b5_roundtrip_serde_tests {
    use super::*;
    use crate::cm_api_contract::chat_keys::CHAT_REQUEST_BODY_ALLOWED_KEYS;

    #[test]
    fn chat_request_body_wire_roundtrip_serde() {
        let wire = ChatRequestBodyWire {
            message: "hi".into(),
            conversation_id: Some("conv-1".into()),
            agent_role: None,
            session_mode: Some("act".into()),
            permission_level: Some("read".into()),
            approval_session_id: None,
            temperature: Some(0.5),
            seed: None,
            seed_policy: None,
            client_llm: None,
            executor_llm: None,
            readonly_tool_ttl_cache_secs: None,
            stream_resume: None,
            client_sse_protocol: Some(2),
            image_urls: vec![],
            clarify_questionnaire_answers: None,
            plan_confirmation: None,
        };
        let s = serde_json::to_string(&wire).expect("serialize wire");
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        // 出站键必须落在服务端白名单内（与 CHAT_REQUEST_BODY_ALLOWED_KEYS 一致）
        if let serde_json::Value::Object(obj) = &v {
            for k in obj.keys() {
                assert!(
                    CHAT_REQUEST_BODY_ALLOWED_KEYS.contains(&k.as_str()),
                    "unexpected outbound key: {k}"
                );
            }
        } else {
            panic!("expected JSON object");
        }
        // 服务端 `ChatRequestBody` 自定义 Deserialize（白名单 + Wire）必须接受
        let body: ChatRequestBody = serde_json::from_value(v).expect("accept via ChatRequestBody");
        assert_eq!(body.message, "hi");
        assert_eq!(body.conversation_id.as_deref(), Some("conv-1"));
        assert_eq!(body.session_mode.as_deref(), Some("act"));
        assert_eq!(body.permission_level.as_deref(), Some("read"));
    }

    #[test]
    fn chat_approval_request_roundtrip_serde() {
        let req = ChatApprovalRequestBody {
            approval_session_id: "sid-1".into(),
            decision: "allow".into(),
        };
        let s = serde_json::to_string(&req).expect("serialize approval");
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["approval_session_id"], "sid-1");
        assert_eq!(v["decision"], "allow");
        let back: ChatApprovalRequestBody =
            serde_json::from_value(v).expect("deserialize approval");
        assert_eq!(back.approval_session_id, req.approval_session_id);
        assert_eq!(back.decision, req.decision);
    }

    #[test]
    fn conversation_messages_query_include_archive_optional() {
        let q: ConversationMessagesQuery =
            serde_json::from_value(serde_json::json!({ "conversation_id": "c1" }))
                .expect("parse query without include_archive");
        assert_eq!(q.include_archive, None, "省略时默认不返回归档");
        let q: ConversationMessagesQuery = serde_json::from_value(
            serde_json::json!({ "conversation_id": "c1", "include_archive": true }),
        )
        .expect("parse query with include_archive");
        assert_eq!(q.include_archive, Some(true));
    }
}

#[cfg(test)]
mod p4_layout_contract_tests {
    use super::*;

    /// E4/S3：`layout` 必填——类型层面已不允许 `None`，序列化必须始终带出 `layout_schema_version`。
    #[test]
    fn messages_response_always_serializes_layout_key() {
        let body = ConversationMessagesResponseBody {
            conversation_id: "c1".to_string(),
            revision: 1,
            title: None,
            title_source: ConversationTitleSource::None,
            active_agent_role: None,
            active_session_mode: None,
            active_permission_level: None,
            effective_permission_level: None,
            tiktoken_prompt_tokens: None,
            layout: ConversationLayoutMeta {
                layout_schema_version: 2,
                projection_hash: None,
                segments: Vec::new(),
            },
            context_artifacts: Vec::new(),
            archive: Vec::<serde_json::Value>::new(),
            messages: Vec::<serde_json::Value>::new(),
            total_count: 0,
            window_start_index: 0,
            has_older: false,
        };
        let v = serde_json::to_value(&body).expect("serialize response body");
        assert!(v.get("layout").is_some(), "layout 键必须始终出现，got: {v}");
        assert_eq!(
            v["layout"]["layout_schema_version"].as_u64(),
            Some(2),
            "必填字段必须随响应下发，got: {v}"
        );
    }
}
