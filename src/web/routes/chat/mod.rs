//! 对话、上传等与 `chat_handlers` 对应的路由表。
//!
//! JSON 形状见 [`crate::web::http_types::chat`]；实现见 [`crate::web::chat_handlers`]。

use std::sync::Arc;

use axum::{
    Router,
    routing::{delete, get, post},
};

use crate::AppState;
use crate::web::chat_handlers::{
    chat_approval_handler, chat_async_handler, chat_branch_handler, chat_handler,
    chat_job_status_handler, chat_stream_cancel_handler, chat_stream_handler,
    conversation_delete_handler, conversation_messages_handler, delete_uploads_handler,
    get_upload_file_handler, upload_handler,
};
use crate::web::conversation_title::conversation_title_handler;

/// 需要挂进程内限流层的两条回合入口（`/chat`、`/chat/stream`）。
///
/// 由 [`crate::web::server::build_app`] 单独 `route_layer` 限流中间件后再 merge；
/// 其余 chat 路由见 [`router`]。
pub(crate) fn rate_limited_router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/chat", post(chat_handler))
        .route("/chat/stream", post(chat_stream_handler))
}

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/chat/async", post(chat_async_handler))
        .route("/chat/jobs/{job_id}", get(chat_job_status_handler))
        .route(
            "/chat/stream/{job_id}/cancel",
            post(chat_stream_cancel_handler),
        )
        .route("/chat/approval", post(chat_approval_handler))
        .route("/chat/branch", post(chat_branch_handler))
        .route("/conversation/messages", get(conversation_messages_handler))
        .route(
            "/conversation/{conversation_id}",
            delete(conversation_delete_handler).patch(conversation_title_handler),
        )
        .route("/upload", post(upload_handler))
        .route("/uploads/{filename}", get(get_upload_file_handler))
        .route("/uploads/delete", post(delete_uploads_handler))
}
