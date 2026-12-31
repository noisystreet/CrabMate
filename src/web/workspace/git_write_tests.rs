//! `git_write` 的单测：pathspec 准入（纯函数）与 `git add` 的真仓库接线。
//!
//! 单独成文件是为了让 `git_write.rs` 留在 fn-nloc 门禁的文件行数上限内
//! （与 `git_projection_tests.rs` / `handlers_git_http_tests.rs` 同一口径）。

use std::path::Path;
use std::time::Duration;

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
