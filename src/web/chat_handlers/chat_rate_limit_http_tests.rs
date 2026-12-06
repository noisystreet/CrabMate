//! `/chat`、`/chat/stream` 进程内限流的 HTTP 冒烟测试。

use crate::cm_config::ChatRateLimitKey;
use crate::test_serve::start_test_serve_with_config;

fn loopback_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("reqwest client")
}

fn rate_limited_config() -> crate::config::AgentConfig {
    let mut cfg = crate::config::load_config(None).expect("默认配置加载失败");
    cfg.web_api.web_chat_rate_limit_per_minute = 1;
    cfg.web_api.web_chat_rate_limit_burst = 1;
    cfg.web_api.web_chat_rate_limit_key = ChatRateLimitKey::Ip;
    cfg
}

#[tokio::test]
async fn chat_returns_429_after_burst() {
    let handle = start_test_serve_with_config(rate_limited_config(), None).await;
    let client = loopback_http_client();
    let url = format!("{}/chat", handle.base_url);
    let body = serde_json::json!({ "message": "" });

    let first = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .expect("first POST /chat");
    assert_ne!(
        first.status(),
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "第一次请求应进入 handler（业务校验失败也可以）"
    );

    let second = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .expect("second POST /chat");
    assert_eq!(second.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
    assert!(
        second.headers().get("retry-after").is_some(),
        "429 应带 Retry-After"
    );
    let err: serde_json::Value = second.json().await.expect("429 JSON body");
    assert_eq!(err["code"], "RATE_LIMITED");
}

#[tokio::test]
async fn chat_async_is_not_rate_limited_by_chat_layer() {
    let handle = start_test_serve_with_config(rate_limited_config(), None).await;
    let client = loopback_http_client();
    let body = serde_json::json!({ "message": "" });

    // 先打满 /chat 的桶。
    let _ = client
        .post(format!("{}/chat", handle.base_url))
        .json(&body)
        .send()
        .await
        .expect("POST /chat");
    let limited = client
        .post(format!("{}/chat", handle.base_url))
        .json(&body)
        .send()
        .await
        .expect("POST /chat again");
    assert_eq!(limited.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);

    let async_resp = client
        .post(format!("{}/chat/async", handle.base_url))
        .json(&body)
        .send()
        .await
        .expect("POST /chat/async");
    assert_ne!(
        async_resp.status(),
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "issue #1153 只覆盖 /chat 与 /chat/stream"
    );
}
