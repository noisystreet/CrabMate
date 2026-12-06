//! Web 服务路由组装：根包合并域路由；受保护路由体积分层在 **`cm_web_host::serve`**。
//!
//! `serve` 永远纯 API，不托管 SPA/静态文件；UI 由 Client 仓自行托管。

use axum::Router;
use axum::middleware;
use axum::routing::get;

/// `web_api_bearer_layer_enabled`：启动时是否对受保护 API 挂 Web API 鉴权中间件。
/// `cors_allowed_origins`：非空时在最外层挂 CORS 白名单（启动时装配，热更不改层）。
pub(crate) fn build_app(
    state: std::sync::Arc<crate::AppState>,
    web_api_bearer_layer_enabled: bool,
    cors_allowed_origins: Vec<String>,
) -> Router {
    // `/chat` 与 `/chat/stream` 需要进程内限流：先给这两条路由挂中间件，再与其余受保护路由合并。
    let chat_rate_limited =
        super::routes::chat::rate_limited_router().route_layer(middleware::from_fn_with_state(
            state.clone(),
            super::chat_handlers::require_chat_rate_limit,
        ));
    let mut protected_api = Router::new()
        .merge(chat_rate_limited)
        .merge(super::routes::chat::router())
        .merge(super::routes::workspace::router())
        .merge(super::routes::skills::router())
        .merge(super::routes::github::router())
        .merge(super::routes::tasks::router())
        .merge(super::routes::tools::router())
        .merge(super::routes::config::router())
        .merge(super::routes::memory::router())
        .merge(super::routes::permission::router())
        .merge(super::routes::session_state::router())
        .merge(super::routes::user_data::router());
    if web_api_bearer_layer_enabled {
        protected_api = protected_api.route_layer(middleware::from_fn_with_state(
            state.clone(),
            super::chat_handlers::require_web_api_bearer_auth,
        ));
    }
    protected_api = crate::cm_web_host::serve::layer_protected_body_limit(protected_api);
    let mut app = Router::new()
        .merge(protected_api)
        .route("/openapi.json", get(super::openapi::openapi_json_handler))
        .merge(super::routes::system::router());
    if let Some(e2e) = super::routes::e2e_fixtures::router_from_env() {
        app = app.merge(e2e);
    }
    let cors_layer = crate::cm_web_host::try_cors_layer(&cors_allowed_origins);
    // 内层：请求作用域 GitHub token；再 `x-request-id`；最外 CORS（预检 OPTIONS）。
    app = app.layer(middleware::from_fn(
        super::github_token_request::attach_request_github_token,
    ));
    app = app.layer(middleware::from_fn(super::request_id::attach_request_id));
    if let Some(cors) = cors_layer {
        app = app.layer(cors);
    }
    app.with_state(state)
}
