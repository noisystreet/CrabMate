//! `GET /workspace/changelog`。

use axum::Json;
use axum::extract::{Query, State};

use super::parse::normalize_client_conversation_id;
use crate::cm_api_contract::workspace::{
    WorkspaceChangelistFile, WorkspaceChangelistFileStatus, WorkspaceChangelogQuery,
    WorkspaceChangelogResponse,
};
use crate::web::app_state_facets::WebChangelogAppFacet;
pub(crate) async fn workspace_changelog_handler(
    State(facet): State<WebChangelogAppFacet>,
    Query(q): Query<WorkspaceChangelogQuery>,
) -> Json<WorkspaceChangelogResponse> {
    let cid = match normalize_client_conversation_id(q.conversation_id.as_deref()) {
        Ok(o) => o,
        Err(msg) => {
            return Json(WorkspaceChangelogResponse {
                revision: 0,
                markdown: String::new(),
                files: Vec::new(),
                error: Some(msg),
            });
        }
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
        return Json(WorkspaceChangelogResponse {
            revision: 0,
            markdown: String::new(),
            files: Vec::new(),
            error: Some(
                "会话工作区变更集已在配置中关闭（session_workspace_changelist_enabled）"
                    .to_string(),
            ),
        });
    }
    let max_chars = cfg
        .session_workspace_changelist
        .session_workspace_changelist_max_chars;
    drop(cfg);
    let cl = facet
        .process_handles
        .workspace_changelist_registry
        .changelist_for_scope(scope);
    // 一次加锁读齐三件（`revision` / `markdown` / `files`）：分两次读会出现「revision 是旧的、
    // files 是新的」，而 Client 拿这个 revision 去 `POST /workspace/changelog/restore` 会被判过期。
    // `files` 不受 `max_chars` 影响——那个预算只裁 Markdown 里的 diff 段落。
    let (rev, body, entries) = cl.snapshot_markdown_with_entries(max_chars);
    Json(WorkspaceChangelogResponse {
        revision: rev,
        markdown: body.unwrap_or_default(),
        files: entries.into_iter().map(entry_to_contract).collect(),
        error: None,
    })
}

/// `ChangelistEntryState` → 契约 `WorkspaceChangelistFileStatus`（两边各 match 一遍会漂，
/// 所以只在这里换一次；取值一致性由 `entry_state_strings_match_contract` 的等价测试钉住）。
pub(crate) fn entry_to_contract(
    e: crate::workspace::changelist::ChangelistEntry,
) -> WorkspaceChangelistFile {
    use crate::workspace::changelist::ChangelistEntryState as S;
    let status = match e.state {
        S::Added => WorkspaceChangelistFileStatus::Added,
        S::Modified => WorkspaceChangelistFileStatus::Modified,
        S::Deleted => WorkspaceChangelistFileStatus::Deleted,
        S::Unchanged => WorkspaceChangelistFileStatus::Unchanged,
    };
    WorkspaceChangelistFile {
        path: e.path,
        status,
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
