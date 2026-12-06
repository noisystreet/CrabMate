//! `/chat`、`/chat/stream` 进程内限流中间件。
//!
//! 挂在鉴权之后、JSON 解析之前：超限请求不进入 handler，也不产生 LLM 计费。
//! 判定逻辑见 [`crate::web::chat_rate_limit`]；身份键由 `web_chat_rate_limit_key` 决定。

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::cm_config::{AgentConfig, ChatRateLimitKey};
use crate::web::app_state_facets::ChatRateLimitFacet;
use crate::web::chat_rate_limit::RateLimitDecision;
use crate::web::http_types::chat::ApiError;

/// 与 `docs/命令行契约.md` / `docs/SSE协议.md` 对齐的稳定错误码。
pub(crate) const RATE_LIMITED_CODE: &str = crate::cm_api_contract::error_codes::RATE_LIMITED;
/// 面向用户的限流说明（HTTP 429 JSON 体）。
pub(crate) const RATE_LIMITED_MESSAGE: &str = "请求过于频繁，请稍后重试";

pub(crate) async fn require_chat_rate_limit(
    State(limit): State<ChatRateLimitFacet>,
    req: Request,
    next: Next,
) -> Response {
    let (per_minute, burst, key_mode) = {
        let cfg = limit.cfg.read().await;
        (
            cfg.web_api.web_chat_rate_limit_per_minute,
            cfg.web_api.web_chat_rate_limit_burst,
            cfg.web_api.web_chat_rate_limit_key,
        )
    };
    if per_minute == 0 {
        return next.run(req).await;
    }
    let identity = {
        let cfg = limit.cfg.read().await;
        rate_limit_identity(&cfg, &req, key_mode)
    };
    match limit.limiter.check(&identity, per_minute, burst) {
        RateLimitDecision::Allow => next.run(req).await,
        RateLimitDecision::Reject { retry_after_secs } => {
            let request_id = req
                .extensions()
                .get::<crate::web::request_id::RequestId>()
                .map(|r| r.0.clone());
            let mut resp = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(
                    ApiError::new(RATE_LIMITED_CODE, RATE_LIMITED_MESSAGE)
                        .with_request_id_opt(request_id),
                ),
            )
                .into_response();
            if let Ok(v) = axum::http::HeaderValue::from_str(&retry_after_secs.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, v);
            }
            resp
        }
    }
}

/// 计数身份：默认客户端 IP；`bearer` 模式下优先用与配置密钥匹配的 Bearer / X-API-Key 指纹。
fn rate_limit_identity(cfg: &AgentConfig, req: &Request, key: ChatRateLimitKey) -> String {
    // 自建 service / 单元测试可能没有 ConnectInfo；用未指定地址兜底而不是 panic。
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0)
        .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0)));
    let ip_key = || format!("ip:{}", rate_limit_client_ip(cfg, req, peer));
    match key {
        ChatRateLimitKey::Ip => ip_key(),
        ChatRateLimitKey::Bearer => {
            crate::web::audit::web_request_audit_from_http(cfg, req.headers(), peer)
                .bearer_fp
                .map(|fp| format!("bearer:{fp}"))
                .unwrap_or_else(ip_key)
        }
    }
}

/// 限流专用的客户端 IP：未启用信任时用 peer；启用时取 `X-Forwarded-For` 的**最右跳**。
///
/// 与审计取首跳不同：首跳是客户端可控值，常见代理会用
/// `$proxy_add_x_forwarded_for` 把真实客户端 IP **追加**到末尾；取最右跳可避免
/// 客户端伪造左侧值绕过限流。多级代理需确保最右跳是真实客户端。
fn rate_limit_client_ip(cfg: &AgentConfig, req: &Request, peer: SocketAddr) -> String {
    if !cfg.web_api.web_audit_trust_x_forwarded_for {
        return peer.ip().to_string();
    }
    req.headers()
        .get("x-forwarded-for")
        .and_then(|h| h.to_str().ok())
        .and_then(last_forwarded_client_ip)
        .unwrap_or_else(|| peer.ip().to_string())
}

fn last_forwarded_client_ip(raw: &str) -> Option<String> {
    raw.split(',')
        .rev()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr as _;

    use axum::body::Body;
    use axum::http::{HeaderValue, header};
    use secrecy::SecretString;

    use super::*;

    fn test_cfg(secret: &str) -> AgentConfig {
        let mut cfg = crate::config::load_config(None).expect("embed default config");
        cfg.web_api.web_api_bearer_token = SecretString::new(secret.to_string().into());
        cfg.web_api.web_audit_trust_x_forwarded_for = false;
        cfg
    }

    fn request_with_peer(peer: &str) -> Request {
        let mut req = Request::builder()
            .uri("/chat")
            .body(Body::empty())
            .expect("request");
        req.extensions_mut().insert(ConnectInfo(
            SocketAddr::from_str(peer).expect("socket addr"),
        ));
        req
    }

    #[test]
    fn ip_mode_uses_client_ip() {
        let cfg = test_cfg("");
        let req = request_with_peer("198.51.100.7:1234");
        assert_eq!(
            rate_limit_identity(&cfg, &req, ChatRateLimitKey::Ip),
            "ip:198.51.100.7"
        );
    }

    #[test]
    fn ip_mode_ignores_x_forwarded_for_when_trust_disabled() {
        let cfg = test_cfg("");
        let mut req = request_with_peer("198.51.100.7:1234");
        req.headers_mut()
            .insert("x-forwarded-for", HeaderValue::from_static("203.0.113.99"));
        assert_eq!(
            rate_limit_identity(&cfg, &req, ChatRateLimitKey::Ip),
            "ip:198.51.100.7"
        );
    }

    #[test]
    fn ip_mode_uses_rightmost_forwarded_hop_when_trusted() {
        let mut cfg = test_cfg("");
        cfg.web_api.web_audit_trust_x_forwarded_for = true;
        let mut req = request_with_peer("198.51.100.7:1234");
        // 左侧是客户端可伪造值；最右跳才是可信代理追加的真实客户端 IP。
        req.headers_mut().insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.99, 192.0.2.44"),
        );
        assert_eq!(
            rate_limit_identity(&cfg, &req, ChatRateLimitKey::Ip),
            "ip:192.0.2.44"
        );
    }

    #[test]
    fn bearer_mode_uses_fingerprint_when_token_matches() {
        let cfg = test_cfg("rate-limit-secret");
        let fp = crate::request_audit::web_api_bearer_fingerprint(&cfg).expect("fingerprint");
        let mut req = request_with_peer("198.51.100.7:1234");
        req.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer rate-limit-secret"),
        );
        assert_eq!(
            rate_limit_identity(&cfg, &req, ChatRateLimitKey::Bearer),
            format!("bearer:{fp}")
        );
    }

    #[test]
    fn bearer_mode_falls_back_to_ip_without_token() {
        let cfg = test_cfg("rate-limit-secret");
        let req = request_with_peer("198.51.100.8:1");
        assert_eq!(
            rate_limit_identity(&cfg, &req, ChatRateLimitKey::Bearer),
            "ip:198.51.100.8"
        );
    }
}
