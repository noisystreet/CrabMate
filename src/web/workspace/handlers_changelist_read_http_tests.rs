//! `GET /workspace/changelog` 的 HTTP 冒烟：结构化 `files` 的条数上限与截断标志。
//!
//! 变更集是**内存**的（`ProcessHandles.workspace_changelist_registry`），所以这里不走工具，
//! 直接往 registry 的 `__default__` 作用域 `record_mutation` 造条目（与
//! `handlers_changelist_restore_http_tests.rs` 同一套 seed 手法）。

use crate::test_serve::{TestServeHandle, start_test_serve};

use crate::test_support::loopback_http_client;

async fn set_workspace(client: &reqwest::Client, base: &str, path: &std::path::Path) {
    let set = client
        .post(format!("{base}/workspace"))
        .json(&serde_json::json!({ "path": path }))
        .send()
        .await
        .expect("POST /workspace");
    assert!(set.status().is_success(), "set workspace");
}

/// 往缺省作用域（`__default__`）的变更集里记一条。
fn seed(handle: &TestServeHandle, path: &str, before: Option<&str>, after: Option<&str>) {
    let cl = handle
        .state
        .aux
        .process_handles
        .workspace_changelist_registry
        .changelist_for_scope("__default__");
    cl.record_mutation(path, before.map(str::to_string), after.map(str::to_string));
}

async fn get_changelog(client: &reqwest::Client, base: &str) -> serde_json::Value {
    let resp = client
        .get(format!("{base}/workspace/changelog"))
        .send()
        .await
        .expect("GET /workspace/changelog");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    resp.json().await.expect("changelog json")
}

/// 验收第 1 条：1 增 1 改 1 删 → `files` 恰好 3 条、状态对得上，且带上限/截断元信息。
#[tokio::test]
async fn changelog_files_are_structured_with_limit_meta() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    seed(&handle, "new.txt", None, Some("created"));
    seed(&handle, "mod.txt", Some("old"), Some("new"));
    seed(&handle, "del.txt", Some("gone"), None);

    let body = get_changelog(&client, &handle.base_url).await;
    assert!(body.get("error").is_none(), "{body}");
    assert_eq!(body["revision"], 3, "{body}");

    let files = body["files"].as_array().expect("files");
    assert_eq!(files.len(), 3, "恰好 3 条：{body}");
    let statuses: Vec<&str> = files
        .iter()
        .map(|f| f["status"].as_str().expect("status"))
        .collect();
    assert_eq!(
        statuses,
        vec!["added", "modified", "deleted"],
        "顺序 = 首次触碰顺序，类型与写入语义一致：{body}"
    );
    assert_eq!(files[0]["path"], "new.txt", "{body}");
    assert_eq!(files[1]["path"], "mod.txt", "{body}");
    assert_eq!(files[2]["path"], "del.txt", "{body}");

    // 上限/截断元信息：未超限。
    assert_eq!(body["files_total"], 3, "{body}");
    assert_eq!(body["files_limit"], 500, "{body}");
    assert_eq!(body["files_truncated"], false, "{body}");
}

/// 验收第 4 条：超过上限时**不静默截断**——条数封顶、`files_truncated` 为真、`files_total` 是全量。
#[tokio::test]
async fn changelog_files_truncated_over_limit_is_flagged() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    // 501 条（`added`：baseline 不存在，不用算逐文件 diff，造起来便宜）。
    let total = 501usize;
    for i in 0..total {
        seed(&handle, &format!("f{i:04}.txt"), None, Some("x"));
    }

    let body = get_changelog(&client, &handle.base_url).await;
    let files = body["files"].as_array().expect("files");
    assert_eq!(files.len(), 500, "条数封顶在 files_limit：{body}");
    assert_eq!(body["files_limit"], 500, "{body}");
    assert_eq!(body["files_total"], total, "总数必须是全量：{body}");
    assert_eq!(body["files_truncated"], true, "必须带截断标志：{body}");
    assert_eq!(
        files[0]["path"], "f0000.txt",
        "前 N 条按首次触碰顺序：{body}"
    );
    assert_eq!(files[499]["path"], "f0499.txt", "{body}");
}
