//! `POST /workspace/git/stage` 与 `POST /workspace/git/commit`：受控写入口的 HTTP 薄壳。
//!
//! 判据（pathspec / message 准入、git 调用、错误归类）在 [`super::git_write`]；这里只做
//! 工作区根解析、调用与**写后重探**（把结果回写投影缓存，客户端紧接着的
//! `GET /workspace/git` 因此拿到写后的状态而不是 TTL 内的旧值）。
//!
//! **权限**与既有工作区写路由同档：受保护 API 的 Bearer + 路径沙箱，**不**看
//! `permission_level`（那是 agent 回合的工具面——`PUT /workspace/file/raw` 先例）。

use std::path::PathBuf;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use super::git_projection::{self, ProbeOutcome, Projection, UntrackedMode, response_from_outcome};
use super::git_write::{self, GitWriteError};
use super::handlers::effective_workspace_base_canonical;
use super::handlers_file_raw::{RawErr, raw_err};
use super::handlers_git::{
    attach_files, probe_with_timeout, workspace_root_failure_message, write_cache,
};
use crate::cm_api_contract::api::{ApiError, ApiErrorDetail};
use crate::cm_api_contract::error_codes;
use crate::cm_api_contract::workspace::{
    GIT_OUTPUT_DETAIL_CODE, WorkspaceGitCommitBody, WorkspaceGitCommitResponse, WorkspaceGitSource,
    WorkspaceGitStageBody, WorkspaceGitStageResponse, WorkspaceGitStatusResponse,
};
use crate::web::app_state::AppStateHttpCore;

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

/// 受控提交：message 准入 → 投影前置（detached / 冲突 / 无已暂存）→ 磁盘前置（身份 /
/// 进行中的操作）→ `git commit` → 写后重探。**每一步失败都是自己的错误码**（见
/// `cm_api_contract::error_codes` 的 `GIT_*`），客户端据此说清「为什么没提交成功」。
pub async fn workspace_git_commit_handler(
    State(http): State<AppStateHttpCore>,
    Json(body): Json<WorkspaceGitCommitBody>,
) -> Result<Json<WorkspaceGitCommitResponse>, RawErr> {
    let message = git_write::check_commit_message(&body.message)
        .map_err(to_raw_err)?
        .to_string();
    let root = workspace_root(&http).await?;
    // 前置判据看**当前**状态：新鲜探测一次，不读 TTL 内的缓存。
    let projection = fresh_projection(root.clone()).await.map_err(to_raw_err)?;
    git_write::precheck_commit(&projection).map_err(to_raw_err)?;
    let head_oid = git_write::head_oid_of(&projection);
    git_write::ensure_commit_surface(&root)
        .await
        .map_err(to_raw_err)?;
    let outcome = git_write::run_commit(
        &root,
        &message,
        head_oid.as_deref(),
        git_write::COMMIT_TIMEOUT,
    )
    .await
    .map_err(to_raw_err)?;
    let status = fresh_status_with_files(&http, root).await;
    Ok(Json(WorkspaceGitCommitResponse {
        oid: outcome.oid,
        short_oid: outcome.short_oid,
        status,
    }))
}

/// 新鲜探测一次并取出投影；不可用态各折成自己的错误码（**不**用 `GIT_COMMIT_FAILED` 混装）。
async fn fresh_projection(root: PathBuf) -> Result<Projection, GitWriteError> {
    match probe_with_timeout(root, UntrackedMode::Folded).await {
        ProbeOutcome::Ok(p) => Ok(p),
        ProbeOutcome::NotARepo => Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_NOT_A_REPO,
            "当前工作区不是 Git 仓库",
        )),
        ProbeOutcome::GitUnavailable => Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_UNAVAILABLE,
            "未找到可用的 git 可执行文件",
        )),
        ProbeOutcome::Failed {
            reason_code,
            message,
        } => Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            reason_code,
            message,
        )),
    }
}

/// 工作区根：未设置 / 越界 / 无法解析都折成 400。
///
/// **码与文案与 `GET /workspace/git` 同源**：越界用 [`workspace_root_failure_message`] 的固定
/// 文案（按 `kind()` 分类），**不**用 `user_message()` —— 后者的 `Display` 会把
/// `workspace_allowed_roots` 的**绝对路径**拼进去（`GET` 那条路由就是这么定的，写路径没理由更宽松）。
async fn workspace_root(http: &AppStateHttpCore) -> Result<PathBuf, RawErr> {
    if http.effective_workspace_path().await.trim().is_empty() {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            error_codes::WORKSPACE_NOT_SET,
            "尚未设置工作区",
        ));
    }
    effective_workspace_base_canonical(http).await.map_err(|e| {
        tracing::debug!(kind = e.kind(), "workspace git 写入口: 工作区根不可用");
        raw_err(
            StatusCode::BAD_REQUEST,
            error_codes::WORKSPACE_OUT_OF_ROOTS,
            workspace_root_failure_message(e.kind()),
        )
    })
}

/// 写后重探：与 `GET /workspace/git` 同口径，**恒带** `files`，并把结论回写缓存。
///
/// 瞬时失败（`ProbeOutcome::Failed`）**不**写缓存——与 `GET` 同一取舍，别把它固化一整个 TTL。
///
/// 探测与写缓存都在 `probe_lock` 里：否则与并发的 `GET` 交错时，对方那次「写前快照」的
/// 缓存写入可能落在我们的「写后快照」后面，把刚刷新的值盖回旧值（窗口 = TTL 2 秒，
/// 会自愈，但没理由留着）。
async fn fresh_status_with_files(
    http: &AppStateHttpCore,
    root: PathBuf,
) -> WorkspaceGitStatusResponse {
    let mode = UntrackedMode::Folded;
    let root_key = root.to_string_lossy().to_string();
    let cache = http.workspace_git_cache.clone();
    let _guard = cache.probe_lock.lock().await;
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
