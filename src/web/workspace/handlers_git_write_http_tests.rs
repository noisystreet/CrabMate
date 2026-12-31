//! `POST /workspace/git/stage` 的 HTTP 冒烟（真实 axum 路由 + 真实仓库）。
//!
//! 骨架照 `handlers_git_http_tests.rs`：`start_test_serve` + 临时目录 + 真 `git`。
//! 判据细节（pathspec 准入、超时、`git add` 失败片段）由 `git_write_tests.rs` 覆盖，
//! 这里只验**接线**：状态码 / 错误码 / 响应形状，以及「写后投影与缓存」的联动。

use std::path::Path;

use crate::test_serve::start_test_serve;
use crate::test_support::loopback_http_client;

/// 在 `dir` 内跑 git（带本地身份）。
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

/// 建仓：身份写进**仓库**配置——服务端跑的 `git add` 不吃测试命令里的 `-c`。
fn init_repo(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.name", "crabmate-test"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
}

async fn set_workspace(client: &reqwest::Client, base: &str, path: &Path) {
    let resp = client
        .post(format!("{base}/workspace"))
        .json(&serde_json::json!({ "path": path }))
        .send()
        .await
        .expect("POST /workspace");
    assert!(resp.status().is_success(), "set workspace: {resp:?}");
}

async fn stage(
    client: &reqwest::Client,
    base: &str,
    body: serde_json::Value,
) -> (reqwest::StatusCode, serde_json::Value) {
    let resp = client
        .post(format!("{base}/workspace/git/stage"))
        .json(&body)
        .send()
        .await
        .expect("POST /workspace/git/stage");
    let status = resp.status();
    (status, resp.json().await.expect("stage body"))
}

/// 验收第 1 条前半：按路径暂存 → `GET /workspace/git` 的 `staged` 计数 +1，且新状态
/// **就在响应里**（`status.files` 也带出来了——客户端不必再发一次 GET）。
#[tokio::test]
async fn stage_by_path_updates_staged_count_and_files() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    std::fs::write(ws.path().join("b.txt"), "b").expect("write b");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "paths": ["a.txt"] }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["staged"], serde_json::json!(["a.txt"]), "{body}");
    assert_eq!(body["status"]["state"], "ok", "{body}");
    assert_eq!(body["status"]["counts"]["staged"], 1, "{body}");
    assert_eq!(
        body["status"]["counts"]["untracked"], 1,
        "b.txt 仍是未跟踪（按路径暂存不碰别的）：{body}"
    );

    // 响应里的 `status` 与再 GET 一次同口径（且**恒带** files）。
    let items = body["status"]["files"]["items"]
        .as_array()
        .expect("files.items");
    assert_eq!(items.len(), 2, "{body}");
    let a = items
        .iter()
        .find(|e| e["path"] == "a.txt")
        .expect("a.txt entry");
    assert_eq!(a["staged"], true, "{body}");

    let got: serde_json::Value = client
        .get(format!("{}/workspace/git?files=true", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/git")
        .json()
        .await
        .expect("git body");
    assert_eq!(got["counts"]["staged"], 1, "{got}");
}

/// 写后回写投影缓存：紧跟着的 `GET` 命中缓存但拿到的是**暂存后**的数字（不是 TTL 内旧值）。
#[tokio::test]
async fn stage_refreshes_projection_cache() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    // 先 GET 一次把「暂存前」写进缓存。
    let before: serde_json::Value = client
        .get(format!("{}/workspace/git", handle.base_url))
        .send()
        .await
        .expect("GET")
        .json()
        .await
        .expect("body");
    assert_eq!(before["counts"]["staged"], 0, "{before}");

    let (status, _) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "paths": ["a.txt"] }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);

    let after: serde_json::Value = client
        .get(format!("{}/workspace/git", handle.base_url))
        .send()
        .await
        .expect("GET")
        .json()
        .await
        .expect("body");
    assert_eq!(
        after["source"], "cache",
        "应命中写后重探写入的缓存：{after}"
    );
    assert_eq!(
        after["counts"]["staged"], 1,
        "缓存不得是暂存前的旧值：{after}"
    );
}

/// `all=true`：工作区根下全部（含未跟踪与删除）一次进索引；`staged` 回显 `.`。
#[tokio::test]
async fn stage_all_stages_everything_under_root() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    std::fs::create_dir_all(ws.path().join("d")).expect("mkdir d");
    std::fs::write(ws.path().join("d/b.txt"), "b").expect("write b");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "all": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["staged"], serde_json::json!(["."]), "{body}");
    assert_eq!(body["status"]["counts"]["staged"], 2, "{body}");
    assert_eq!(body["status"]["counts"]["untracked"], 0, "{body}");
}

/// `paths` 与 `all` 的**二选一**被破坏 → 400，且与「git 侧失败」是不同的码。
#[tokio::test]
async fn stage_mode_violations_are_400_request_invalid() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    for body in [
        serde_json::json!({}),
        serde_json::json!({ "all": false }),
        serde_json::json!({ "paths": [], "all": true }),
        serde_json::json!({ "paths": ["a.txt"], "all": true }),
    ] {
        let (status, got) = stage(&client, &handle.base_url, body.clone()).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body} → {got}");
        assert_eq!(got["code"], "GIT_STAGE_REQUEST_INVALID", "{body} → {got}");
    }

    // 都拒绝之后索引必须还是空的——一次都没 add 成功。
    let after: serde_json::Value = client
        .get(format!("{}/workspace/git", handle.base_url))
        .send()
        .await
        .expect("GET")
        .json()
        .await
        .expect("body");
    assert_eq!(after["counts"]["staged"], 0, "{after}");
}

/// 含 U+FFFD 的路径（非 UTF-8 文件名的 lossy 结果）→ 400 `GIT_PATH_UNSUPPORTED`，**不**落盘。
#[tokio::test]
async fn stage_rejects_lossy_path() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "paths": ["bad\u{FFFD}.txt"] }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "GIT_PATH_UNSUPPORTED", "{body}");
}

/// 非 git 工作区 → 400 `GIT_NOT_A_REPO`（不是 `GIT_STAGE_FAILED`）。
#[tokio::test]
async fn stage_in_non_repo_is_not_a_repo() {
    let ws = tempfile::tempdir().expect("tempdir");
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "all": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "GIT_NOT_A_REPO", "{body}");
}

/// 未设置工作区 → 400 `WORKSPACE_NOT_SET`（不是 `GIT_*`：还没到 git 那一步）。
#[tokio::test]
async fn stage_without_workspace_is_workspace_not_set() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();

    let (status, body) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "all": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "WORKSPACE_NOT_SET", "{body}");
}

/// 路径不在改动集里：`git add` 失败 → `GIT_STAGE_FAILED`，git 的 fatal 进 `details`。
#[tokio::test]
async fn stage_unknown_path_carries_git_output_detail() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "paths": ["nope.txt"] }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "GIT_STAGE_FAILED", "{body}");
    let details = body["details"].as_array().expect("details");
    assert_eq!(details.len(), 1, "{body}");
    assert_eq!(details[0]["code"], "GIT_OUTPUT", "{body}");
    let snippet = details[0]["message"].as_str().expect("snippet");
    assert!(
        snippet.contains("nope.txt") || snippet.contains("pathspec"),
        "片段应能说明是哪条路径：{snippet}"
    );
}
