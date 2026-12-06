//! OpenAPI 片段里与内容无关的共用样板（`#1240`）。
//!
//! 手写 `openapi_paths_*` 分片里，`security` 数组与 `content` 外壳曾逐字重复几十次；
//! 任何一处措辞或键名调整都要改十几遍。这里只抽**骨架**——具体 path、schema、
//! description 仍留在各分片；`routes/decl` 声明表复用同一套渲染 helper。
//!
//! 漂移由 `docs/openapi.json` 快照测试拦住：任何改动都要同步重生成快照。

use serde_json::{Value, json};

/// 受保护路由的 `security`：Bearer token 或 API-Key 二选一。
///
/// 与 `build_openapi_spec()` 的 `info.description` 里「同一密钥、二选一」的说法一致。
pub(super) fn protected_security() -> Value {
    json!([{ "bearerAuth": [] }, { "apiKeyAuth": [] }])
}

/// 响应 / 请求体的 `content` 外壳：`{ "application/json": { "schema": <schema> } }`。
pub(super) fn json_content(schema: Value) -> Value {
    json!({ "application/json": { "schema": schema } })
}

/// 受保护端点的统一 401。
///
/// 鉴权中间件 `require_web_api_bearer_auth` 在 handler **之前** 拒绝，与具体端点无关，
/// 因此由渲染器（`route_render::render_responses`）统一注入，而不是在七十多条声明里各写一遍。
/// 体是 `ApiError`（同 `web/chat_handlers/auth.rs` 的构造），并带全站 `x-request-id`。
pub(super) const UNAUTHORIZED_DESCRIPTION: &str = concat!(
    "缺少或无效的 Web API 凭证（`Authorization: Bearer <token>` 或 `X-API-Key: <token>`）；",
    "仅在服务端配置了非空共享密钥时触发（`web_api_bearer_token`），否则中间件不校验。"
);

/// 全站统一响应头 `x-request-id`：`attach_request_id` 对**每个**响应写入
/// （`web/request_id.rs`），与状态码、是否受保护无关。
pub(super) fn x_request_id_header() -> Value {
    json!({
        "description": "请求关联 id：合法的入站 `x-request-id` 会被沿用，否则由服务端生成；错误体里的 `request_id` 与之同值。",
        "schema": { "type": "string" }
    })
}

/// `Retry-After`（秒）：**仅** `/chat`、`/chat/stream` 的 429 带。
///
/// 这两个端点挂了限流中间件（`web/chat_handlers/rate_limit.rs`），值即令牌桶给出的
/// `retry_after_secs`。哪些 path 适用由 `route_render::RATE_LIMITED_PATHS` 判定。
pub(super) fn retry_after_header() -> Value {
    json!({
        "description": "建议重试等待秒数（限流令牌桶的 `retry_after_secs`）。",
        "schema": { "type": "integer", "format": "int32" }
    })
}
