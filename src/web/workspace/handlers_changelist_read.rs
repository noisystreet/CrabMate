//! `GET /workspace/changelog`：本会话工作区变更集（只读）。
//!
//! 与 `handlers_changelist_diff.rs`（单路径 diff）、`handlers_changelist_restore.rs`（还原）
//! **同一族**，都在 `web/workspace/`：三者共用 `changelist_scope` / `ensure_changelist_enabled`
//! 与同一份状态映射（[`state_to_contract`]），口径只有一份。
//!
//! handler 原先寄居在 `web/chat_handlers/`（它随变更集注入一起长出来），但这份**结构化读**本来就是
//! 工作区域的东西（`docs/开发文档.md` 的 `web/` 段也是这么写的），故归位。

use axum::Json;
use axum::extract::{Query, State};

use crate::cm_api_contract::workspace::{
    CHANGELOG_FILES_LIMIT, WorkspaceChangelistFile, WorkspaceChangelistFileStatus,
    WorkspaceChangelogQuery, WorkspaceChangelogResponse,
};
use crate::web::app_state_facets::WebChangelogAppFacet;
use crate::web::normalize_client_conversation_id;

/// `GET /workspace/changelog`。
///
/// `files` 受 `CHANGELOG_FILES_LIMIT`（**条数**）约束、`markdown` 受
/// `session_workspace_changelist_max_chars`（字符）约束——两个预算是两件事，互不裁剪。
pub async fn workspace_changelog_handler(
    State(facet): State<WebChangelogAppFacet>,
    Query(q): Query<WorkspaceChangelogQuery>,
) -> Json<WorkspaceChangelogResponse> {
    let cid = match normalize_client_conversation_id(q.conversation_id.as_deref()) {
        Ok(o) => o,
        Err(msg) => return Json(empty_with_error(msg)),
    };
    let scope = cid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("__default__");
    let cfg = facet.http.cfg.read().await;
    if !cfg
        .session_workspace_changelist
        .session_workspace_changelist_enabled
    {
        return Json(empty_with_error(
            "会话工作区变更集已在配置中关闭（session_workspace_changelist_enabled）".to_string(),
        ));
    }
    let max_chars = cfg
        .session_workspace_changelist
        .session_workspace_changelist_max_chars;
    drop(cfg);
    let cl = facet
        .process_handles
        .workspace_changelist_registry
        .changelist_for_scope(scope);
    // 一次加锁读齐四件（`revision` / `markdown` / `files` / 全量条数）：分两次读会出现
    // 「revision 是旧的、files 是新的」，而 Client 拿这个 revision 去
    // `POST /workspace/changelog/restore` 会被判过期。
    // `files` 不受 `max_chars` 影响——那个预算只裁 Markdown 里的 diff 段落。
    let (rev, body, entries, total) =
        cl.snapshot_markdown_with_entries(max_chars, CHANGELOG_FILES_LIMIT as usize);
    let files: Vec<WorkspaceChangelistFile> = entries.into_iter().map(entry_to_contract).collect();
    Json(WorkspaceChangelogResponse {
        revision: rev,
        markdown: body.unwrap_or_default(),
        files_truncated: (files.len() as u32) < total,
        files_limit: CHANGELOG_FILES_LIMIT,
        files_total: total,
        files,
        error: None,
    })
}

/// 空响应骨架（参数非法 / 变更集关闭时用）：`files_limit` 仍回显，`total = 0`
/// ——免得 UI 在「空列表」上把「不知道」画成「没有」。
fn empty_with_error(error: String) -> WorkspaceChangelogResponse {
    WorkspaceChangelogResponse {
        revision: 0,
        markdown: String::new(),
        files: Vec::new(),
        files_total: 0,
        files_limit: CHANGELOG_FILES_LIMIT,
        files_truncated: false,
        error: Some(error),
    }
}

/// `ChangelistEntryState` → 契约 `WorkspaceChangelistFileStatus`（两边各 match 一遍会漂，
/// 所以只在这里换一次；取值一致性由 `entry_state_strings_match_contract` 的等价测试钉住）。
pub(crate) fn state_to_contract(
    state: crate::workspace::changelist::ChangelistEntryState,
) -> WorkspaceChangelistFileStatus {
    use crate::workspace::changelist::ChangelistEntryState as S;
    match state {
        S::Added => WorkspaceChangelistFileStatus::Added,
        S::Modified => WorkspaceChangelistFileStatus::Modified,
        S::Deleted => WorkspaceChangelistFileStatus::Deleted,
        S::Unchanged => WorkspaceChangelistFileStatus::Unchanged,
    }
}

/// 列表里的一条 = `state_to_contract` + 路径 + `hunk_count`。
pub(crate) fn entry_to_contract(
    e: crate::workspace::changelist::ChangelistEntry,
) -> WorkspaceChangelistFile {
    WorkspaceChangelistFile {
        path: e.path,
        status: state_to_contract(e.state),
        hunk_count: e.hunk_count,
    }
}

#[cfg(test)]
mod tests {
    use super::entry_to_contract;
    use crate::cm_api_contract::workspace::WorkspaceChangelistFileStatus as Contract;
    use crate::workspace::changelist::{ChangelistEntry, ChangelistEntryState as State};

    /// [`entry_to_contract`] 是手写 match、`ChangelistEntryState::as_str` 也是手写的字面量：
    /// 这两份与契约枚举的 serde 取值必须逐字一致，否则「文档/日志说 `added`、线上发 `Added`」。
    #[test]
    fn entry_state_strings_match_contract() {
        for (state, contract) in [
            (State::Added, Contract::Added),
            (State::Modified, Contract::Modified),
            (State::Deleted, Contract::Deleted),
            (State::Unchanged, Contract::Unchanged),
        ] {
            let wire = serde_json::to_value(contract).expect("serialize contract status");
            assert_eq!(
                state.as_str(),
                wire.as_str().expect("contract status 是字符串枚举"),
                "as_str 与契约 serde 字面量不一致"
            );
            let mapped = entry_to_contract(ChangelistEntry {
                path: "a.txt".to_string(),
                state,
                hunk_count: 0,
            });
            assert_eq!(
                serde_json::to_value(mapped.status).expect("serialize mapped"),
                wire
            );
        }
    }
}
