//! `PATCH /conversation/{conversation_id}`：会话**元数据**的空闲态写入口（当前只有 `title`）。
//!
//! 与 `POST /conversation/state`（运行态意图）分工：那边写的是会影响下一回合的
//! `agent_role` / `session_mode` / `permission_level`，这边写的是纯展示元数据 `title`。
//! 两者共用同一条**窄列写**通路（[`crate::conversation_store::set_title`] /
//! [`crate::conversation_store::set_active_state`]）：不碰 `messages_json`、不 bump `revision`，
//! 所以改标题不会把进行中回合的落盘判成 `CONVERSATION_CONFLICT`。
//!
//! 标题的**权威在服务端**（issue #1657，翻案记录见
//! `docs/design/conversation_management_api.md` §2）：写的是「显式标题」，读的是
//! 「显式优先、否则派生」，两者都由
//! [`crate::cm_api_contract::conversation_title`] 算——不在本模块里另写一份口径。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;

use crate::cm_api_contract::ApiError;
use crate::cm_api_contract::conversation_title::{
    ConversationTitlePatch, ConversationTitleView, normalize_explicit_conversation_title,
    resolve_conversation_title,
};
use crate::cm_api_contract::error_codes;
use crate::web::app_state_facets::WebChatAppFacet;

type ApiResult<T> = Result<T, (StatusCode, Json<ApiError>)>;

fn bad_request(code: &'static str, message: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    (StatusCode::BAD_REQUEST, Json(ApiError::new(code, message)))
}

fn not_found(code: &'static str, message: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    (StatusCode::NOT_FOUND, Json(ApiError::new(code, message)))
}

/// `PATCH /conversation/{conversation_id}`：写显式标题（`null` = 清除，回落派生）。
///
/// 响应回带**生效**标题与 `title_source`，Client 不必再打一次
/// `GET /conversation/messages` 才知道自己看到的是显式名还是派生名。
pub(crate) async fn conversation_title_handler(
    State(state): State<WebChatAppFacet>,
    Path(conversation_id): Path<String>,
    Json(body): Json<ConversationTitlePatch>,
) -> ApiResult<Json<ConversationTitleView>> {
    let conversation_id = crate::web::normalize_client_conversation_id(Some(&conversation_id))
        .map_err(|msg| bad_request(error_codes::INVALID_CONVERSATION_ID, msg))?;
    let Some(cid) = conversation_id else {
        return Err(bad_request(
            error_codes::INVALID_CONVERSATION_ID,
            "conversation_id 不能为空",
        ));
    };
    // 三态：缺字段 = 什么都没申请（400）；`null` = 清除显式标题；字符串 = 写入。
    let Some(title_op) = body.title else {
        return Err(bad_request(
            error_codes::EMPTY_CONVERSATION_TITLE_PATCH,
            "请求体缺 title 字段；清除显式标题请传 null",
        ));
    };
    let explicit = match title_op {
        Some(raw) => Some(
            normalize_explicit_conversation_title(&raw)
                .map_err(|msg| bad_request(error_codes::INVALID_CONVERSATION_TITLE, msg))?,
        ),
        None => None,
    };
    let written = state
        .set_conversation_title(cid.clone(), explicit.as_deref())
        .await
        // 存储层失败 → 500：不能回 404 伪装成「会话不存在」，否则磁盘满 / 库锁住
        // 会被当成客户端传错了 id（与 `POST /conversation/state` 同一取向）。
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError::new(
                    error_codes::CONVERSATION_STORE_ERROR,
                    "会话标题写入失败",
                )),
            )
        })?;
    if !written {
        return Err(not_found(
            error_codes::CONVERSATION_NOT_FOUND,
            "会话不存在或已过期",
        ));
    }
    // 回读一次再投影：响应必须与 `GET /conversation/messages` 用同一份派生口径，
    // 否则「PATCH 说标题是 A、刷新后变成 B」这种不一致就无从排查。
    let seed = state
        .load_conversation_seed(&cid)
        .await
        .ok_or_else(|| not_found(error_codes::CONVERSATION_NOT_FOUND, "会话不存在或已过期"))?;
    let (title, title_source) =
        resolve_conversation_title(seed.persisted_title.as_deref(), &seed.messages);
    Ok(Json(ConversationTitleView {
        conversation_id: cid,
        title,
        title_source,
    }))
}

#[cfg(all(test, feature = "web"))]
#[path = "http_tests.rs"]
mod http_tests;
