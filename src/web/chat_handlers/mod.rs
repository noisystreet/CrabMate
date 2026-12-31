//! `/chat`、`/upload`、`/health`、`/status` 等 Axum handler（自 `lib.rs` 下沉）。
//!
//! 本模块为 `web` 私有子模块；路由表在 [`crate::web::routes`] 中 `merge` 各域 `router()`，handler 由此再导出。
//!
//! | 子模块 | 职责 |
//! |--------|------|
//! | JSON 体 | [`crate::web::http_types::chat`] 与 [`crate::cm_api_contract::workspace`]（changelog） |
//! | [`parse`] | conversation_id、client_llm、seed、temperature 等校验 |
//! | [`conflict`] | 会话 revision 冲突的 HTTP/SSE 载荷 |
//! | [`upload`] | 上传与 uploads 目录清理 |
//! | [`auth`] | Web API Bearer 中间件 |
//! | [`chat`] | `/chat*` 与队列入队 |
//! | [`workspace_changelog`] | `GET /workspace/changelog` |
//! | [`health_status`] | `GET /health`、`GET /status` |
//! | [`tiktoken_baseline`] | 新会话 Token 基线（按角色并行计算） |
//! | [`config_reload`] | `POST /config/reload` |
//! | [`session_conversation_store`] | `POST /config/session/conversation-store` |

mod auth;
mod chat;
mod config_reload;
mod conflict;
mod health_status;
mod parse;
mod rate_limit;
mod session_conversation_store;
mod tiktoken_baseline;
mod upload;
mod workspace_changelog;

pub(crate) use auth::{WEB_API_X_API_KEY_HEADER, require_web_api_bearer_auth};
pub(crate) use chat::{
    chat_approval_handler, chat_async_handler, chat_branch_handler, chat_handler,
    chat_job_status_handler, chat_stream_cancel_handler, chat_stream_handler,
    conversation_delete_handler, conversation_messages_handler, prepare_json_chat_enqueue,
};
pub(crate) use config_reload::config_reload_handler;
pub(crate) use conflict::conversation_conflict_sse_line;
pub(crate) use health_status::{health_handler, spawn_tiktoken_baseline_warmup, status_handler};
pub(crate) use parse::normalize_agent_role;
pub(crate) use parse::normalize_client_conversation_id;
pub(crate) use rate_limit::require_chat_rate_limit;
pub(crate) use session_conversation_store::session_conversation_store_handler;
pub(crate) use upload::{
    cleanup_uploads_dir, delete_uploads_handler, get_upload_file_handler, upload_handler,
};
pub(crate) use workspace_changelog::{state_to_contract, workspace_changelog_handler};

#[cfg(test)]
mod chat_rate_limit_http_tests;
#[cfg(test)]
mod conversation_delete_http_tests;
#[cfg(test)]
mod conversation_messages_http_tests;
#[cfg(test)]
mod upload_http_tests;
