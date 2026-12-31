//! `GET /workspace/changelog/diff`：单路径 unified diff（**只读**，按需取）。
//!
//! 为什么按需而不是塞进 `GET /workspace/changelog`：那会把「点开一个文件才需要」的 diff
//! 摊到每次列表请求上（默认 markdown 预算只有 12000 **字符**，全量带 diff 也塞不下几个文件）。
//!
//! 判据全部来自 [`crate::workspace::changelist`]：**同一个** `unified_diff_for`、**同一个**作用域口径、
//! **同一个**「变更集关掉了」判定。`diff` 的 `@@` 段数与列表里的 `hunk_count` **未截断时相等**
//! （截断时 `diff` 只到第 N 个字符，`@@` 可能**少于** `hunk_count`——后者按全文算）。
//! 与同族的 `POST /workspace/changelog/restore` 一样用 4XX（不是 `GET /workspace/changelog`
//! 那种 200 + `error` 的历史形状）。

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;

use super::handlers_changelist_read::state_to_contract;
use super::handlers_changelist_restore::{changelist_scope, ensure_changelist_enabled};
use super::handlers_file_raw::{RawErr, raw_err};
use crate::cm_api_contract::workspace::{
    WorkspaceChangelogDiffQuery, WorkspaceChangelogDiffResponse,
};
use crate::web::app_state_facets::WebChangelogAppFacet;
use crate::web::normalize_client_conversation_id;
use crate::workspace::changelist::unified_diff_for;

/// 单路径 unified diff。错误分档：400 参数 / 409 不适用 → 这里只有 400 与 404。
pub async fn workspace_changelog_diff_handler(
    State(facet): State<WebChangelogAppFacet>,
    Query(q): Query<WorkspaceChangelogDiffQuery>,
) -> Result<Json<WorkspaceChangelogDiffResponse>, RawErr> {
    let cid = normalize_client_conversation_id(q.conversation_id.as_deref())
        .map_err(|msg| raw_err(StatusCode::BAD_REQUEST, "INVALID_CONVERSATION_ID", msg))?;
    {
        let cfg = facet.http.cfg.read().await;
        ensure_changelist_enabled(
            cfg.session_workspace_changelist
                .session_workspace_changelist_enabled,
        )?;
    }
    // **不 trim、不 reject unsafe**：这个端点只做一次 map 查表（`path` 是变更集的 key，
    // 由写工具给的字符串生成），不做任何路径解析，因此没有越界面。空串仍是 400（「没给路径」）。
    let path = q.path.as_str();
    if path.is_empty() {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            "WORKSPACE_PATH_EMPTY",
            "path 不能为空（要哪个文件的 diff 请指名）",
        ));
    }
    let cl = facet
        .process_handles
        .workspace_changelist_registry
        .changelist_for_scope(changelist_scope(cid.as_deref()));
    let (revision, item) = cl.path_diff(path);
    let Some(item) = item else {
        return Err(raw_err(
            StatusCode::NOT_FOUND,
            "CHANGELOG_PATH_NOT_FOUND",
            "该路径不在本会话的变更集里（只有会话内写过的路径才有 diff）",
        ));
    };
    let (diff, diff_truncated) =
        unified_diff_for(path, item.baseline.as_deref(), item.current.as_deref());
    Ok(Json(WorkspaceChangelogDiffResponse {
        revision,
        path: path.to_string(),
        status: state_to_contract(item.state),
        hunk_count: item.hunk_count,
        diff,
        diff_truncated,
    }))
}
