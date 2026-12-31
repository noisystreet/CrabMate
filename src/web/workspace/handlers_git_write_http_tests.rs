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

/// 现在 HEAD 的 oid（验「被拒的请求有没有动 HEAD」）。
fn head(dir: &Path) -> String {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).trim().to_string()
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

// ── `POST /workspace/git/commit` ─────────────────────────────────────────────

async fn commit(
    client: &reqwest::Client,
    base: &str,
    body: serde_json::Value,
) -> (reqwest::StatusCode, serde_json::Value) {
    let resp = client
        .post(format!("{base}/workspace/git/commit"))
        .json(&body)
        .send()
        .await
        .expect("POST /workspace/git/commit");
    let status = resp.status();
    (status, resp.json().await.expect("commit body"))
}

/// `commit` 请求体**不接受**额外字段——尤其 `all` / `paths` 这类「替我暂存」的语义。
///
/// issue 的硬要求是「不要自动 `add -A` 后提交」；`deny_unknown_fields` 把这条钉在契约上：
/// 客户端若真传了 `all: true`，得到的是 4xx 而不是「顺手都提交了」。
#[tokio::test]
async fn commit_rejects_unknown_fields_and_commits_nothing() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;
    let before = head(ws.path());

    let resp = client
        .post(format!("{}/workspace/git/commit", handle.base_url))
        .json(&serde_json::json!({ "message": "feat: 顺手提交", "all": true }))
        .send()
        .await
        .expect("POST /workspace/git/commit");
    assert!(
        resp.status().is_client_error(),
        "带未知字段必须被拒：{:?}",
        resp.status()
    );

    assert_eq!(head(ws.path()), before, "被拒的请求不得动 HEAD");
    let after: serde_json::Value = client
        .get(format!("{}/workspace/git", handle.base_url))
        .send()
        .await
        .expect("GET")
        .json()
        .await
        .expect("body");
    assert_eq!(
        after["counts"]["total"], 1,
        "改动应原样留着、也没被顺手暂存：{after}"
    );
}

/// 路径带首尾空白 → 400 `GIT_PATH_UNSUPPORTED`（**不** trim 成另一个文件名）。
#[tokio::test]
async fn stage_rejects_whitespace_padded_path() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "paths": [" a.txt"] }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "GIT_PATH_UNSUPPORTED", "{body}");

    let after: serde_json::Value = client
        .get(format!("{}/workspace/git", handle.base_url))
        .send()
        .await
        .expect("GET")
        .json()
        .await
        .expect("body");
    assert_eq!(after["counts"]["staged"], 0, "不得有东西被暂存：{after}");
}

/// 装一个钩子。
fn hook(dir: &Path, name: &str, body: &str) {
    let path = dir.join(".git/hooks").join(name);
    std::fs::write(&path, body).expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
}

/// 验收第 1 条后半：暂存 → 提交 → `git log -1` 是新 commit、**工作区干净**，
/// 且响应里的 `status` 已经是提交后的投影。
#[tokio::test]
async fn commit_creates_new_commit_and_reports_oid() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, _) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "paths": ["a.txt"] }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);

    let (status, body) = commit(
        &client,
        &handle.base_url,
        serde_json::json!({ "message": "feat: 加 a.txt" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    let oid = body["oid"].as_str().expect("oid");
    let short = body["short_oid"].as_str().expect("short_oid");
    assert!(oid.starts_with(short), "{body}");
    assert_eq!(body["status"]["state"], "ok", "{body}");
    assert_eq!(body["status"]["dirty"], false, "提交后工作区应干净：{body}");
    assert_eq!(body["status"]["counts"]["total"], 0, "{body}");
    assert!(
        body["status"]["files"]["items"]
            .as_array()
            .expect("files.items")
            .is_empty(),
        "投影恒带 files：{body}"
    );

    // 真的是一条新提交，标题就是给的 message。
    let log = std::process::Command::new("git")
        .args(["log", "-1", "--format=%H%n%s"])
        .current_dir(ws.path())
        .output()
        .expect("spawn git");
    let text = String::from_utf8_lossy(&log.stdout);
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(oid), "HEAD 就是响应里的 oid：{text}");
    assert_eq!(lines.next(), Some("feat: 加 a.txt"), "{text}");
}

/// 验收第 2 条之一：message 空白 → 400 `GIT_COMMIT_MESSAGE_EMPTY`（**不**做空提交）。
#[tokio::test]
async fn commit_blank_message_is_400_message_empty() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;
    let (status, _) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "all": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);

    for blank in ["", "  \n\t "] {
        let (status, body) = commit(
            &client,
            &handle.base_url,
            serde_json::json!({ "message": blank }),
        )
        .await;
        assert_eq!(
            status,
            reqwest::StatusCode::BAD_REQUEST,
            "{blank:?} → {body}"
        );
        assert_eq!(body["code"], "GIT_COMMIT_MESSAGE_EMPTY", "{body}");
    }
}

/// 验收第 2 条之二：没有已暂存内容 → 409 `GIT_COMMIT_NOTHING_STAGED`（**不**自动 `add -A`）。
#[tokio::test]
async fn commit_nothing_staged_is_409() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = commit(
        &client,
        &handle.base_url,
        serde_json::json!({ "message": "feat: 不该提交成功" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "GIT_COMMIT_NOTHING_STAGED", "{body}");
}

/// 验收第 2 条之三：git 身份不可用 → 409 `GIT_IDENTITY_UNCONFIGURED`（**单独一类**）。
#[tokio::test]
async fn commit_missing_identity_is_409() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    git(ws.path(), &["config", "user.name", ""]);
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;
    let (status, _) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "all": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);

    let (status, body) = commit(
        &client,
        &handle.base_url,
        serde_json::json!({ "message": "feat: 身份缺失" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "GIT_IDENTITY_UNCONFIGURED", "{body}");
}

/// 验收第 2 条之四：detached HEAD → 409 `GIT_HEAD_DETACHED`（**单独一类**）。
#[tokio::test]
async fn commit_detached_head_is_409() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    git(ws.path(), &["checkout", "-q", "--detach"]);
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;
    let (status, _) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "all": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);

    let (status, body) = commit(
        &client,
        &handle.base_url,
        serde_json::json!({ "message": "feat: detached" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "GIT_HEAD_DETACHED", "{body}");
}

/// 验收第 3 条：必然失败的 `pre-commit` 钩子 → 409 且片段可展示；
/// **重读 status 能看到未提交仍在**。
#[tokio::test]
async fn commit_failing_hook_is_reported_and_changes_survive() {
    let ws = tempfile::tempdir().expect("tempdir");
    init_repo(ws.path());
    std::fs::write(ws.path().join("a.txt"), "a").expect("write a");
    hook(
        ws.path(),
        "pre-commit",
        "#!/bin/sh\necho 'pre-commit: 拒绝' >&2\nexit 1\n",
    );
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;
    let (status, _) = stage(
        &client,
        &handle.base_url,
        serde_json::json!({ "all": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);

    let (status, body) = commit(
        &client,
        &handle.base_url,
        serde_json::json!({ "message": "feat: 被钩子拦下" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "GIT_COMMIT_FAILED", "{body}");
    let details = body["details"].as_array().expect("details");
    let snippet = details[0]["message"].as_str().expect("snippet");
    assert!(
        snippet.contains("pre-commit"),
        "钩子输出应可展示：{snippet}"
    );

    // 重读 status：已暂存的改动仍在（没被「提交成功」吞掉）。
    let after: serde_json::Value = client
        .get(format!("{}/workspace/git", handle.base_url))
        .send()
        .await
        .expect("GET")
        .json()
        .await
        .expect("body");
    assert_eq!(after["counts"]["staged"], 1, "{after}");
    assert_eq!(after["dirty"], true, "{after}");
}

/// 非 git 工作区 → 400 `GIT_NOT_A_REPO`（不是 `GIT_COMMIT_FAILED`）。
#[tokio::test]
async fn commit_in_non_repo_is_not_a_repo() {
    let ws = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, ws.path()).await;

    let (status, body) = commit(
        &client,
        &handle.base_url,
        serde_json::json!({ "message": "feat: 非仓库" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "GIT_NOT_A_REPO", "{body}");
}

/// 未设置工作区 → 400 `WORKSPACE_NOT_SET`。
#[tokio::test]
async fn commit_without_workspace_is_workspace_not_set() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();

    let (status, body) = commit(
        &client,
        &handle.base_url,
        serde_json::json!({ "message": "feat: 没工作区" }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "WORKSPACE_NOT_SET", "{body}");
}
