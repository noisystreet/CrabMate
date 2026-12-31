//! `/workspace*` 路由表；handler 在 [`crate::web::workspace`]，JSON 在 [`crate::cm_api_contract::workspace`]。

use std::sync::Arc;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};

use crate::AppState;
use crate::web::chat_handlers::workspace_changelog_handler;
use crate::web::workspace::{
    workspace_changelist_restore_handler, workspace_changelog_diff_handler,
    workspace_clone_stream_handler, workspace_dir_archive_handler, workspace_dir_create_handler,
    workspace_dir_delete_handler, workspace_file_delete_handler, workspace_file_download_handler,
    workspace_file_move_handler, workspace_file_raw_handler, workspace_file_raw_put_handler,
    workspace_file_read_handler, workspace_file_write_handler, workspace_git_commit_handler,
    workspace_git_handler, workspace_git_stage_handler, workspace_handler, workspace_pick_handler,
    workspace_profile_handler, workspace_projects_list_handler, workspace_projects_post_handler,
    workspace_search_handler, workspace_set_handler,
};

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/workspace",
            get(workspace_handler).post(workspace_set_handler),
        )
        .route("/workspace/pick", get(workspace_pick_handler))
        .route(
            "/workspace/projects",
            get(workspace_projects_list_handler).post(workspace_projects_post_handler),
        )
        .route(
            "/workspace/clone/stream",
            post(workspace_clone_stream_handler),
        )
        .route("/workspace/search", post(workspace_search_handler))
        .route("/workspace/dir/archive", get(workspace_dir_archive_handler))
        .route("/workspace/file/move", post(workspace_file_move_handler))
        .route(
            "/workspace/file/download",
            get(workspace_file_download_handler),
        )
        .route(
            "/workspace/file/raw",
            get(workspace_file_raw_handler)
                .put(workspace_file_raw_put_handler)
                .layer(DefaultBodyLimit::max(
                    crate::cm_web_host::http_types::limits::WORKSPACE_FILE_WRITE_MAX_BYTES,
                )),
        )
        .route(
            "/workspace/file",
            get(workspace_file_read_handler)
                .post(workspace_file_write_handler)
                .delete(workspace_file_delete_handler),
        )
        .route(
            "/workspace/dir",
            post(workspace_dir_create_handler).delete(workspace_dir_delete_handler),
        )
        .route("/workspace/git", get(workspace_git_handler))
        .route("/workspace/git/stage", post(workspace_git_stage_handler))
        .route("/workspace/git/commit", post(workspace_git_commit_handler))
        .route("/workspace/profile", get(workspace_profile_handler))
        .route("/workspace/changelog", get(workspace_changelog_handler))
        .route(
            "/workspace/changelog/diff",
            get(workspace_changelog_diff_handler),
        )
        .route(
            "/workspace/changelog/restore",
            post(workspace_changelist_restore_handler),
        )
}
