//! 工作区浏览、文件读写、搜索、画像等 HTTP handler；JSON 形状见 [`crate::cm_api_contract::workspace`]（路由表见 [`crate::web::routes::workspace::router`]）。

mod binding;
mod clone_stream;
mod clone_validate;
mod git_projection;
#[cfg(test)]
mod git_projection_tests;
mod git_write;
#[cfg(test)]
mod git_write_tests;
mod handlers;
mod handlers_changelist_diff;
#[cfg(test)]
mod handlers_changelist_diff_http_tests;
mod handlers_changelist_read;
#[cfg(test)]
mod handlers_changelist_read_http_tests;
mod handlers_changelist_restore;
#[cfg(test)]
mod handlers_changelist_restore_http_tests;
mod handlers_dir_archive;
mod handlers_dir_archive_zip;
mod handlers_dir_tests;
mod handlers_file_delete;
mod handlers_file_download;
mod handlers_file_move;
mod handlers_file_raw;
#[cfg(test)]
mod handlers_file_raw_http_tests;
mod handlers_file_raw_put;
#[cfg(test)]
mod handlers_fs_extra_http_tests;
mod handlers_git;
#[cfg(test)]
mod handlers_git_http_tests;
mod handlers_git_write;
#[cfg(test)]
mod handlers_git_write_http_tests;
#[cfg(test)]
mod handlers_profile_http_tests;
mod handlers_sync;
#[cfg(test)]
mod handlers_workspace_set_http_tests;
mod projects;

pub use clone_stream::workspace_clone_stream_handler;
pub use handlers::*;
pub use handlers_changelist_diff::workspace_changelog_diff_handler;
pub use handlers_changelist_read::workspace_changelog_handler;
pub use handlers_changelist_restore::workspace_changelist_restore_handler;
pub use handlers_dir_archive::workspace_dir_archive_handler;
pub use handlers_file_delete::workspace_file_delete_handler;
pub use handlers_file_download::workspace_file_download_handler;
pub use handlers_file_move::workspace_file_move_handler;
pub use handlers_file_raw::workspace_file_raw_handler;
pub use handlers_file_raw_put::workspace_file_raw_put_handler;
pub use handlers_git::workspace_git_handler;
pub use handlers_git_write::{workspace_git_commit_handler, workspace_git_stage_handler};
pub use projects::{workspace_projects_list_handler, workspace_projects_post_handler};
