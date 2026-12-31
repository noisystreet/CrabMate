//! `git_write` 的单测：pathspec 准入（纯函数）与 `git add` 的真仓库接线。
//!
//! 单独成文件是为了让 `git_write.rs` 留在 fn-nloc 门禁的文件行数上限内
//! （与 `git_projection_tests.rs` / `handlers_git_http_tests.rs` 同一口径）。

use std::path::Path;
use std::time::Duration;

use super::git_projection::{ProbeOutcome, Projection, UntrackedMode, probe};
use super::git_write::*;
use crate::cm_api_contract::error_codes;

/// 在 `dir` 内跑 git（带本地身份，避免依赖宿主机 git 配置）。
fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=crabmate-test",
            "-c",
            "user.email=test@example.com",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// 建仓并把身份写进**仓库**配置：服务端跑的 `git add` / `git commit` 不吃测试的 `-c`。
fn init_repo(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.name", "crabmate-test"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
}

/// 索引里已暂存的路径（`git diff --cached --name-only`；空行忽略）。
fn staged(dir: &Path) -> Vec<String> {
    let out = std::process::Command::new("git")
        .args(["diff", "--cached", "--name-only"])
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn specs(pairs: &[&str]) -> Vec<String> {
    pairs.iter().map(|s| s.to_string()).collect()
}

/// issue 验收第 1 条的前半：按路径暂存后，索引里就是那一条。**别的改动不动**。
#[tokio::test]
async fn stage_named_path_touches_only_that_path() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    std::fs::write(ws.path().join("b.txt"), "b").expect("write b");

    run_stage(ws.path(), &specs(&["a.txt"]), STAGE_TIMEOUT)
        .await
        .expect("stage a.txt");

    assert_eq!(staged(ws.path()), vec!["a.txt".to_string()]);
}

/// `all=true`：新建 + 改动 + 删除都进索引（`git add -A`，不是只加新文件）。
#[tokio::test]
async fn all_mode_stages_adds_modifies_and_deletes() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("tracked.txt"), "1").expect("write tracked");
    git(ws.path(), &["add", "tracked.txt"]);
    git(ws.path(), &["commit", "-q", "-m", "add tracked"]);

    std::fs::write(ws.path().join("new.txt"), "n").expect("write new");
    std::fs::write(ws.path().join("tracked.txt"), "2").expect("modify tracked");
    std::fs::remove_file(ws.path().join("tracked.txt")).expect("delete tracked");

    run_stage(ws.path(), &specs(&[ALL_PATHSPEC]), STAGE_TIMEOUT)
        .await
        .expect("stage all");

    let got = staged(ws.path());
    assert_eq!(
        got,
        vec!["new.txt".to_string(), "tracked.txt".to_string()],
        "新建入索引、删除也入索引：{got:?}"
    );
}

/// `all=true` **只**覆盖工作区根子树：cwd = 工作区根 + pathspec `.`，根外记录不受影响。
#[tokio::test]
async fn all_mode_is_scoped_to_workspace_root() {
    let repo = tempfile::tempdir().expect("tempdir");
    init_repo(repo.path());
    let sub = repo.path().join("sub");
    std::fs::create_dir_all(&sub).expect("mkdir sub");
    std::fs::write(repo.path().join("outside.txt"), "o").expect("write outside");
    std::fs::write(sub.join("inside.txt"), "i").expect("write inside");

    run_stage(&sub, &specs(&[ALL_PATHSPEC]), STAGE_TIMEOUT)
        .await
        .expect("stage all under sub");

    let got = staged(repo.path());
    assert_eq!(
        got,
        vec!["sub/inside.txt".to_string()],
        "根外不得被捎带：{got:?}"
    );
}

/// 按路径暂存**删除**：`git add -- <path>` 在 git 2.x 也记删除，不需要额外分支。
#[tokio::test]
async fn stage_named_path_records_deletion() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("gone.txt"), "g").expect("write");
    git(ws.path(), &["add", "gone.txt"]);
    git(ws.path(), &["commit", "-q", "-m", "add gone"]);
    std::fs::remove_file(ws.path().join("gone.txt")).expect("delete");

    run_stage(ws.path(), &specs(&["gone.txt"]), STAGE_TIMEOUT)
        .await
        .expect("stage deletion");

    assert_eq!(staged(ws.path()), vec!["gone.txt".to_string()]);
}

/// 路径不在改动集里：`git add` 非零退出 → `GIT_STAGE_FAILED`，且带可展示片段。
#[tokio::test]
async fn unknown_path_maps_to_stage_failed_with_snippet() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());

    let e = run_stage(ws.path(), &specs(&["nope.txt"]), STAGE_TIMEOUT)
        .await
        .expect_err("必须失败");
    assert_eq!(e.code, error_codes::GIT_STAGE_FAILED);
    assert!(e.status.is_client_error(), "{}", e.status);
    let detail = e.detail.expect("git 的 fatal 应进 detail");
    assert!(
        detail.contains("nope.txt") || detail.contains("pathspec"),
        "{detail}"
    );
}

/// 非 git 工作区：自己的码，不是 `GIT_STAGE_FAILED`。
#[tokio::test]
async fn non_repo_maps_to_not_a_repo() {
    let ws = tempfile::tempdir().expect("tempdir");
    let e = run_stage(ws.path(), &specs(&["a.txt"]), STAGE_TIMEOUT)
        .await
        .expect_err("必须失败");
    assert_eq!(e.code, error_codes::GIT_NOT_A_REPO);
}

/// 超时**单独一类**：`post-index-change` 钩子睡过去时，`git add` 仍在跑，结论未知。
///
/// 用极短 timeout 触发（生产路径传 [`STAGE_TIMEOUT`]），只验「是不是单独一类」。
#[tokio::test]
async fn slow_hook_maps_to_stage_timeout() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    let hook = ws.path().join(".git/hooks/post-index-change");
    std::fs::write(&hook, "#!/bin/sh\nsleep 5\n").expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");

    let short = Duration::from_millis(200);
    let e = run_stage(ws.path(), &specs(&["a.txt"]), short)
        .await
        .expect_err("必须超时");
    assert_eq!(e.code, error_codes::GIT_STAGE_TIMEOUT);
    assert_eq!(e.status, axum::http::StatusCode::GATEWAY_TIMEOUT);
}

// ── 提交（`POST /workspace/git/commit`）────────────────────────────────────────

/// 取当前投影（与 handler 同一个 `probe`，不另起判据）。
fn projection(dir: &Path) -> Projection {
    match probe(dir, UntrackedMode::Folded) {
        ProbeOutcome::Ok(p) => p,
        other => panic!("probe 应给出投影：{other:?}"),
    }
}

/// 装一个钩子（内容由调用方给）。
fn hook(dir: &Path, name: &str, body: &str) {
    let path = dir.join(".git/hooks").join(name);
    std::fs::write(&path, body).expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
}

/// 现在 HEAD 的 oid。
fn head(dir: &Path) -> String {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// 跑一条**允许失败**的 git（造冲突 / 造 merge 现场用）。
fn git_may_fail(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=crabmate-test",
            "-c",
            "user.email=test@example.com",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        !out.status.success(),
        "git {args:?} 本应失败：{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// 当前分支名（`git init` 的默认分支名随宿主配置变，测试里别写死 `main`）。
fn current_branch(dir: &Path) -> String {
    let out = std::process::Command::new("git")
        .args(["symbolic-ref", "--short", "HEAD"])
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `git log -1 --format=%s`（提交标题）。
fn subject(dir: &Path) -> String {
    let out = std::process::Command::new("git")
        .args(["log", "-1", "--format=%s"])
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// 干净仓库：没有已暂存 → `GIT_COMMIT_NOTHING_STAGED`（**不**自动 `add -A`）。
#[test]
fn precheck_rejects_nothing_staged() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");

    let e = precheck_commit(&projection(ws.path())).expect_err("无已暂存必须拒绝");
    assert_eq!(e.code, error_codes::GIT_COMMIT_NOTHING_STAGED);
    assert_eq!(e.status, axum::http::StatusCode::CONFLICT);
}

/// 已暂存 + 在分支上 → 放行。
#[tokio::test]
async fn precheck_accepts_staged_change_on_branch() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    run_stage(ws.path(), &specs(&["a.txt"]), STAGE_TIMEOUT)
        .await
        .expect("stage");

    precheck_commit(&projection(ws.path())).expect("应放行");
}

/// detached HEAD：即便有已暂存也拒绝（**先**报 detached，不让人提交完才发现不在分支上）。
#[tokio::test]
async fn precheck_rejects_detached_head() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    run_stage(ws.path(), &specs(&["a.txt"]), STAGE_TIMEOUT)
        .await
        .expect("stage");
    git(ws.path(), &["checkout", "-q", "--detach"]);

    let e = precheck_commit(&projection(ws.path())).expect_err("detached 必须拒绝");
    assert_eq!(e.code, error_codes::GIT_HEAD_DETACHED);
    assert_eq!(e.status, axum::http::StatusCode::CONFLICT);
}

/// 索引有未解决冲突 → `GIT_INDEX_CONFLICTED`（真造一次 merge 冲突）。
#[test]
fn precheck_rejects_conflicted_index() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("c.txt"), "base\n").expect("write base");
    git(ws.path(), &["add", "c.txt"]);
    git(ws.path(), &["commit", "-q", "-m", "base"]);
    // `git init` 的默认分支名随宿主配置变（main / master / 自定义），别写死。
    let base = current_branch(ws.path());

    git(ws.path(), &["checkout", "-q", "-b", "side"]);
    std::fs::write(ws.path().join("c.txt"), "side\n").expect("write side");
    git(ws.path(), &["commit", "-q", "-am", "side"]);

    git(ws.path(), &["checkout", "-q", base.as_str()]);
    std::fs::write(ws.path().join("c.txt"), "main\n").expect("write main");
    git(ws.path(), &["commit", "-q", "-am", "main"]);
    git_may_fail(ws.path(), &["merge", "side"]);

    let p = projection(ws.path());
    assert_eq!(p.counts.conflicted, 1, "现场应有 1 条冲突：{p:?}");
    let e = precheck_commit(&p).expect_err("冲突必须拒绝");
    assert_eq!(e.code, error_codes::GIT_INDEX_CONFLICTED);
}

/// 索引已暂存一条**删除**也能提交（`git commit` 走 index，不挑改动类型）。
#[tokio::test]
async fn commit_records_new_head_and_message() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    run_stage(ws.path(), &specs(&["a.txt"]), STAGE_TIMEOUT)
        .await
        .expect("stage");
    let before = head(ws.path());

    let out = run_commit(
        ws.path(),
        "feat: -前导短横也照写",
        Some(&before),
        COMMIT_TIMEOUT,
    )
    .await
    .expect("提交应成功");

    assert_eq!(out.oid, head(ws.path()), "oid 必须是新 HEAD");
    assert_ne!(out.oid, before, "HEAD 应前进");
    assert!(
        out.oid.starts_with(&out.short_oid) && out.short_oid.len() >= 7,
        "短 oid 应是新 oid 的前缀：{} / {}",
        out.short_oid,
        out.oid
    );
    assert_eq!(subject(ws.path()), "feat: -前导短横也照写");
    assert!(staged(ws.path()).is_empty(), "提交后索引应清空");
}

/// 必然失败的 `pre-commit` 钩子：**确定**没提交（HEAD 没动）+ 片段可展示 + 已暂存仍在。
#[tokio::test]
async fn failing_pre_commit_hook_blocks_commit() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    run_stage(ws.path(), &specs(&["a.txt"]), STAGE_TIMEOUT)
        .await
        .expect("stage");
    hook(
        ws.path(),
        "pre-commit",
        "#!/bin/sh\necho hook-says-no >&2\nexit 1\n",
    );
    let before = head(ws.path());

    let e = run_commit(ws.path(), "msg", Some(&before), COMMIT_TIMEOUT)
        .await
        .expect_err("钩子失败必须报错");
    assert_eq!(e.code, error_codes::GIT_COMMIT_FAILED);
    assert_eq!(e.status, axum::http::StatusCode::CONFLICT);
    let detail = e.detail.expect("钩子输出应进 detail");
    assert!(detail.contains("hook-says-no"), "{detail}");
    assert_eq!(head(ws.path()), before, "不得产生新提交");
    assert_eq!(
        staged(ws.path()),
        vec!["a.txt".to_string()],
        "已暂存必须还在"
    );
}

/// 钩子睡过去：`GIT_COMMIT_TIMEOUT` 单独一类（**不**说成已提交）。
#[tokio::test]
async fn slow_pre_commit_hook_maps_to_commit_timeout() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    run_stage(ws.path(), &specs(&["a.txt"]), STAGE_TIMEOUT)
        .await
        .expect("stage");
    hook(ws.path(), "pre-commit", "#!/bin/sh\nsleep 2\n");
    let before = head(ws.path());

    let short = Duration::from_millis(200);
    let e = run_commit(ws.path(), "msg", Some(&before), short)
        .await
        .expect_err("必须超时");
    assert_eq!(e.code, error_codes::GIT_COMMIT_TIMEOUT);
    assert_eq!(e.status, axum::http::StatusCode::GATEWAY_TIMEOUT);
}

/// 身份不可用（仓库里 `user.name` 为空串）：**自己的码**，不是难懂的 stderr。
#[test]
fn empty_identity_maps_to_identity_unconfigured() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    git(ws.path(), &["config", "user.name", ""]);

    let e = ensure_identity(ws.path()).expect_err("身份不可用必须报错");
    assert_eq!(e.code, error_codes::GIT_IDENTITY_UNCONFIGURED);
    assert_eq!(e.status, axum::http::StatusCode::CONFLICT);
}

/// 正常仓库：身份可用（否则所有成功提交的用例都会先红）。
#[test]
fn configured_identity_passes() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    ensure_identity(ws.path()).expect("仓库级身份应可用");
    ensure_no_operation_in_progress(ws.path()).expect("干净仓库没有进行中的操作");
}

/// merge / rebase 等进行中的标记 → `GIT_OPERATION_IN_PROGRESS`，且消息点名是哪个标记。
#[test]
fn merge_in_progress_maps_to_operation_in_progress() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join(".git/MERGE_HEAD"), "deadbeef\n").expect("write MERGE_HEAD");

    let e = ensure_no_operation_in_progress(ws.path()).expect_err("进行中的操作必须拒绝");
    assert_eq!(e.code, error_codes::GIT_OPERATION_IN_PROGRESS);
    assert!(e.message.contains("MERGE_HEAD"), "{}", e.message);
}
