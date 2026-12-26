//! 可选 CORS：配置非空 Origin 白名单时挂载 `tower_http::cors::CorsLayer`。
//!
//! 官方壳默认 Origin 由 **`cm_config::resolve_web_cors_allowed_origins`** 注入
//!（`tauri://localhost` / `http://tauri.localhost`）；显式空列表可关闭。

use std::time::Duration;

use axum::http::{HeaderName, HeaderValue, Method, header};
use tower_http::cors::{AllowOrigin, CorsLayer};

/// 跨 Origin 时须暴露给 JS 的响应头（与前端 `chat_stream` / 排障契约对齐）。
///
/// 未列入 `Access-Control-Expose-Headers` 时，浏览器会隐藏这些头，导致会话绑定与断线重连失效。
pub const CORS_EXPOSE_RESPONSE_HEADERS: &[&str] = &[
    "x-conversation-id",
    "x-stream-job-id",
    "x-request-id",
    "retry-after",
    // 用户数据的乐观锁（`#1621`）：不暴露 `etag` 的话浏览器读不到版本，`If-Match` 无从填。
    "etag",
];

/// 将配置中的 Origin 字符串解析为合法 `HeaderValue`（trim；非法/空跳过）。
pub fn parse_cors_origin_header_values(allowed_origins: &[String]) -> Vec<HeaderValue> {
    allowed_origins
        .iter()
        .map(|o| o.trim())
        .filter(|o| !o.is_empty())
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect()
}

/// 空白名单 → `None`（不挂 CORS，默认同源）；非空 → 精确 Origin 列表（无 `*`）。
///
/// - Methods: GET / POST / PUT / DELETE / OPTIONS
/// - Allow headers: Authorization、Content-Type、Accept、`x-api-key`、`last-event-id`、
///   `x-crabmate-github-token`、`x-crabmate-github-token-delivery`
/// - Expose headers: [`CORS_EXPOSE_RESPONSE_HEADERS`]
/// - `allow_credentials(true)`：浏览器 GitHub token 走 HttpOnly Cookie（须精确 Origin，禁止 `*`）
pub fn try_cors_layer(allowed_origins: &[String]) -> Option<CorsLayer> {
    let origins = parse_cors_origin_header_values(allowed_origins);
    if origins.is_empty() {
        return None;
    }
    let expose: Vec<HeaderName> = CORS_EXPOSE_RESPONSE_HEADERS
        .iter()
        .map(|n| HeaderName::from_static(n))
        .collect();
    Some(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
            ])
            .allow_headers([
                header::AUTHORIZATION,
                header::CONTENT_TYPE,
                header::ACCEPT,
                // 用户数据的条件写（`#1621`）：预检不放行就会在浏览器里被 CORS 拦掉。
                header::IF_MATCH,
                HeaderName::from_static("x-api-key"),
                HeaderName::from_static("last-event-id"),
                HeaderName::from_static("x-crabmate-github-token"),
                HeaderName::from_static("x-crabmate-github-token-delivery"),
            ])
            .expose_headers(expose)
            .max_age(Duration::from_secs(600))
            .allow_credentials(true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_allowlist_yields_no_layer() {
        assert!(try_cors_layer(&[]).is_none());
        assert!(try_cors_layer(&[String::new(), "  ".into()]).is_none());
    }

    #[test]
    fn parses_and_trims_origins() {
        let vals = parse_cors_origin_header_values(&[
            " http://127.0.0.1:8081 ".into(),
            "".into(),
            "https://ui.example.com".into(),
            "   ".into(),
        ]);
        assert_eq!(vals.len(), 2);
        assert_eq!(vals[0].to_str().unwrap(), "http://127.0.0.1:8081");
        assert_eq!(vals[1].to_str().unwrap(), "https://ui.example.com");
        assert!(try_cors_layer(&["http://127.0.0.1:8081".into()]).is_some());
    }

    #[test]
    fn expose_list_covers_stream_session_headers() {
        assert!(CORS_EXPOSE_RESPONSE_HEADERS.contains(&"x-conversation-id"));
        assert!(CORS_EXPOSE_RESPONSE_HEADERS.contains(&"x-stream-job-id"));
        assert!(CORS_EXPOSE_RESPONSE_HEADERS.contains(&"x-request-id"));
        assert!(CORS_EXPOSE_RESPONSE_HEADERS.contains(&"retry-after"));
        for name in CORS_EXPOSE_RESPONSE_HEADERS {
            assert!(
                HeaderName::from_static(name).as_str() == *name,
                "invalid expose header name: {name}"
            );
        }
    }
}
