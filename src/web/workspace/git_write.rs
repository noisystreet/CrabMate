//! `POST /workspace/git/stage` 与 `POST /workspace/git/commit` 的纯逻辑：
//! pathspec / message 准入、`git add` / `git commit` 调用、前置检查与错误归类。
//!
//! 与 [`super::git_projection`] 的分工：那边是**只读**取证（`--porcelain=v2` 判据不动），
//! 这边是**写**。写路径的所有判据（能不能写、写什么、失败怎么归类）都在本模块，
//! HTTP 层只做工作区根解析与投影缓存读写（见 [`super::handlers_git_write`]）。
//!
//! **不猜**（issue #1658 的硬要求）：`paths` 与 `all` 二选一，都不给就报错，绝不
//! 「没说就是全部暂存」；含 U+FFFD 的路径（非 UTF-8 文件名的 lossy 结果）一律拒绝，
//! 宁可让用户去终端，也不回写到可能是**另一个**文件上去。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use axum::http::StatusCode;

use super::git_projection::Projection;
use super::handlers_file_raw::{RawErr, reject_unsafe_rel_path};
use crate::cm_api_contract::error_codes;
use crate::cm_api_contract::workspace::WorkspaceGitHead;

/// `all` 模式送给 `git add` 的唯一 pathspec（配合 cwd = 工作区根，只覆盖根子树）。
pub(crate) const ALL_PATHSPEC: &str = ".";

/// `git add` 的墙钟上限：暂存是本地索引写，超时说明环境/钩子异常（如 `post-index-change`）。
pub(crate) const STAGE_TIMEOUT: Duration = Duration::from_secs(60);

/// 非 UTF-8 文件名的**lossy 结果**标记（`GET /workspace/git?files=true` 给的就是带它的路径）。
const LOSSY_MARKER: char = '\u{FFFD}';

/// 回给客户端的 git 输出片段上限（字符数）。钩子 / git 的 fatal 动辄几十行，全给没有意义。
pub(crate) const OUTPUT_SNIPPET_MAX_CHARS: usize = 800;

/// 写路径失败：状态码 + 错误码 + 用户文案（+ 可选的可展示片段）。
#[derive(Debug)]
pub(crate) struct GitWriteError {
    pub status: StatusCode,
    pub code: &'static str,
    /// **面向用户**的笼统文案（AGENTS §4.5）：不塞 argv、不塞 stderr 原文。
    pub message: String,
    /// 截断后的 git / 钩子输出；由 HTTP 层放进 `ApiError.details`，Client 自行决定展示与否。
    pub detail: Option<String>,
}

impl GitWriteError {
    pub(crate) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            detail: None,
        }
    }

    fn with_detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail;
        self
    }
}

/// `POST /workspace/git/stage` 的请求 → 要送进 `git add` 的 pathspec。
///
/// `paths` 与 `all` **显式二选一**：都给了 / 都没给 / `paths` 是空数组都 **400**
/// `GIT_STAGE_REQUEST_INVALID`。重复路径去重（否则响应里的 `staged` 会同一路径出现两次）。
pub(crate) fn stage_pathspecs(
    paths: Option<&[String]>,
    all: Option<bool>,
) -> Result<Vec<String>, GitWriteError> {
    match (paths, all.unwrap_or(false)) {
        (Some(_), true) => Err(invalid_stage(
            "paths 与 all 只能给一个（逐路径 / 全部暂存二选一）",
        )),
        (None, false) => Err(invalid_stage(
            "必须给 paths 或 all=true（服务端不替你决定暂存范围）",
        )),
        (None, true) => Ok(vec![ALL_PATHSPEC.to_string()]),
        (Some(list), false) => normalize_stage_paths(list),
    }
}

fn invalid_stage(message: &str) -> GitWriteError {
    GitWriteError::new(
        StatusCode::BAD_REQUEST,
        error_codes::GIT_STAGE_REQUEST_INVALID,
        message,
    )
}

/// 逐条准入并去重（保持请求里的顺序）。
fn normalize_stage_paths(list: &[String]) -> Result<Vec<String>, GitWriteError> {
    if list.is_empty() {
        return Err(invalid_stage("paths 不能是空数组（全部暂存请用 all=true）"));
    }
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for raw in list {
        let path = check_stage_path(raw)?;
        if !out.iter().any(|seen| seen == path) {
            out.push(path.to_string());
        }
    }
    Ok(out)
}

/// 单条 path 的准入：**首尾空白**先拦（不做 trim 回写）→ 工作区既有规则（空 / 反斜杠 / `.` / `..`）
/// → 再拦 lossy 路径。
///
/// 首尾空白必须**拒绝**而不是 trim：`" a.txt"` 与 `"a.txt"` 是两个不同的文件，trim 之后
/// 静默命中另一个 —— 与 U+FFFD 同一类「回写到别的路径上」的事故。
fn check_stage_path(raw: &str) -> Result<&str, GitWriteError> {
    // 空 / 纯空白留给工作区既有规则（`WORKSPACE_PATH_EMPTY`）：那是「没给路径」，
    // 不是「路径带空白」——两类要分开报。
    if !raw.trim().is_empty() && raw != raw.trim() {
        return Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_PATH_UNSUPPORTED,
            "该路径带首尾空白：服务端不做 trim 回写（会落到另一个文件上），请传精确路径",
        ));
    }
    reject_unsafe_rel_path(raw).map_err(from_raw_err)?;
    if raw.contains(LOSSY_MARKER) {
        return Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_PATH_UNSUPPORTED,
            "该路径含 U+FFFD：非 UTF-8 文件名服务端只做 lossy 解码，不做回写（请在终端暂存）",
        ));
    }
    Ok(raw)
}

/// 复用工作区既有路径规则的结论，转成写路径的错误形状（码与文案原样保留）。
fn from_raw_err(err: RawErr) -> GitWriteError {
    let (status, axum::Json(api)) = err;
    GitWriteError {
        status,
        code: api.code,
        message: api.message,
        detail: None,
    }
}

/// stdout + stderr 合并后的截断片段（**先 stderr**：钩子的输出与 git 的 fatal 都在那）。
///
/// 两者都空时返回 `None`（没有可展示的东西，别造一个空 detail 出来）。
pub(crate) fn output_snippet(stdout: &[u8], stderr: &[u8]) -> Option<String> {
    let err = String::from_utf8_lossy(stderr);
    let out = String::from_utf8_lossy(stdout);
    let joined = [err.trim(), out.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if joined.is_empty() {
        return None;
    }
    Some(crate::text_util::truncate_chars_with_ellipsis(
        &joined,
        OUTPUT_SNIPPET_MAX_CHARS,
    ))
}

/// 跑一条 git 写命令：`stdin_text` 有值时经 stdin 喂进去（`--file=-` 用）。
///
/// argv 逐项传（不经 shell），cwd 固定在**工作区根**——相对 pathspec 因此天然是
/// 工作区根相对，与 `GET /workspace/git` 的 `files[].path` 同口径。
pub(crate) fn run_git(
    root: &Path,
    args: &[&str],
    stdin_text: Option<&str>,
) -> Result<Output, GitWriteError> {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(root);
    cmd.stdin(if stdin_text.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| spawn_error(&e))?;
    if let Some(text) = stdin_text
        && let Some(mut pipe) = child.stdin.take()
    {
        // 写失败（EPIPE）忽略：git 可能已判完并退出，结论看退出码。
        let _ = pipe.write_all(text.as_bytes());
    }
    child.wait_with_output().map_err(|e| spawn_error(&e))
}

/// 子进程起不来：`NotFound` 归「git 不可用」，其余归服务端侧失败。
fn spawn_error(e: &std::io::Error) -> GitWriteError {
    if e.kind() == std::io::ErrorKind::NotFound {
        return GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_UNAVAILABLE,
            "未找到可用的 git 可执行文件",
        );
    }
    GitWriteError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        error_codes::GIT_WRITE_FAILED,
        format!("无法执行 git：{e}"),
    )
}

/// 工作区根是不是 git 工作树（与 `git_projection::probe` **同一条命令**，判据不另写）。
pub(crate) fn ensure_repo(root: &Path) -> Result<(), GitWriteError> {
    let out = run_git(root, &["rev-parse", "--is-inside-work-tree"], None)?;
    let inside = out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true";
    if inside {
        return Ok(());
    }
    Err(GitWriteError::new(
        StatusCode::BAD_REQUEST,
        error_codes::GIT_NOT_A_REPO,
        "当前工作区不是 Git 仓库",
    ))
}

/// 暂存：`git add`（`all` 模式的 pathspec 是 `.`，cwd = 工作区根，因此**只**暂存根子树）。
///
/// 带墙钟上限（`timeout` 由调用方给，生产路径传 [`STAGE_TIMEOUT`]）：超时**不**等于
/// 「没暂存」——已处理的部分路径可能已经进了索引，故单独一类 `GIT_STAGE_TIMEOUT`，
/// 由 Client 重读 `GET /workspace/git` 自证。
pub(crate) async fn run_stage(
    root: &Path,
    pathspecs: &[String],
    timeout: Duration,
) -> Result<(), GitWriteError> {
    let root = root.to_path_buf();
    let specs = pathspecs.to_vec();
    let handle = tokio::task::spawn_blocking(move || stage_blocking(&root, &specs));
    match tokio::time::timeout(timeout, handle).await {
        Ok(Ok(res)) => res,
        Ok(Err(join)) => Err(GitWriteError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            error_codes::GIT_WRITE_FAILED,
            format!("暂存任务失败：{join}"),
        )),
        Err(_) => Err(GitWriteError::new(
            StatusCode::GATEWAY_TIMEOUT,
            error_codes::GIT_STAGE_TIMEOUT,
            "暂存超时：结果未知，请重读 GET /workspace/git 确认",
        )),
    }
}

/// 阻塞体的 `git add`：`all` 模式加 `-A`（连删除一起暂存），其余按名暂存。
fn stage_blocking(root: &Path, pathspecs: &[String]) -> Result<(), GitWriteError> {
    ensure_repo(root)?;
    let mut args: Vec<&str> = vec!["add"];
    if pathspecs.iter().any(|p| p == ALL_PATHSPEC) {
        args.push("-A");
    }
    args.push("--");
    args.extend(pathspecs.iter().map(String::as_str));
    let out = run_git(root, &args, None)?;
    if out.status.success() {
        return Ok(());
    }
    Err(GitWriteError::new(
        StatusCode::BAD_REQUEST,
        error_codes::GIT_STAGE_FAILED,
        "git add 未成功（路径可能不在改动集里，或仓库状态不允许暂存）",
    )
    .with_detail(output_snippet(&out.stdout, &out.stderr)))
}

/// 提交的墙钟上限。
///
/// pre-commit 钩子可能跑 clippy / 全量测试，分钟级很常见；但一个挂死的钩子也不能永久
/// 占住 HTTP 请求。**超时 ≠ 已提交**：`git commit` 子进程仍在跑，结论未知 → 单独一类
/// 错误码，由 Client 重读 `GET /workspace/git` 自证（issue #1658 验收第 4 条）。
pub(crate) const COMMIT_TIMEOUT: Duration = Duration::from_secs(300);

/// commit message 的字符上限（超了直接 400：message 不是上传通道）。
pub(crate) const COMMIT_MESSAGE_MAX_CHARS: usize = 10_000;

/// 合并 / rebase / cherry-pick 等**进行中**的标记文件（相对 git dir）。
///
/// 有这些标记时 `git commit` 会产出 merge commit 或续上 rebase，与「提交我暂存的这些」
/// 的意图不符——拒绝并点名是哪一个，别让用户提交完才发现。
const IN_PROGRESS_MARKERS: &[&str] = &[
    "MERGE_HEAD",
    "REBASE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
    "rebase-merge",
    "rebase-apply",
];

/// 提交成功的结果。
#[derive(Clone, Debug)]
pub(crate) struct CommitOutcome {
    /// 完整 oid（`rev-parse HEAD`）。
    pub oid: String,
    /// 短 oid（`rev-parse --short HEAD`），给 UI 显示用。
    pub short_oid: String,
}

/// commit message 准入：空白 / 超长各自一类。返回 trim 后的正文。
pub(crate) fn check_commit_message(message: &str) -> Result<&str, GitWriteError> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_COMMIT_MESSAGE_EMPTY,
            "commit message 不能为空或纯空白（服务端不做空提交）",
        ));
    }
    if trimmed.chars().count() > COMMIT_MESSAGE_MAX_CHARS {
        return Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_COMMIT_MESSAGE_TOO_LONG,
            format!("commit message 超过 {COMMIT_MESSAGE_MAX_CHARS} 字符"),
        ));
    }
    Ok(trimmed)
}

/// 从**同一份投影**判能不能提交：detached / 索引有冲突 / 没有已暂存，三条各一个错误码。
///
/// 判据取自 `GET /workspace/git` 的那份投影，不另跑一套命令——否则会出现
/// 「UI 说 `staged=0`、`POST` 却提交成功」。顺序固定：先 detached、再冲突、最后「没暂存」。
pub(crate) fn precheck_commit(projection: &Projection) -> Result<(), GitWriteError> {
    if matches!(projection.head, WorkspaceGitHead::Detached { .. }) {
        return Err(GitWriteError::new(
            StatusCode::CONFLICT,
            error_codes::GIT_HEAD_DETACHED,
            "HEAD 处于 detached 状态：提交不会落到任何分支上，已拒绝；请先切回分支",
        ));
    }
    if projection.counts.conflicted > 0 {
        return Err(GitWriteError::new(
            StatusCode::CONFLICT,
            error_codes::GIT_INDEX_CONFLICTED,
            "索引里还有未解决的合并冲突：请先解决并暂存，再提交",
        ));
    }
    if projection.counts.staged == 0 {
        return Err(GitWriteError::new(
            StatusCode::CONFLICT,
            error_codes::GIT_COMMIT_NOTHING_STAGED,
            "没有任何已暂存的内容：请先暂存（服务端不会替你 add -A 后提交）",
        ));
    }
    Ok(())
}

/// 投影里的 HEAD oid：`git commit` 非零退出后靠它判断「到底有没有新提交」。
pub(crate) fn head_oid_of(projection: &Projection) -> Option<String> {
    match &projection.head {
        WorkspaceGitHead::Branch { oid, .. } | WorkspaceGitHead::Detached { oid } => oid.clone(),
    }
}

/// git 身份（`user.name` / `user.email`，含仓库 / 全局配置与环境变量）是否可用。
///
/// 用 `git var GIT_AUTHOR_IDENT` 而不是自己读 `git config`：它把 env 与各级配置一起算，
/// **正是** `git commit` 自己用的那条判据。未配置时 commit 会吐出那句
/// "unable to auto-detect email address" —— 这是本类错误最容易被吞成难懂 stderr 的地方。
pub(crate) fn ensure_identity(root: &Path) -> Result<(), GitWriteError> {
    let out = run_git(root, &["var", "GIT_AUTHOR_IDENT"], None)?;
    if out.status.success() {
        return Ok(());
    }
    Err(GitWriteError::new(
        StatusCode::CONFLICT,
        error_codes::GIT_IDENTITY_UNCONFIGURED,
        "git 身份不可用（user.name / user.email 未配置或为空）：请设置后再提交",
    ))
}

/// 有进行中的 git 操作时拒绝提交（消息里点名是哪个标记）。
pub(crate) fn ensure_no_operation_in_progress(root: &Path) -> Result<(), GitWriteError> {
    let out = run_git(root, &["rev-parse", "--absolute-git-dir"], None)?;
    if !out.status.success() {
        return Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_NOT_A_REPO,
            "无法定位 git 目录",
        ));
    }
    let git_dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let Some(marker) = IN_PROGRESS_MARKERS
        .iter()
        .find(|m| git_dir.join(m).exists())
    else {
        return Ok(());
    };
    Err(GitWriteError::new(
        StatusCode::CONFLICT,
        error_codes::GIT_OPERATION_IN_PROGRESS,
        format!("仓库正处于进行中的 git 操作（{marker}）：请先在终端完成或中止它，再提交"),
    ))
}

/// 与投影无关的两条磁盘前置（身份 / 进行中的操作）：一次 `spawn_blocking` 里做完。
pub(crate) async fn ensure_commit_surface(root: &Path) -> Result<(), GitWriteError> {
    let root = root.to_path_buf();
    let joined = tokio::task::spawn_blocking(move || {
        ensure_identity(&root)?;
        ensure_no_operation_in_progress(&root)
    })
    .await;
    match joined {
        Ok(res) => res,
        Err(join) => Err(GitWriteError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            error_codes::GIT_WRITE_FAILED,
            format!("提交前置检查失败：{join}"),
        )),
    }
}

/// 真跑 `git commit`：**唯一**会移动 HEAD 的地方。
///
/// - 消息经 **stdin**（`--file=-`）而不是 `-m`：message 以 `-` 开头时不会被当成选项，
///   也不受 argv 长度上限约束；`--cleanup=whitespace` 把「去尾空白」显式写出来，
///   不赌 git 版本对 `-m` / `-F` 的默认差异。
/// - **不传 `--no-verify`**：钩子必须跑（失败要能被看见，见 [`commit_blocking`]）。
/// - `head_oid` 是提交前的 HEAD：非零退出时用它区分「确定没提交」与「可能已提交」。
pub(crate) async fn run_commit(
    root: &Path,
    message: &str,
    head_oid: Option<&str>,
    timeout: Duration,
) -> Result<CommitOutcome, GitWriteError> {
    let root = root.to_path_buf();
    let message = message.to_string();
    let head_oid = head_oid.map(str::to_string);
    let handle =
        tokio::task::spawn_blocking(move || commit_blocking(&root, &message, head_oid.as_deref()));
    match tokio::time::timeout(timeout, handle).await {
        Ok(Ok(res)) => res,
        Ok(Err(join)) => Err(GitWriteError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            error_codes::GIT_WRITE_FAILED,
            format!("提交任务失败：{join}"),
        )),
        Err(_) => Err(GitWriteError::new(
            StatusCode::GATEWAY_TIMEOUT,
            error_codes::GIT_COMMIT_TIMEOUT,
            "提交超时：结果未知（钩子可能仍在运行），请重读 GET /workspace/git 确认是否产生了新提交",
        )),
    }
}

/// 阻塞体的 `git commit`：成功读 oid，失败按「HEAD 动没动」分成两类。
fn commit_blocking(
    root: &Path,
    message: &str,
    head_oid: Option<&str>,
) -> Result<CommitOutcome, GitWriteError> {
    let out = run_git(
        root,
        &["commit", "--file=-", "--cleanup=whitespace"],
        Some(message),
    )?;
    if out.status.success() {
        return head_outcome(root);
    }
    let detail = output_snippet(&out.stdout, &out.stderr);
    // 非零退出**不等于**没提交：HEAD 已前进时提交可能已落（如 post-commit 类钩子报错）。
    let after = head_oid_now(root);
    Err(classify_commit_failure(head_oid, after.as_deref(), detail))
}

/// 非零退出后的归类：HEAD 动没动决定「确定没提交」还是「可能已提交」。
///
/// 两者都带 git / 钩子输出片段，且**都不**说成「已提交」——「可能已提交」那一类必须
/// 让 Client 去重读 `GET /workspace/git` 自证（issue #1658 验收第 4 条）。
fn classify_commit_failure(
    head_before: Option<&str>,
    head_after: Option<&str>,
    detail: Option<String>,
) -> GitWriteError {
    if head_after != head_before {
        return GitWriteError::new(
            StatusCode::CONFLICT,
            error_codes::GIT_COMMIT_UNKNOWN,
            "git 退出非零但 HEAD 已前进：提交可能已产生，请重读 GET /workspace/git 确认",
        )
        .with_detail(detail);
    }
    GitWriteError::new(
        StatusCode::CONFLICT,
        error_codes::GIT_COMMIT_FAILED,
        "git 拒绝了本次提交（常见原因：pre-commit / commit-msg 钩子失败）：未产生新提交",
    )
    .with_detail(detail)
}

/// 现在 HEAD 的 oid（`rev-parse HEAD`）；读不到（尚无提交的仓库 / 命令失败）为 `None`。
fn head_oid_now(root: &Path) -> Option<String> {
    let out = run_git(root, &["rev-parse", "HEAD"], None).ok()?;
    if !out.status.success() {
        return None;
    }
    let oid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!oid.is_empty()).then_some(oid)
}

/// 成功提交后读 oid：完整 + 短（短 oid 读不到时退化成本地取前 7 位，不再 fork 一次）。
fn head_outcome(root: &Path) -> Result<CommitOutcome, GitWriteError> {
    let oid = head_oid_now(root).ok_or_else(|| {
        GitWriteError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            error_codes::GIT_WRITE_FAILED,
            // 措辞不能写成「提交失败」：commit 已经退出 0，只是我们读不到新 HEAD。
            "提交已执行，但读不到新的 HEAD：请重读 GET /workspace/git 确认",
        )
    })?;
    let short = run_git(root, &["rev-parse", "--short", "HEAD"], None)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| oid.chars().take(7).collect());
    Ok(CommitOutcome {
        oid,
        short_oid: short,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(paths: &[&str], all: Option<bool>) -> Result<Vec<String>, GitWriteError> {
        let owned: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        stage_pathspecs(Some(&owned), all)
    }

    /// `paths` 与 `all` 二选一：都给了 → 400，码固定。
    #[test]
    fn both_modes_rejected() {
        let e = stage_pathspecs(Some(&["a.txt".to_string()]), Some(true)).expect_err("必须拒绝");
        assert_eq!(e.code, error_codes::GIT_STAGE_REQUEST_INVALID);
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    /// 都没给：**不**猜「那就全部」。
    #[test]
    fn neither_mode_rejected() {
        let e = stage_pathspecs(None, None).expect_err("必须拒绝");
        assert_eq!(e.code, error_codes::GIT_STAGE_REQUEST_INVALID);
        let e = stage_pathspecs(None, Some(false)).expect_err("all=false 等于没给");
        assert_eq!(e.code, error_codes::GIT_STAGE_REQUEST_INVALID);
    }

    #[test]
    fn all_mode_yields_dot_pathspec() {
        let got = stage_pathspecs(None, Some(true)).expect("all 模式");
        assert_eq!(got, vec![ALL_PATHSPEC.to_string()]);
    }

    #[test]
    fn empty_paths_array_rejected() {
        let e = specs(&[], None).expect_err("空数组必须拒绝");
        assert_eq!(e.code, error_codes::GIT_STAGE_REQUEST_INVALID);
    }

    #[test]
    fn paths_are_deduped_in_order() {
        let got = specs(&["b.txt", "a.txt", "b.txt"], None).expect("paths 模式");
        assert_eq!(got, vec!["b.txt".to_string(), "a.txt".to_string()]);
    }

    /// 首尾空白**拒绝**而不是 trim：`" a.txt"` 与 `"a.txt"` 是两个文件，静默 trim 会暂存错的那个。
    #[test]
    fn paths_with_outer_whitespace_rejected() {
        for bad in [" a.txt", "a.txt ", "\ta.txt"] {
            let e = specs(&[bad], None).expect_err(bad);
            assert_eq!(e.code, error_codes::GIT_PATH_UNSUPPORTED, "{bad:?}");
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
        }
    }

    /// `..` / 绝对路径 / 反斜杠走工作区既有规则（码与其它写路由一致）。
    #[test]
    fn unsafe_paths_rejected_by_workspace_rules() {
        for bad in ["../x", "/etc/passwd", "a\\b", "a//b", "./a"] {
            let e = specs(&[bad], None).expect_err(bad);
            assert_eq!(e.code, "WORKSPACE_PATH_INVALID", "{bad} → {:?}", e.code);
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
        }
        let e = specs(&["   "], None).expect_err("空白");
        assert_eq!(e.code, "WORKSPACE_PATH_EMPTY");
    }

    /// lossy 路径（含 U+FFFD）一律不写：宁可让用户去终端，也不落错文件。
    #[test]
    fn lossy_path_rejected() {
        let e = specs(&["bad\u{FFFD}name.txt"], None).expect_err("lossy 路径必须拒绝");
        assert_eq!(e.code, error_codes::GIT_PATH_UNSUPPORTED);
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn snippet_prefers_stderr_and_truncates_by_chars() {
        assert_eq!(output_snippet(b"", b""), None);
        let both = output_snippet(b"out", b"err").expect("片段");
        assert_eq!(both, "err\nout", "stderr 在前");
        let long = "字".repeat(OUTPUT_SNIPPET_MAX_CHARS + 50);
        let cut = output_snippet(b"", long.as_bytes()).expect("片段");
        assert_eq!(
            cut.chars().count(),
            OUTPUT_SNIPPET_MAX_CHARS + 1,
            "截断后带省略号"
        );
        assert!(cut.ends_with('…'));
    }

    /// 提交消息：空白一类、超长一类（都不做「空提交」）。
    #[test]
    fn commit_message_blank_and_overlong_are_distinct_classes() {
        for blank in ["", "   ", "\n\t "] {
            let e = check_commit_message(blank).expect_err("空白必须拒绝");
            assert_eq!(e.code, error_codes::GIT_COMMIT_MESSAGE_EMPTY, "{blank:?}");
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
        }
        let long = "字".repeat(COMMIT_MESSAGE_MAX_CHARS + 1);
        let e = check_commit_message(&long).expect_err("超长必须拒绝");
        assert_eq!(e.code, error_codes::GIT_COMMIT_MESSAGE_TOO_LONG);
        assert_eq!(
            check_commit_message("  feat: -带前导短横  ").expect("合法消息"),
            "feat: -带前导短横",
            "只 trim 首尾空白"
        );
    }

    /// 非零退出的归类**取决于 HEAD 动没动**：动了是「可能已提交」，没动是「确定没提交」。
    #[test]
    fn commit_failure_classification_follows_head_movement() {
        let moved = classify_commit_failure(Some("aaa"), Some("bbb"), Some("boom".into()));
        assert_eq!(moved.code, error_codes::GIT_COMMIT_UNKNOWN);
        assert_eq!(moved.status, StatusCode::CONFLICT);
        assert_eq!(moved.detail.as_deref(), Some("boom"));

        let same = classify_commit_failure(Some("aaa"), Some("aaa"), Some("pre-commit".into()));
        assert_eq!(same.code, error_codes::GIT_COMMIT_FAILED);
        assert_eq!(same.detail.as_deref(), Some("pre-commit"));

        let unborn = classify_commit_failure(None, None, None);
        assert_eq!(
            unborn.code,
            error_codes::GIT_COMMIT_FAILED,
            "首提交仓库：HEAD 一直读不到 → 仍按「确定没提交」"
        );
    }
}
