//! `GET /workspace/changelog/diff` 的 HTTP 冒烟：单路径 diff 的形状、`@@` 与 `hunk_count` 一致、
//! 截断标志、404 / 400 分档。
//!
//! 变更集是内存的（`ProcessHandles.workspace_changelist_registry`），seed 手法与
//! `handlers_changelist_restore_http_tests.rs` 相同。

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

fn seed(handle: &TestServeHandle, path: &str, before: Option<&str>, after: Option<&str>) {
    let cl = handle
        .state
        .aux
        .process_handles
        .workspace_changelist_registry
        .changelist_for_scope("__default__");
    cl.record_mutation(path, before.map(str::to_string), after.map(str::to_string));
}

/// `GET /workspace/changelog/diff?path=<p>`（`path` 按原样拼进 query，调用方负责 URL 编码）。
async fn get_diff(
    client: &reqwest::Client,
    base: &str,
    query: &str,
) -> (reqwest::StatusCode, serde_json::Value) {
    let resp = client
        .get(format!("{base}/workspace/changelog/diff?{query}"))
        .send()
        .await
        .expect("GET /workspace/changelog/diff");
    let status = resp.status();
    (status, resp.json().await.expect("diff json"))
}

/// `@@` 段数（= `hunk_count` 的判据）。
fn hunk_markers(diff: &str) -> usize {
    diff.lines().filter(|l| l.starts_with("@@")).count()
}

/// 最大的一条：`diff` 的 `@@` 段数**恒等于** `hunk_count`（同一个生成器、同一套分组），
/// 且带着 `a/<path>` / `b/<path>` 头与列表同口径的 `status` / `revision`。
#[tokio::test]
async fn diff_endpoint_matches_list_hunk_count() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    // 两处改动（中间隔 20 行 → context 3 下是两个 hunk）。
    let before: String = (0..30).map(|i| format!("line {i}\n")).collect();
    let mut after_lines: Vec<String> = (0..30).map(|i| format!("line {i}\n")).collect();
    after_lines[2] = "changed 2\n".to_string();
    after_lines[27] = "changed 27\n".to_string();
    let after: String = after_lines.concat();
    seed(&handle, "big.txt", Some(&before), Some(&after));

    let list: serde_json::Value = client
        .get(format!("{}/workspace/changelog", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/changelog")
        .json()
        .await
        .expect("changelog json");
    let listed = &list["files"][0];
    assert_eq!(listed["path"], "big.txt", "{list}");

    let (status, body) = get_diff(&client, &handle.base_url, "path=big.txt").await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    let diff = body["diff"].as_str().expect("diff");
    assert_eq!(
        hunk_markers(diff),
        listed["hunk_count"].as_u64().expect("hunk_count") as usize,
        "diff 的 @@ 段数必须等于列表里的 hunk_count：{body}"
    );
    assert!(hunk_markers(diff) >= 2, "两处改动 → 至少两个 hunk：{diff}");
    assert!(diff.contains("--- a/big.txt"), "{diff}");
    assert!(diff.contains("+++ b/big.txt"), "{diff}");
    assert_eq!(body["status"], "modified", "{body}");
    assert_eq!(body["path"], "big.txt", "{body}");
    assert_eq!(body["diff_truncated"], false, "{body}");
    assert_eq!(
        body["revision"], list["revision"],
        "同一个 revision 口径（可判断「这份 diff 是不是我刚拉的列表那一版」）：{body}"
    );
}

/// `deleted` 的路径也能取 diff（全删形态），`added` 是全增形态——**都不会** 404。
#[tokio::test]
async fn diff_works_for_added_and_deleted_paths() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    seed(&handle, "new.txt", None, Some("a\nb\n"));
    seed(&handle, "del.txt", Some("x\ny\n"), None);

    let (status, added) = get_diff(&client, &handle.base_url, "path=new.txt").await;
    assert_eq!(status, reqwest::StatusCode::OK, "{added}");
    assert_eq!(added["status"], "added", "{added}");
    let diff = added["diff"].as_str().expect("diff");
    assert!(diff.contains("+a"), "{diff}");
    assert!(!diff.contains("\n-a"), "新建不该有删除行：{diff}");

    let (status, deleted) = get_diff(&client, &handle.base_url, "path=del.txt").await;
    assert_eq!(status, reqwest::StatusCode::OK, "{deleted}");
    assert_eq!(deleted["status"], "deleted", "{deleted}");
    let diff = deleted["diff"].as_str().expect("diff");
    assert!(diff.contains("-x"), "{diff}");
    assert_eq!(deleted["hunk_count"], 0, "非 modified 恒 0：{deleted}");
}

/// 单文件上限：> 6000 字符的 diff 截断并置 `diff_truncated`（给前缀，不是空串）。
///
/// 顺带钉住一条**容易被误用**的性质：**截断后可见的 `@@` 段数少于 `hunk_count`**
/// （后者按全文算）——所以「拿 diff 的段数去对齐 `hunks` 还原下标」只在 `diff_truncated == false` 时成立。
#[tokio::test]
async fn diff_truncation_is_flagged_and_may_hide_hunks() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    // 200 处改动、每处后面跟 8 行未改动内容（> 2×context 3 → 每处各成一段），总长必然越过 6000 字符。
    let (mut before, mut after) = (String::new(), String::new());
    for i in 0..200usize {
        before.push_str(&format!("change target {i}\n"));
        after.push_str(&format!("CHANGED target {i}\n"));
        for j in 0..8usize {
            let pad = format!("pad {i}-{j}\n");
            before.push_str(&pad);
            after.push_str(&pad);
        }
    }
    seed(&handle, "huge.txt", Some(&before), Some(&after));

    let (status, body) = get_diff(&client, &handle.base_url, "path=huge.txt").await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["diff_truncated"], true, "{body}");
    let diff = body["diff"].as_str().expect("diff");
    assert!(!diff.is_empty(), "截断给的是前缀，不是空串：{body}");
    assert_eq!(
        diff.chars().count(),
        crate::workspace::changelist::UNIFIED_DIFF_MAX_CHARS,
        "截断点 = 单文件上限"
    );
    let hunk_count = body["hunk_count"].as_u64().expect("hunk_count") as usize;
    assert!(hunk_count > 1, "现场应有多个 hunk：{body}");
    assert!(
        hunk_markers(diff) < hunk_count,
        "截断后可见的 @@ 应少于按全文算的 hunk_count：{} vs {hunk_count}",
        hunk_markers(diff)
    );
}

/// 不在变更集里的路径 → 404 `CHANGELOG_PATH_NOT_FOUND`（不是空 diff、不是 200）。
#[tokio::test]
async fn diff_unknown_path_is_404() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;
    seed(&handle, "a.txt", Some("old"), Some("new"));

    let (status, body) = get_diff(&client, &handle.base_url, "path=nope.txt").await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "CHANGELOG_PATH_NOT_FOUND", "{body}");

    // 带首尾空白的路径**不** trim 成 `a.txt`：查不到就是 404。
    let (status, body) = get_diff(&client, &handle.base_url, "path=%20a.txt").await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "CHANGELOG_PATH_NOT_FOUND", "{body}");
}

/// 空 `path` → 400 `WORKSPACE_PATH_EMPTY`；变更集关闭 → 400 `WORKSPACE_CHANGELIST_DISABLED`。
#[tokio::test]
async fn diff_rejects_empty_path_and_disabled_changelist() {
    let root = tempfile::tempdir().expect("tempdir");
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    set_workspace(&client, &handle.base_url, root.path()).await;

    let (status, body) = get_diff(&client, &handle.base_url, "path=").await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "WORKSPACE_PATH_EMPTY", "{body}");

    // **缺省** `path` 参数也是同一个码（不是 axum 的纯文本 400）：`path` 在 DTO 里
    // `#[serde(default)]`，与 `/workspace/file/raw` 同一写法。
    let resp = client
        .get(format!("{}/workspace/changelog/diff", handle.base_url))
        .send()
        .await
        .expect("GET /workspace/changelog/diff");
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = resp.json().await.expect("ApiError 形状");
    assert_eq!(body["code"], "WORKSPACE_PATH_EMPTY", "{body}");

    {
        let mut cfg = handle.state.http.cfg.write().await;
        cfg.session_workspace_changelist
            .session_workspace_changelist_enabled = false;
    }
    let (status, body) = get_diff(&client, &handle.base_url, "path=a.txt").await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "WORKSPACE_CHANGELIST_DISABLED", "{body}");
}
