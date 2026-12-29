//! `POST /workspace/changelog/restore` 的轻量 HTTP 冒烟（真实 axum 路由 + 真实配置，不启 LLM）。
//!
//! 变更集是**内存**的（`ProcessHandles.workspace_changelist_registry`），所以这里不走工具，
//! 直接往 registry 的 `__default__` 作用域 `record_mutation` 造条目，再把磁盘摆成
//! 「工具写完之后的现场」——测的是**还原**本身的语义（校验、冲突、幂等、revision），
//! 而不是「写工具是否会记变更集」（那些由 `changelist` 单测与工具层测试覆盖）。

use crate::test_serve::start_test_serve;

fn loopback_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("reqwest client")
}

async fn set_workspace(client: &reqwest::Client, base: &str, path: &std::path::Path) {
    let set = client
        .post(format!("{base}/workspace"))
        .json(&serde_json::json!({ "path": path }))
        .send()
        .await
        .expect("POST /workspace");
    assert!(set.status().is_success(), "set workspace");
}

/// 造一条变更集记录（作用域 = 缺省 `__default__`，与不带 `conversation_id` 的请求对齐）。
fn seed(
    handle: &crate::test_serve::TestServeHandle,
    path: &str,
    before: Option<&str>,
    after: Option<&str>,
) {
    let cl = handle
        .state
        .aux
        .process_handles
        .workspace_changelist_registry
        .changelist_for_scope("__default__");
    cl.record_mutation(path, before.map(str::to_string), after.map(str::to_string));
}

async fn restore(
    client: &reqwest::Client,
    base: &str,
    body: serde_json::Value,
) -> reqwest::Response {
    client
        .post(format!("{base}/workspace/changelog/restore"))
        .json(&body)
        .send()
        .await
        .expect("POST /workspace/changelog/restore")
}

/// 整次还原：改过的写回基线、会话内删掉的写回、会话内新建的删掉；`revision` +1；
/// 再还原一次全部 `skipped`（幂等，`revision` 不再涨）。
#[tokio::test]
async fn changelist_restore_roundtrip_and_idempotency() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("mod.txt"), b"new").expect("write mod");
    std::fs::write(root.path().join("new.txt"), b"created").expect("write new");
    // del.txt：会话内被删，磁盘上本就不存在。

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    seed(&handle, "mod.txt", Some("old"), Some("new"));
    seed(&handle, "del.txt", Some("old-del"), None);
    seed(&handle, "new.txt", None, Some("created"));
    // 3 次 record_mutation → revision = 3。

    let resp = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 3 }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = resp.json().await.expect("restore json");
    assert_eq!(body["restored"], serde_json::json!(["mod.txt", "del.txt"]));
    assert_eq!(body["deleted"], serde_json::json!(["new.txt"]));
    assert_eq!(body["skipped"], serde_json::json!([]));
    assert_eq!(body["revision"], 4, "一次还原只 bump 一次");

    // 磁盘现场。
    assert_eq!(
        std::fs::read(root.path().join("mod.txt")).expect("read mod"),
        b"old"
    );
    assert_eq!(
        std::fs::read(root.path().join("del.txt")).expect("read del"),
        b"old-del"
    );
    assert!(
        !root.path().join("new.txt").exists(),
        "会话内新建的文件应被删除"
    );

    // 幂等：用新的 revision 再还原一次 → 全部 skipped，revision 不动。
    let again = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 4 }),
    )
    .await;
    assert_eq!(again.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = again.json().await.expect("restore json");
    assert_eq!(body["restored"], serde_json::json!([]));
    assert_eq!(body["deleted"], serde_json::json!([]));
    assert_eq!(
        body["skipped"],
        serde_json::json!(["mod.txt", "del.txt", "new.txt"])
    );
    assert_eq!(body["revision"], 4, "没有实际变化就不 bump");
}

/// 拿先前 GET 到的 `revision` 与请求不符 → 409 `CHANGELIST_REVISION_MISMATCH`，不动磁盘。
#[tokio::test]
async fn changelist_restore_rejects_stale_revision() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("a.txt"), b"new").expect("write a");

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    seed(&handle, "a.txt", Some("old"), Some("new"));

    let resp = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 0 }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT);
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "CHANGELIST_REVISION_MISMATCH");
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).expect("read a"),
        b"new",
        "409 不得改任何文件"
    );
}

/// 磁盘被外部改过 → 409 `RESTORE_CONFLICT`，**一个文件都不写**（整批拒绝）。
#[tokio::test]
async fn changelist_restore_conflict_writes_nothing() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("a.txt"), b"new").expect("write a");
    std::fs::write(root.path().join("b.txt"), b"user edited").expect("write b");

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    seed(&handle, "a.txt", Some("old"), Some("new"));
    seed(&handle, "b.txt", Some("old-b"), Some("session-b"));

    let resp = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 2 }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT);
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "RESTORE_CONFLICT");
    assert!(
        body["message"].as_str().unwrap_or("").contains("b.txt"),
        "冲突路径要在消息里点名：{body}"
    );
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).expect("read a"),
        b"new",
        "整批拒绝：a.txt 也不能被还原"
    );
}

/// `paths` 子集：只还原点名的那些；未知路径 → 400 `INVALID_RESTORE_PATHS`（整批拒绝）。
#[tokio::test]
async fn changelist_restore_paths_subset_and_unknown_path() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("a.txt"), b"new-a").expect("write a");
    std::fs::write(root.path().join("b.txt"), b"new-b").expect("write b");

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    seed(&handle, "a.txt", Some("old-a"), Some("new-a"));
    seed(&handle, "b.txt", Some("old-b"), Some("new-b"));

    let bad = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 2, "paths": ["a.txt", "no-such.txt"] }),
    )
    .await;
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = bad.json().await.expect("error json");
    assert_eq!(body["code"], "INVALID_RESTORE_PATHS");
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).expect("read a"),
        b"new-a",
        "未知路径整批拒绝：a.txt 也不动"
    );

    let ok = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 2, "paths": ["a.txt"] }),
    )
    .await;
    assert_eq!(ok.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = ok.json().await.expect("restore json");
    assert_eq!(body["restored"], serde_json::json!(["a.txt"]));
    assert_eq!(body["revision"], 3);
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).expect("read a"),
        b"old-a"
    );
    assert_eq!(
        std::fs::read(root.path().join("b.txt")).expect("read b"),
        b"new-b",
        "没点名的路径不还原"
    );

    // 重复写同一路径只算一条（响应里不出现两遍）。
    let dup = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 3, "paths": ["a.txt", "a.txt"] }),
    )
    .await;
    assert_eq!(dup.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = dup.json().await.expect("restore json");
    assert_eq!(
        body["skipped"],
        serde_json::json!(["a.txt"]),
        "去重：{body}"
    );
}

/// 会话里「新建后又删掉」的路径（`baseline` / `current` 都是 `None`）现在磁盘上又有内容 =
/// **别人**放的：409 冲突，**不**去删它（review 时修掉的一处越权删除）。
#[tokio::test]
async fn changelist_restore_never_deletes_a_file_it_never_wrote() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("ghost.txt"), b"someone else").expect("write ghost");

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    // 会话内新建又删掉：两次记录后 baseline/current 都是 None。
    seed(&handle, "ghost.txt", None, Some("session"));
    seed(&handle, "ghost.txt", None, None);

    let resp = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 2 }),
    )
    .await;
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::CONFLICT,
        "不得删别人放的文件"
    );
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "RESTORE_CONFLICT");
    assert_eq!(
        std::fs::read(root.path().join("ghost.txt")).expect("read ghost"),
        b"someone else"
    );
}

/// `GET /workspace/changelog` 的 `files` 是结构化投影（与 `markdown` 同一次读取）：
/// 状态与顺序对得上，且**不受** markdown 的字符预算影响。
#[tokio::test]
async fn changelog_files_is_structured_and_independent_of_markdown_budget() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("mod.txt"), b"b").expect("write mod");

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    seed(&handle, "new.txt", None, Some("n"));
    seed(&handle, "mod.txt", Some("a"), Some("b"));
    seed(&handle, "del.txt", Some("a"), None);

    let resp = client
        .get(format!("{}/workspace/changelog", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/changelog");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = resp.json().await.expect("changelog json");
    assert_eq!(body["revision"], 3);
    assert_eq!(
        body["files"],
        serde_json::json!([
            { "path": "new.txt", "status": "added", "hunk_count": 0 },
            { "path": "mod.txt", "status": "modified", "hunk_count": 1 },
            { "path": "del.txt", "status": "deleted", "hunk_count": 0 },
        ])
    );
    assert!(
        body["markdown"].as_str().unwrap_or("").contains("mod.txt"),
        "markdown 仍照旧"
    );

    // 把 markdown 的字符预算压到 1：`files` 不受影响（预算只裁 Markdown 里的 diff 段落）。
    {
        let mut cfg = handle.state.http.cfg.write().await;
        cfg.session_workspace_changelist
            .session_workspace_changelist_max_chars = 1;
    }
    let tiny: serde_json::Value = client
        .get(format!("{}/workspace/changelog", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/changelog (tiny budget)")
        .json()
        .await
        .expect("changelog json");
    assert_eq!(
        tiny["files"], body["files"],
        "`files` 是结构化投影，不受 markdown 字符预算影响"
    );
    assert!(
        tiny["markdown"].as_str().unwrap_or("").len()
            < body["markdown"].as_str().unwrap_or("").len(),
        "预算压到 1 后 markdown 应变短"
    );
}

/// 非法 `conversation_id` → 400 `INVALID_CONVERSATION_ID`（与其它工作区写路由同口径）。
#[tokio::test]
async fn changelist_restore_rejects_bad_conversation_id() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    let resp = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 0, "conversation_id": "bad id!" }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "INVALID_CONVERSATION_ID");
}

/// hunk 级：`files[i].hunk_count` 是 `hunks` 可用的下标范围；按 hunk 还原只打回选中的那块，
/// 其余保持会话改动；`revision` +1。
#[tokio::test]
async fn changelist_hunk_restore_reverts_only_selected_hunks() {
    let baseline = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\n";
    let current = "l1\nl2\nL3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nL12\n";
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("mod.txt"), current).expect("write mod");

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    seed(&handle, "mod.txt", Some(baseline), Some(current));

    // `files[i].hunk_count` 暴露可用的下标范围。
    let body: serde_json::Value = client
        .get(format!("{}/workspace/changelog", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/changelog")
        .json()
        .await
        .expect("changelog json");
    assert_eq!(body["files"][0]["status"], "modified");
    assert_eq!(
        body["files"][0]["hunk_count"], 2,
        "两处相隔的改动 = 两个 hunk"
    );

    // 只还原第 1 个 hunk。
    let resp = restore(
        &client,
        &handle.base_url,
        serde_json::json!({
            "expected_revision": 1,
            "hunks": [{ "path": "mod.txt", "indices": [0] }]
        }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = resp.json().await.expect("restore json");
    assert_eq!(body["revision"], 2, "一次还原 bump 一次");
    assert_eq!(
        body["hunks_restored"],
        serde_json::json!([{ "path": "mod.txt", "indices": [0] }])
    );
    assert_eq!(body["restored"], serde_json::json!([]));
    assert_eq!(body["deleted"], serde_json::json!([]));
    assert_eq!(body["skipped"], serde_json::json!([]));
    assert_eq!(
        std::fs::read_to_string(root.path().join("mod.txt")).expect("read mod"),
        "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nL12\n",
        "只打回第 1 块，第 2 块保持会话改动"
    );

    // 剩下的 hunk 数变成 1；越界下标 → 400。
    let after: serde_json::Value = client
        .get(format!("{}/workspace/changelog", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/changelog")
        .json()
        .await
        .expect("changelog json");
    assert_eq!(after["files"][0]["hunk_count"], 1);
    let oob = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 2, "hunks": [{ "path": "mod.txt", "indices": [1] }] }),
    )
    .await;
    assert_eq!(oob.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = oob.json().await.expect("error json");
    assert_eq!(body["code"], "INVALID_RESTORE_PATHS");
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("hunk_count"),
        "越界消息要点名 hunk_count：{body}"
    );

    // 空 `hunks` / 空 `indices` 都按 400（`hunks` 没有「缺省 = 全部」的语义）。
    let empty = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 2, "hunks": [] }),
    )
    .await;
    assert_eq!(empty.status(), reqwest::StatusCode::BAD_REQUEST);
    let empty_idx = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 2, "hunks": [{ "path": "mod.txt", "indices": [] }] }),
    )
    .await;
    assert_eq!(empty_idx.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = empty_idx.json().await.expect("error json");
    assert_eq!(body["code"], "INVALID_RESTORE_PATHS");
    assert!(
        body["message"].as_str().unwrap_or("").contains("indices"),
        "空 indices 要点名：{body}"
    );
    // 被拒的请求什么都没动：磁盘仍是上次还原后的内容、revision 还是 2。
    assert_eq!(
        std::fs::read_to_string(root.path().join("mod.txt")).expect("read mod"),
        "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nL12\n"
    );
    let still: serde_json::Value = client
        .get(format!("{}/workspace/changelog", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/changelog")
        .json()
        .await
        .expect("changelog json");
    assert_eq!(still["revision"], 2, "被拒的请求不得推进 revision");
}

/// `hunks` 与 `paths` 二选一；`hunks` 只支持 `modified` 的文件（新建 / 删除 → 400）。
#[tokio::test]
async fn changelist_hunk_restore_rejects_both_modes_and_non_modified_files() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("added.txt"), b"new file").expect("write added");

    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    seed(&handle, "added.txt", None, Some("new file"));

    let both = restore(
        &client,
        &handle.base_url,
        serde_json::json!({
            "expected_revision": 1,
            "paths": ["added.txt"],
            "hunks": [{ "path": "added.txt", "indices": [0] }]
        }),
    )
    .await;
    assert_eq!(both.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = both.json().await.expect("error json");
    assert_eq!(body["code"], "INVALID_RESTORE_PATHS");

    let added = restore(
        &client,
        &handle.base_url,
        serde_json::json!({ "expected_revision": 1, "hunks": [{ "path": "added.txt", "indices": [0] }] }),
    )
    .await;
    assert_eq!(added.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = added.json().await.expect("error json");
    assert_eq!(body["code"], "INVALID_RESTORE_PATHS");
    assert!(
        body["message"].as_str().unwrap_or("").contains("modified"),
        "要说明只支持 modified：{body}"
    );
    assert!(root.path().join("added.txt").exists(), "400 不得动文件");
}
