//! 测试专用共享夹具（只在 `cargo test` 编译；需要 `web` feature）。
//!
//! 放进来的判据是「**逐字相同 + 是测试前提**」，不是「省几行」：收敛前
//! `loopback_http_client` 在 14 个 web 测试文件里各写一份（13 个独立测试文件 +
//! `chat/stream_cancel.rs` 的内嵌 `mod tests`），副本之间逐字相同。它的 `no_proxy()`
//! 属于**前提**的一部分——环境里有 `HTTP_PROXY` 时 reqwest 会把 `127.0.0.1` 的请求也
//! 交给代理，于是「本机已起测试服务」这条前提静默失效（表现为 502 或连接超时，而不是
//! 断言失败）。改一处漏其余的代价远高于集中维护，故统一到这里。

/// 直连 loopback 的 HTTP 客户端：**禁用代理**。
///
/// 测试服务只监听 `127.0.0.1`；任何从环境继承来的代理都会让请求离开本机。
pub fn loopback_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("reqwest client")
}
