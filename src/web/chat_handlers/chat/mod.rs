//! `POST /chat`、`/chat/stream`、`/chat/approval`、`/chat/branch`。

mod async_chat;
mod builtin_btw;
mod builtin_skills;
mod enqueue;
pub(super) mod stream;
mod stream_cancel;
mod turn_build;

#[cfg(test)]
mod http_sse_failure_path_golden;

pub(crate) use async_chat::{chat_async_handler, chat_job_status_handler};
pub(crate) use enqueue::prepare_json_chat_enqueue;
pub(crate) use stream::chat_stream_handler;
pub(crate) use stream_cancel::chat_stream_cancel_handler;

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use log::{debug, info};

use super::parse::{normalize_approval_session_id, normalize_client_conversation_id};
use crate::cm_api_contract::chat::ConversationLayoutMeta;
use crate::conversation_store::BranchTruncateOutcome;
use crate::types::{CommandApprovalDecision, Message, filter_messages_for_web_client_snapshot};
use crate::web::app_state_facets::{WebChatAppFacet, WebChatTurnAppFacet};
use crate::web::http_types::chat::{
    ApiError, ChatApprovalRequestBody, ChatApprovalResponseBody, ChatBranchRequestBody,
    ChatBranchResponseBody, ChatRequestBody, ChatResponseBody, ConversationMessagesHttpResponse,
    ConversationMessagesQuery,
};

use builtin_btw::run_btw_command;
use builtin_skills::run_web_builtin_command;
use enqueue::{enqueue_and_wait_json_chat, parse_chat_request_for_enqueue};

pub(crate) async fn chat_handler(
    State(state): State<WebChatTurnAppFacet>,
    headers: HeaderMap,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(body): Json<ChatRequestBody>,
) -> Result<Json<ChatResponseBody>, (StatusCode, Json<ApiError>)> {
    let parsed = parse_chat_request_for_enqueue(&state, &body).await?;
    if let Some(reply) = run_web_builtin_command(&state, parsed.user_trim.as_str()).await {
        return Ok(Json(ChatResponseBody {
            reply,
            conversation_id: parsed.conversation_id,
            conversation_revision: None,
        }));
    }
    match run_btw_command(
        &state,
        builtin_btw::BtwCommandRequest {
            conversation_id: parsed.conversation_id.as_str(),
            user_trim: parsed.user_trim.as_str(),
            image_urls: &parsed.image_urls,
            clarify: parsed.clarify.as_ref(),
            llm_override: parsed.llm_override.as_ref(),
            temperature_override: parsed.temperature_override,
            seed_override: parsed.seed_override,
        },
    )
    .await
    {
        Some(builtin_btw::BtwOutcome::Reply(reply)) => {
            return Ok(Json(ChatResponseBody {
                reply,
                conversation_id: parsed.conversation_id,
                conversation_revision: None,
            }));
        }
        Some(builtin_btw::BtwOutcome::QueueFull) => {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ApiError::new(
                    builtin_btw::BTW_QUEUE_FULL_CODE,
                    builtin_btw::BTW_QUEUE_FULL_MESSAGE,
                )),
            ));
        }
        None => {}
    }
    let cid = parsed.conversation_id.clone();
    let (messages, _) = enqueue_and_wait_json_chat(state.clone(), peer, &headers, parsed).await?;
    let reply = messages
        .last()
        .and_then(|m| crate::types::message_content_as_str(&m.content))
        .unwrap_or("")
        .to_string();
    let conversation_revision = state
        .load_conversation_seed(&cid)
        .await
        .and_then(|s| s.expected_revision);
    Ok(Json(ChatResponseBody {
        reply,
        conversation_id: cid,
        conversation_revision,
    }))
}

pub(crate) async fn chat_approval_handler(
    State(state): State<WebChatAppFacet>,
    Json(body): Json<ChatApprovalRequestBody>,
) -> Result<Json<ChatApprovalResponseBody>, (StatusCode, Json<ApiError>)> {
    let session_id = normalize_approval_session_id(&body.approval_session_id).ok_or((
        StatusCode::BAD_REQUEST,
        Json(ApiError::new(
            "INVALID_APPROVAL_SESSION_ID",
            "approval_session_id 非法或为空".to_string(),
        )),
    ))?;
    let decision = match body.decision.trim().to_ascii_lowercase().as_str() {
        "deny" => CommandApprovalDecision::Deny,
        "allow_once" => CommandApprovalDecision::AllowOnce,
        "allow_always" => CommandApprovalDecision::AllowAlways,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ApiError::new(
                    "INVALID_APPROVAL_DECISION",
                    "decision 仅支持 deny / allow_once / allow_always".to_string(),
                )),
            ));
        }
    };
    let tx = {
        let guard = state.approval_sessions.read().await;
        guard.get(&session_id).map(|s| s.tx.clone())
    }
    .ok_or((
        StatusCode::NOT_FOUND,
        Json(ApiError::new(
            "APPROVAL_SESSION_NOT_FOUND",
            "审批会话不存在或已结束".to_string(),
        )),
    ))?;
    if tx.send(decision).await.is_err() {
        debug!(
            target: "crabmate::sse_mpsc",
            "approval decision mpsc send failed: session_id={} receiver dropped",
            session_id
        );
        state.approval_sessions.write().await.remove(&session_id);
        return Err((
            StatusCode::GONE,
            Json(ApiError::new(
                "APPROVAL_SESSION_CLOSED",
                "审批会话已关闭".to_string(),
            )),
        ));
    }
    Ok(Json(ChatApprovalResponseBody { ok: true }))
}

/// 将会话历史截断到前 N 条消息（`keep_message_count`），**同一** `conversation_id` 下继续对话。
pub(crate) async fn chat_branch_handler(
    State(state): State<WebChatAppFacet>,
    Json(body): Json<ChatBranchRequestBody>,
) -> Result<Json<ChatBranchResponseBody>, (StatusCode, Json<ApiError>)> {
    let conversation_id =
        normalize_client_conversation_id(Some(&body.conversation_id)).map_err(|msg| {
            (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new("INVALID_CONVERSATION_ID", msg)),
            )
        })?;
    let Some(cid) = conversation_id else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "INVALID_CONVERSATION_ID",
                "conversation_id 不能为空".to_string(),
            )),
        ));
    };
    let ord = usize::try_from(body.before_user_ordinal).unwrap_or(usize::MAX);
    let seed = state.load_conversation_seed(&cid).await;
    let Some(seed) = seed else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "CONVERSATION_NOT_FOUND",
                "会话不存在或已过期".to_string(),
            )),
        ));
    };
    let Some(exp) = seed.expected_revision else {
        return Err((
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "CONVERSATION_REVISION_UNKNOWN",
                "无法分支：缺少 revision 信息".to_string(),
            )),
        ));
    };
    if exp != body.expected_revision {
        return Err((
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "CONVERSATION_CONFLICT",
                "revision 不匹配，请刷新后重试".to_string(),
            )),
        ));
    }
    match state
        .truncate_conversation_before_user_ordinal_if_revision(
            cid.clone(),
            ord,
            body.expected_revision,
        )
        .await
    {
        BranchTruncateOutcome::Saved => {}
        BranchTruncateOutcome::Conflict => {
            return Err((
                StatusCode::CONFLICT,
                Json(ApiError::new(
                    "CONVERSATION_CONFLICT",
                    "会话已被其他请求更新或 revision 不匹配".to_string(),
                )),
            ));
        }
        BranchTruncateOutcome::ArchiveIncomplete => {
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(ApiError::new(
                    "CONVERSATION_BRANCH_ARCHIVE_INCOMPLETE",
                    "分支点早于归档保留窗口，无法安全回放".to_string(),
                )),
            ));
        }
    }
    let new_rev = state
        .load_conversation_seed(&cid)
        .await
        .and_then(|s| s.expected_revision)
        .unwrap_or(body.expected_revision);
    Ok(Json(ChatBranchResponseBody {
        ok: true,
        revision: new_rev,
    }))
}

/// 删除服务端持久化会话（幂等：会话不存在或已过期同样 204）。
///
/// 仅删服务端记录；Client 侧栏索引由其自行维护（见 `docs/design/conversation_management_api.md`）。
pub(crate) async fn conversation_delete_handler(
    State(state): State<WebChatAppFacet>,
    Path(conversation_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let conversation_id =
        normalize_client_conversation_id(Some(&conversation_id)).map_err(|msg| {
            (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new("INVALID_CONVERSATION_ID", msg)),
            )
        })?;
    let Some(cid) = conversation_id else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "INVALID_CONVERSATION_ID",
                "conversation_id 不能为空".to_string(),
            )),
        ));
    };
    state.delete_conversation_record(&cid).await;
    Ok(StatusCode::NO_CONTENT)
}

/// 只读拉取服务端已持久化的会话消息与 revision（Web 刷新后与 `conversation_id` 对齐）。
pub(crate) async fn conversation_messages_handler(
    State(state): State<WebChatAppFacet>,
    Query(q): Query<ConversationMessagesQuery>,
) -> Result<Json<ConversationMessagesHttpResponse>, (StatusCode, Json<ApiError>)> {
    let conversation_id =
        normalize_client_conversation_id(Some(&q.conversation_id)).map_err(|msg| {
            (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new("INVALID_CONVERSATION_ID", msg)),
            )
        })?;
    let Some(cid) = conversation_id else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "INVALID_CONVERSATION_ID",
                "conversation_id 不能为空".to_string(),
            )),
        ));
    };
    let Some(seed) = state.load_conversation_seed(&cid).await else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "CONVERSATION_NOT_FOUND",
                "会话不存在或已过期".to_string(),
            )),
        ));
    };
    let Some(revision) = seed.expected_revision else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "CONVERSATION_NOT_FOUND",
                "会话不存在或已过期".to_string(),
            )),
        ));
    };
    let filtered = filter_messages_for_web_client_snapshot(&seed.messages);
    let window = crate::web::conversation_messages_window::slice_messages_for_client_window(
        &filtered,
        q.limit,
        q.before_index,
    );
    let messages =
        crate::runtime::message_snapshot_display::web_client_snapshot_messages(&window.messages);
    // E4/S3：`layout` 不再可空。缺失 / 坏 JSON / v1 都说明这一行没被回填，直接报错而不是回 `null`——
    // Client 的「无布局」兜底（S4 后已收窄）不该再被这条路径喂到，静默降级只会让「库内归零」重启不可判。
    let Some(layout) = seed.layout.clone() else {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiError::new(
                "CONVERSATION_LAYOUT_MISSING",
                "会话缺少可用的布局元数据（未回填 / JSON 损坏 / v1）；先跑 `crabmate backfill-layout`"
                    .to_string(),
            )),
        ));
    };
    log_hydration_layout_projection(&cid, revision, &layout, &seed.messages);
    let archive = if q.include_archive == Some(true) {
        let archived = state.load_conversation_archive_messages(&cid).await;
        crate::runtime::message_snapshot_display::web_client_snapshot_messages(&archived)
    } else {
        Vec::new()
    };
    let active_agent_role = seed
        .persisted_active_agent_role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let active_session_mode = seed
        .persisted_active_session_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cfg = state.cfg.read().await;
    let (active_permission_level, effective_permission_level) =
        crate::web::permission::permission_levels_for_snapshot(
            &cfg,
            active_agent_role.as_deref(),
            active_session_mode.as_deref(),
            seed.persisted_active_permission_level.as_deref(),
        );
    let tiktoken_prompt_tokens =
        crate::agent::tiktoken_prompt_tokens::prompt_token_count_vendor_shaped_for_session(
            &cfg,
            &seed.messages,
        );
    let context_artifacts =
        crate::agent::model_context_view::artifacts_from_messages(&seed.messages)
            .into_iter()
            .filter_map(|artifact| serde_json::to_value(artifact).ok())
            .collect();
    // 标题与 `PATCH /conversation/{id}` 同一口径（显式优先、否则派生首条真实用户消息）；
    // TUI / Web / Desktop 都从这条响应拿同一份字，不必各自再算一遍「首条用户消息」。
    let (title, title_source) =
        crate::cm_api_contract::conversation_title::resolve_conversation_title(
            seed.persisted_title.as_deref(),
            &seed.messages,
        );
    Ok(Json(ConversationMessagesHttpResponse {
        conversation_id: cid,
        revision,
        title,
        title_source,
        active_agent_role,
        active_session_mode,
        active_permission_level,
        effective_permission_level,
        tiktoken_prompt_tokens,
        layout,
        context_artifacts,
        archive,
        messages,
        total_count: window.meta.total_count,
        window_start_index: window.meta.window_start_index,
        has_older: window.meta.has_older,
    }))
}

/// hydration 布局观测（#1333 P1 / `docs/Turn布局设计.md` §16.6）。
///
/// E4/S3 起 `layout` 必填，所以只观测 `projection_hash_changed`：由 `messages` **重新派生**的投影
/// hash 与落盘 `projection_hash` 是否不一致。落盘缺 hash 时为 `None`（**无基线**，不是「差分稳定」）。
///
/// 「同 revision hash 抖动」要跨请求才看得出来：离线按 `(conversation_id, revision)` 分组，
/// 同一 revision 出现两个不同 hash 才算抖动；单次请求只能报「派生 ≠ 落盘」。
///
/// 日志仍输出 `source=layout_v2` 字面量：该字段已恒值，但保留它才能与历史日志一起聚合。
///
/// 脱敏：只记会话 id、revision 与 hash 前 12 字符，不含消息正文。
fn log_hydration_layout_projection(
    conversation_id: &str,
    revision: u64,
    layout: &ConversationLayoutMeta,
    messages: &[Message],
) {
    let (changed, hash_prefix) = hydration_projection_hash_diff(layout, messages);
    info!(
        target: "crabmate",
        "hydration_projection_source conversation_id={conversation_id} revision={revision} source=layout_v2 projection_hash_changed={changed:?} projection_hash_prefix={hash_prefix:?}"
    );
}

/// [`log_hydration_layout_projection`] 的纯逻辑部分（便于单测）。
fn hydration_projection_hash_diff(
    layout: &ConversationLayoutMeta,
    messages: &[Message],
) -> (Option<bool>, Option<String>) {
    // 落盘侧没有 hash（旧行 / 手工数据）⇒ **无基线**：报 `None` 而不是 `false`。
    // `false` 会被读成「差分稳定」，而实际是「没法比」——两者对 B4 的判断完全相反。
    // 顺带省掉一次全量重算。
    let Some(persisted) = layout.projection_hash.as_deref() else {
        return (None, None);
    };
    let derived = crate::cm_turn_layout::layout_meta_from_messages(messages);
    let changed = derived.projection_hash.as_deref() != Some(persisted);
    let hash_prefix = Some(persisted.chars().take(12).collect::<String>());
    (Some(changed), hash_prefix)
}

#[cfg(test)]
mod hydration_telemetry_tests {
    use super::hydration_projection_hash_diff;
    use crate::cm_api_contract::chat::ConversationLayoutMeta;
    use crate::types::Message;

    fn meta(hash: Option<&str>) -> ConversationLayoutMeta {
        ConversationLayoutMeta {
            layout_schema_version: 2,
            projection_hash: hash.map(str::to_string),
            segments: vec![],
        }
    }

    /// 落盘 hash 与重新派生不一致要能被记到（B4/E4 的关键证据）。
    #[test]
    fn layout_reports_derived_hash_mismatch() {
        let messages = vec![Message::user_only("hi")];
        let (changed, prefix) = hydration_projection_hash_diff(
            &meta(Some("hash-that-will-not-match-派生值")),
            &messages,
        );
        assert_eq!(changed, Some(true));
        assert_eq!(prefix.as_deref(), Some("hash-that-wi"));
    }

    /// 落盘缺 hash ⇒ `None`（无基线），**不能**报 `false`——那会被读成「差分稳定」。
    #[test]
    fn layout_without_persisted_hash_has_no_baseline() {
        let messages = vec![Message::user_only("hi")];
        let (changed, prefix) = hydration_projection_hash_diff(&meta(None), &messages);
        assert_eq!(changed, None, "无基线必须与「稳定」区分开");
        assert_eq!(prefix, None);
    }

    /// 落盘 hash 与派生一致 ⇒ `false`（真·稳定）。此前没有用例覆盖这一支。
    #[test]
    fn layout_with_matching_hash_is_stable() {
        let messages = vec![Message::user_only("hi")];
        let derived = crate::cm_turn_layout::layout_meta_from_messages(&messages);
        let persisted = derived.projection_hash.clone();
        let (changed, prefix) =
            hydration_projection_hash_diff(&meta(persisted.as_deref()), &messages);
        assert_eq!(changed, Some(false));
        assert!(prefix.is_some(), "一致时也要记 hash 前缀，便于对照");
    }
}
