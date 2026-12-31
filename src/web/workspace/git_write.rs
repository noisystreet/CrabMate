//! `POST /workspace/git/stage` 的纯逻辑：pathspec 准入、`git add` 调用与错误归类。
//!
//! 与 [`super::git_projection`] 的分工：那边是**只读**取证（`--porcelain=v2` 判据不动），
//! 这边是**写**。写路径的所有判据（能不能写、写什么、失败怎么归类）都在本模块，
//! HTTP 层只做工作区根解析与投影缓存读写（见 [`super::handlers_git_write`]）。
//!
//! **不猜**（issue #1658 的硬要求）：`paths` 与 `all` 二选一，都不给就报错，绝不
//! 「没说就是全部暂存」；含 U+FFFD 的路径（非 UTF-8 文件名的 lossy 结果）一律拒绝，
//! 宁可让用户去终端，也不回写到可能是**另一个**文件上去。

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use axum::http::StatusCode;

use super::handlers_file_raw::{RawErr, reject_unsafe_rel_path};
use crate::cm_api_contract::error_codes;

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
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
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

/// 单条 path 的准入：工作区既有规则（空 / 反斜杠 / `.` / `..`）→ 再拦 lossy 路径。
fn check_stage_path(raw: &str) -> Result<&str, GitWriteError> {
    reject_unsafe_rel_path(raw).map_err(from_raw_err)?;
    let path = raw.trim();
    if path.contains(LOSSY_MARKER) {
        return Err(GitWriteError::new(
            StatusCode::BAD_REQUEST,
            error_codes::GIT_PATH_UNSUPPORTED,
            "该路径含 U+FFFD：非 UTF-8 文件名服务端只做 lossy 解码，不做回写（请在终端暂存）",
        ));
    }
    Ok(path)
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
    Some(truncate_chars(&joined, OUTPUT_SNIPPET_MAX_CHARS))
}

/// 按**字符**截断（不按字节：切在 UTF-8 中间会得到乱码）。
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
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
    fn paths_are_trimmed_and_deduped_in_order() {
        let got = specs(&["b.txt", " a.txt ", "b.txt"], None).expect("paths 模式");
        assert_eq!(got, vec!["b.txt".to_string(), "a.txt".to_string()]);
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
}
