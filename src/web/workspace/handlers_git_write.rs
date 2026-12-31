//! `POST /workspace/git/stage`：受控暂存的 HTTP 薄壳。
//!
//! 判据（pathspec 准入、`git add`、错误归类）在 [`super::git_write`]；这里只做工作区根
//! 解析、调用与**写后重探**（把结果回写投影缓存，客户端紧接着的 `GET /workspace/git`
//! 因此拿到写后的状态而不是 TTL 内的旧值）。
//!
//! **权限**与既有工作区写路由同档：受保护 API 的 Bearer + 路径沙箱，**不**看
//! `permission_level`（那是 agent 回合的工具面——`PUT /workspace/file/raw` 先例）。

use std::path::PathBuf;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use super::git_projection::{self, ProbeOutcome, UntrackedMode, response_from_outcome};
use super::git_write::{self, GitWriteError};
use super::handlers::effective_workspace_base_canonical;
use super::handlers_file_raw::{RawErr, raw_err};
use super::handlers_git::{attach_files, probe_with_timeout, write_cache};
use crate::cm_api_contract::api::{ApiError, ApiErrorDetail};
use crate::cm_api_contract::error_codes;
use crate::cm_api_contract::workspace::{
    WorkspaceGitSource, WorkspaceGitStageBody, WorkspaceGitStageResponse,
    WorkspaceGitStatusResponse,
};
use crate::web::app_state::AppStateHttpCore;

/// `ApiError.details[].code`：git / 钩子输出的截断片段（`message` 是那一段正文）。
const GIT_OUTPUT_DETAIL_CODE: &str = "GIT_OUTPUT";

pub async fn workspace_git_stage_handler(
    State(http): State<AppStateHttpCore>,
    Json(body): Json<WorkspaceGitStageBody>,
) -> Result<Json<WorkspaceGitStageResponse>, RawErr> {
    let pathspecs =
        git_write::stage_pathspecs(body.paths.as_deref(), body.all).map_err(to_raw_err)?;
    let root = workspace_root(&http).await?;
    git_write::run_stage(&root, &pathspecs, git_write::STAGE_TIMEOUT)
        .await
        .map_err(to_raw_err)?;
    let status = fresh_status_with_files(&http, root).await;
    Ok(Json(WorkspaceGitStageResponse {
        staged: pathspecs,
        status,
    }))
}

/// 工作区根：未设置 / 越界 / 无法解析都折成 400（与 `POST /workspace/changelog/restore` 同口径）。
async fn workspace_root(http: &AppStateHttpCore) -> Result<PathBuf, RawErr> {
    if http.effective_workspace_path().await.trim().is_empty() {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            error_codes::WORKSPACE_NOT_SET,
            "尚未设置工作区",
        ));
    }
    effective_workspace_base_canonical(http).await.map_err(|e| {
        raw_err(
            StatusCode::BAD_REQUEST,
            "WORKSPACE_UNAVAILABLE",
            e.user_message(),
        )
    })
}

/// 写后重探：与 `GET /workspace/git` 同口径，**恒带** `files`，并把结论回写缓存。
///
/// 瞬时失败（`ProbeOutcome::Failed`）**不**写缓存——与 `GET` 同一取舍，别把它固化一整个 TTL。
async fn fresh_status_with_files(
    http: &AppStateHttpCore,
    root: PathBuf,
) -> WorkspaceGitStatusResponse {
    let mode = UntrackedMode::Folded;
    let root_key = root.to_string_lossy().to_string();
    let outcome = probe_with_timeout(root, mode).await;
    let cacheable = !matches!(outcome, ProbeOutcome::Failed { .. });
    let response = response_from_outcome(
        outcome,
        git_projection::now_unix(),
        WorkspaceGitSource::Probe,
        mode,
    );
    if !cacheable {
        return attach_files(response, None, true);
    }
    let cache = http.workspace_git_cache.clone();
    let (skeleton, files) = write_cache(&cache, &root_key, response);
    attach_files(skeleton, files.as_deref(), true)
}

/// 写路径错误 → `ApiError`；截断片段进 `details`（`message` 保持面向用户的笼统文案）。
fn to_raw_err(e: GitWriteError) -> RawErr {
    let mut api = ApiError::new(e.code, e.message);
    if let Some(detail) = e.detail {
        api.details = Some(vec![ApiErrorDetail {
            code: GIT_OUTPUT_DETAIL_CODE.to_string(),
            message: detail,
            field: None,
        }]);
    }
    (e.status, Json(api))
}
