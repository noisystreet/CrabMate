//! `PATCH /conversation/{conversation_id}` 的轻量 HTTP 冒烟：真实 axum 路由 + 真实配置，
//! 不启 LLM、不挂 Bearer。
//!
//! 断言只依赖**契约形状**与**错误码**：`start_test_serve` 会合并本机
//! `~/.config/crabmate/config.toml`，钉死某个配置值会让测试在开发机上翻车。

use crate::cm_api_contract::conversation_title::CONVERSATION_TITLE_MAX_CHARS;
use crate::test_serve::{TestServeHandle, start_test_serve};

fn loopback_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("reqwest client")
}

fn user_message(text: &str) -> crate::types::Message {
    crate::types::Message {
        role: "user".to_string(),
        content: Some(crate::types::MessageContent::from(text)),
        reasoning_content: None,
        reasoning_details: None,
        tool_calls: None,
        name: None,
        tool_call_id: None,
    }
}

/// 造一个已落库会话（`PATCH` 要求会话已存在——不做 upsert）。
async fn seed_conversation(
    handle: &TestServeHandle,
    id: &str,
    messages: Vec<crate::types::Message>,
) {
    let outcome = handle
        .state
        .conversation
        .save_conversation_messages_if_revision(
            id.to_string(),
            messages,
            None,
            None,
            None,
            None,
            Vec::new(),
        )
        .await;
    assert_eq!(outcome, crate::SaveConversationOutcome::Saved, "造会话失败");
}

async fn get_messages(client: &reqwest::Client, base_url: &str, cid: &str) -> serde_json::Value {
    client
        .get(format!("{base_url}/conversation/messages"))
        .query(&[("conversation_id", cid)])
        .send()
        .await
        .expect("GET /conversation/messages")
        .json()
        .await
        .expect("messages json")
}

async fn fetch_revision(client: &reqwest::Client, base_url: &str, cid: &str) -> u64 {
    get_messages(client, base_url, cid).await["revision"]
        .as_u64()
        .expect("revision u64")
}

async fn patch_title(
    client: &reqwest::Client,
    base_url: &str,
    cid: &str,
    body: serde_json::Value,
) -> reqwest::Response {
    client
        .patch(format!("{base_url}/conversation/{cid}"))
        .json(&body)
        .send()
        .await
        .expect("PATCH /conversation/{conversation_id}")
}

/// 写显式标题 → 响应回带生效视图 → `GET /conversation/messages` 读到**同一个字**。
#[tokio::test]
async fn conversation_title_roundtrip_is_visible_through_get_messages() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_1";
    seed_conversation(&handle, cid, vec![user_message("帮我排查发布脚本")]).await;

    // 没写过显式标题：派生自首条真实用户消息。
    let before = get_messages(&client, &handle.base_url, cid).await;
    assert_eq!(before["title"], "帮我排查发布脚本");
    assert_eq!(before["title_source"], "derived");

    let resp = patch_title(
        &client,
        &handle.base_url,
        cid,
        serde_json::json!({ "title": "  发布排查  " }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = resp.json().await.expect("title view json");
    assert_eq!(body["conversation_id"], cid);
    assert_eq!(body["title"], "发布排查", "写入前须 trim");
    assert_eq!(body["title_source"], "explicit");

    let after = get_messages(&client, &handle.base_url, cid).await;
    assert_eq!(after["title"], "发布排查", "两个读路径必须是同一个字");
    assert_eq!(after["title_source"], "explicit");
}

/// `null` = 清除显式标题，回落到派生（**不是**留成空串）。
#[tokio::test]
async fn conversation_title_null_clears_back_to_derived() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_2";
    seed_conversation(&handle, cid, vec![user_message("原始首条消息")]).await;

    let set = patch_title(
        &client,
        &handle.base_url,
        cid,
        serde_json::json!({ "title": "改过的名" }),
    )
    .await;
    assert_eq!(set.status(), reqwest::StatusCode::OK);

    let cleared = patch_title(
        &client,
        &handle.base_url,
        cid,
        serde_json::json!({ "title": null }),
    )
    .await;
    assert_eq!(cleared.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = cleared.json().await.expect("title view json");
    assert_eq!(body["title"], "原始首条消息");
    assert_eq!(body["title_source"], "derived");

    let after = get_messages(&client, &handle.base_url, cid).await;
    assert_eq!(after["title"], "原始首条消息");
    assert_eq!(after["title_source"], "derived");
}

/// 空 / 纯空白 / 超长 / 含换行：一律 400 `INVALID_CONVERSATION_TITLE`，**不**静默回落。
#[tokio::test]
async fn conversation_title_rejects_bad_titles() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_3";
    seed_conversation(&handle, cid, vec![user_message("seed")]).await;

    let too_long = "名".repeat(CONVERSATION_TITLE_MAX_CHARS + 1);
    for (label, raw) in [
        ("空串", ""),
        ("纯空白", "   \t "),
        ("含换行", "第一行\n第二行"),
        ("超长", too_long.as_str()),
    ] {
        let resp = patch_title(
            &client,
            &handle.base_url,
            cid,
            serde_json::json!({ "title": raw }),
        )
        .await;
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "{label} 必须 400"
        );
        let body: serde_json::Value = resp.json().await.expect("error json");
        assert_eq!(body["code"], "INVALID_CONVERSATION_TITLE", "{label}");
    }

    // 一串 400 之后标题仍是原来的（没被任何一次失败请求改掉）。
    let after = get_messages(&client, &handle.base_url, cid).await;
    assert_eq!(after["title_source"], "derived");
    assert_eq!(after["title"], "seed");
}

/// 缺 `title` 字段 = 什么都没申请 → 400 `EMPTY_CONVERSATION_TITLE_PATCH`（不猜意图）。
#[tokio::test]
async fn conversation_title_missing_field_is_400() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_4";
    seed_conversation(&handle, cid, vec![user_message("seed")]).await;

    let resp = patch_title(&client, &handle.base_url, cid, serde_json::json!({})).await;
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "EMPTY_CONVERSATION_TITLE_PATCH");
}

/// 拼错的键（`{"name": …}`）落本端点自己的 400，而不是 axum `Json` 提取阶段的 **422**：
/// 响应表只声明了 400/401/404/500，不该多长一种错误体（与 `ConversationStatePatch` 同取向）。
#[tokio::test]
async fn conversation_title_typo_key_is_400_not_422() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_8";
    seed_conversation(&handle, cid, vec![user_message("seed")]).await;

    let resp = patch_title(
        &client,
        &handle.base_url,
        cid,
        serde_json::json!({ "name": "新名" }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "EMPTY_CONVERSATION_TITLE_PATCH");

    // 原值没被动过。
    assert_eq!(
        get_messages(&client, &handle.base_url, cid).await["title"],
        "seed"
    );
}

/// 不存在的会话 → 404 `CONVERSATION_NOT_FOUND`（**不做** upsert）。
#[tokio::test]
async fn conversation_title_reports_missing_conversation_as_404() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let resp = patch_title(
        &client,
        &handle.base_url,
        "conv_no_such_title_1",
        serde_json::json!({ "title": "新名" }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "CONVERSATION_NOT_FOUND");
}

/// 非法的 `conversation_id`（含非法字符）→ 400 `INVALID_CONVERSATION_ID`。
#[tokio::test]
async fn conversation_title_rejects_invalid_conversation_id() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    // `%21` 解出来是 `!`，不在 `[A-Za-z0-9-_.:]` 里。
    let resp = patch_title(
        &client,
        &handle.base_url,
        "conv%21bad",
        serde_json::json!({ "title": "新名" }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = resp.json().await.expect("error json");
    assert_eq!(body["code"], "INVALID_CONVERSATION_ID");
}

/// 同名重复写不报错（幂等）。
#[tokio::test]
async fn conversation_title_is_idempotent_for_same_value() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_5";
    seed_conversation(&handle, cid, vec![user_message("seed")]).await;

    for _ in 0..2 {
        let resp = patch_title(
            &client,
            &handle.base_url,
            cid,
            serde_json::json!({ "title": "同名" }),
        )
        .await;
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = resp.json().await.expect("title view json");
        assert_eq!(body["title"], "同名");
    }
}

/// 改标题**不** bump `revision`（否则进行中回合的 CAS 落盘会变 `Conflict`），
/// 且回合落盘不得把标题冲掉。
#[tokio::test]
async fn conversation_title_does_not_bump_revision_nor_get_clobbered_by_turn_save() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_6";
    seed_conversation(&handle, cid, vec![user_message("seed")]).await;
    let revision_before = fetch_revision(&client, &handle.base_url, cid).await;

    let resp = patch_title(
        &client,
        &handle.base_url,
        cid,
        serde_json::json!({ "title": "用户改过的名" }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        fetch_revision(&client, &handle.base_url, cid).await,
        revision_before,
        "改标题不得 bump revision"
    );

    // 模拟下一轮落盘：拿回合开始读到的 revision 做 CAS，必须仍然 `Saved`。
    let turn_save = handle
        .state
        .conversation
        .save_conversation_messages_if_revision(
            cid.to_string(),
            vec![crate::types::Message::system_only("s".to_string())],
            None,
            None,
            None,
            Some(revision_before),
            Vec::new(),
        )
        .await;
    assert_eq!(turn_save, crate::SaveConversationOutcome::Saved);

    let after = get_messages(&client, &handle.base_url, cid).await;
    assert_eq!(after["title"], "用户改过的名", "回合落盘不得冲掉标题");
    assert_eq!(after["title_source"], "explicit");
}

/// 没有可派生的用户消息时：`title` 省略、`title_source = none`（不回空串）。
#[tokio::test]
async fn conversation_title_is_absent_when_no_real_user_message() {
    let handle = start_test_serve(None).await;
    let client = loopback_http_client();
    let cid = "conv_title_smoke_7";
    seed_conversation(
        &handle,
        cid,
        vec![crate::types::Message::system_only("s".to_string())],
    )
    .await;

    let body = get_messages(&client, &handle.base_url, cid).await;
    assert!(
        body.get("title").is_none(),
        "没有可派生的标题时应省略该键，got: {body}"
    );
    assert_eq!(body["title_source"], "none");

    // 这类会话仍可显式写标题：写完之后 `title_source` 变 `explicit`。
    let resp = patch_title(
        &client,
        &handle.base_url,
        cid,
        serde_json::json!({ "title": "空会话也能命名" }),
    )
    .await;
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let view: serde_json::Value = resp.json().await.expect("title view json");
    assert_eq!(view["title"], "空会话也能命名");
    assert_eq!(view["title_source"], "explicit");
}
