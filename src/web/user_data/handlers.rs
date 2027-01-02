//! `GET` / `PUT` / `POST` **`/user-data/*`**（受保护路由；密钥不落 GET 明文）。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::header::ETAG;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value;

use crate::cm_api_contract::error_codes::{INVALID_IF_MATCH, USER_DATA_CONFLICT};
use crate::cm_api_contract::sessions::PutWebSessionsBody;
use crate::user_data::{
    LlmOverridesFile, McpServerStatusEntry, McpServersFile, McpServersFilePublic,
    McpServersImportResponse, McpServersStatusResponse, SecretWriteBody, SecretsStatusResponse,
    UserDataWriteError, UserPrefs, WebSessionsFile, WorkspaceListEntry,
};
use crate::user_data::{
    append_mcp_json_import, ensure_user_data_tree, list_workspaces, load_llm_overrides,
    load_mcp_servers, load_prefs_fresh, load_web_sessions, mcp_servers_file_public,
    merge_mcp_commands_from_stored, normalize_mcp_servers_file, save_llm_overrides_if_revision,
    save_mcp_servers, save_prefs_if_revision, save_web_sessions_if_revision, secrets_status,
    validate_mcp_secret_server_id, validate_sessions_value, write_secret_mcp_bearer,
    write_secret_web_api_bearer,
};
use crate::web::app_state::AppStateHttpCore;
use crate::web::http_types::chat::ApiError;

#[derive(Debug, Deserialize)]
pub(crate) struct McpRemoteAuthBody {
    /// Bearer token；空字符串清除本机 secret。
    #[serde(default)]
    pub(crate) bearer_token: Option<String>,
}

fn user_data_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, String) {
    (status, msg.into())
}

/// 写 `ETag: "<revision>"`（与 body 里的 `revision` 同值，`#1621`）。
fn insert_revision_etag(resp: &mut Response, revision: u64) {
    // 纯数字 + 引号，`HeaderValue` 一定合法；`Err` 只可能是理论上不可达，忽略即可。
    if let Ok(v) = HeaderValue::from_str(&format!("\"{revision}\"")) {
        resp.headers_mut().insert(ETAG, v);
    }
}

/// 带 `ETag` 的 JSON 响应（`GET`）。
fn json_with_etag<T: serde::Serialize>(body: T, revision: u64) -> Response {
    let mut resp = Json(body).into_response();
    insert_revision_etag(&mut resp, revision);
    resp
}

/// `204 No Content` + 写后的 `ETag`：Client 不用再 `GET` 就拿到新 `revision`。
fn no_content_with_etag(revision: u64) -> Response {
    let mut resp = StatusCode::NO_CONTENT.into_response();
    insert_revision_etag(&mut resp, revision);
    resp
}

/// 从 `If-Match` 解析期望 `revision`（`#1621`）。
///
/// - 缺省或 `*` ⇒ `None`（**无版本约束**：旧 Client 行为不变）；
/// - `"<n>"` ⇒ `Some(n)`。**只支持单个强 ETag**：弱 ETag（`W/"…"`）与逗号列表一律 400
///   （我们发的就是强 ETag，弱校验会静默丢掉「版本必须相等」这层保护）。
fn parse_if_match_revision(headers: &HeaderMap) -> Result<Option<u64>, String> {
    let Some(raw) = headers.get("if-match") else {
        return Ok(None);
    };
    let text = raw
        .to_str()
        .map_err(|_| "If-Match 不是合法 ASCII".to_string())?
        .trim();
    if text == "*" {
        return Ok(None);
    }
    // 回显客户端头值时截断（§4.5：别把任意长度/形状的入参原样灌进错误体与日志）。
    let shown = crate::cm_types::text_utils::preview_chars(text, 48);
    let inner = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or_else(|| {
            format!("If-Match 须是强 ETag \"<revision>\"（不支持弱 ETag 与列表）：{shown}")
        })?;
    let n: u64 = inner
        .parse()
        .map_err(|_| format!("If-Match 里的 revision 不是非负整数：{shown}"))?;
    Ok(Some(n))
}

/// 409：`expected_revision` 与盘上不符（`#1621`）。载明两个值，Client 据此重读后重试。
fn user_data_conflict_response(expected: u64, actual: u64) -> Response {
    (
        StatusCode::CONFLICT,
        Json(ApiError::new(
            USER_DATA_CONFLICT,
            format!(
                "用户数据已被其他请求更新（期望 revision {expected}，当前 {actual}）：请重新 GET 后再写"
            ),
        )),
    )
        .into_response()
}

fn invalid_if_match_response(msg: String) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(ApiError::new(INVALID_IF_MATCH, msg)),
    )
        .into_response()
}

fn mcp_status_from_runtime(st: crate::mcp::McpServerRuntimeStatus) -> McpServerStatusEntry {
    McpServerStatusEntry {
        id: st.id,
        name: st.name,
        slug: st.slug,
        enabled: st.enabled,
        connected: st.connected,
        transport: st.transport,
        openai_tool_names: st.openai_tool_names,
        remote_tools: st.remote_tools,
        last_error: st.last_error,
        last_error_kind: st.last_error_kind,
    }
}

pub(crate) async fn get_prefs_handler() -> Response {
    let _ = ensure_user_data_tree();
    // `load_prefs_fresh`（按文件指纹校验）而非 `load_prefs`：另一个实例刚写过时，`GET` 必须
    // 看到新 `revision`，否则「冲突 → 重读 → 重试」会拿着旧值打同一堵墙（`#1621`）。
    let prefs = load_prefs_fresh();
    let rev = prefs.revision;
    json_with_etag(prefs, rev)
}

/// 写偏好（`#1621`）：带 `If-Match: "<revision>"` 就是条件写（不符 → **409 `USER_DATA_CONFLICT`**）；
/// 不带（旧 Client）则是无条件写，行为与之前一致。
pub(crate) async fn put_prefs_handler(
    headers: HeaderMap,
    Json(prefs): Json<UserPrefs>,
) -> Response {
    let expected = match parse_if_match_revision(&headers) {
        Ok(v) => v,
        Err(msg) => return invalid_if_match_response(msg),
    };
    match save_prefs_if_revision(&prefs, expected) {
        Ok(revision) => no_content_with_etag(revision),
        Err(UserDataWriteError::Conflict { expected, actual }) => {
            user_data_conflict_response(expected, actual)
        }
        Err(UserDataWriteError::Other(msg)) => {
            (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response()
        }
    }
}

pub(crate) async fn get_llm_overrides_handler() -> Response {
    let _ = ensure_user_data_tree();
    // 与 prefs 同口径：`ETag: "<revision>"` 与 body 的 `revision` 同值（乐观锁，`#1689`）。
    let file = load_llm_overrides();
    let rev = file.revision;
    json_with_etag(file, rev)
}

/// 写 LLM 覆盖（`#1689`）：与 prefs / sessions 同一套条件写——带
/// `If-Match: "<revision>"` 就是条件写（不符 → **409 `USER_DATA_CONFLICT`**，且**不写盘**）；
/// 不带（旧 Client）则是无条件写，行为与之前一致。
pub(crate) async fn put_llm_overrides_handler(
    headers: HeaderMap,
    Json(file): Json<LlmOverridesFile>,
) -> Response {
    let expected = match parse_if_match_revision(&headers) {
        Ok(v) => v,
        Err(msg) => return invalid_if_match_response(msg),
    };
    match save_llm_overrides_if_revision(&file, expected) {
        Ok(revision) => no_content_with_etag(revision),
        Err(UserDataWriteError::Conflict { expected, actual }) => {
            user_data_conflict_response(expected, actual)
        }
        Err(UserDataWriteError::Other(msg)) => {
            (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response()
        }
    }
}

pub(crate) async fn get_secrets_status_handler() -> Json<SecretsStatusResponse> {
    Json(secrets_status())
}

pub(crate) async fn put_secret_web_api_bearer_handler(
    Json(body): Json<SecretWriteBody>,
) -> Result<StatusCode, (StatusCode, String)> {
    let token = body.token.or(body.api_key).unwrap_or_default();
    write_secret_web_api_bearer(&token)
        .map_err(|e| user_data_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn get_workspaces_handler()
-> Result<Json<Vec<WorkspaceListEntry>>, (StatusCode, String)> {
    list_workspaces()
        .map(Json)
        .map_err(|e| user_data_err(StatusCode::INTERNAL_SERVER_ERROR, e))
}

pub(crate) async fn get_current_sessions_handler(State(http): State<AppStateHttpCore>) -> Response {
    let ws = http.effective_workspace_path().await;
    let file = load_web_sessions(&ws);
    let rev = file.revision;
    json_with_etag(file, rev)
}

/// 写侧栏会话（`#1621`）：与 prefs 同一套条件写（`If-Match` 不符 → 409 `USER_DATA_CONFLICT`）。
pub(crate) async fn put_current_sessions_handler(
    State(http): State<AppStateHttpCore>,
    headers: HeaderMap,
    Json(body): Json<PutWebSessionsBody>,
) -> Response {
    if let Err(e) = validate_sessions_value(&body.sessions) {
        return user_data_err(StatusCode::BAD_REQUEST, e).into_response();
    }
    let expected = match parse_if_match_revision(&headers) {
        Ok(v) => v,
        Err(msg) => return invalid_if_match_response(msg),
    };
    let ws = http.effective_workspace_path().await;
    let file = WebSessionsFile {
        schema_version: crate::user_data::SCHEMA_VERSION,
        revision: 0,
        sessions: body.sessions,
        active_session_id: body.active_session_id,
    };
    match save_web_sessions_if_revision(&ws, &file, expected) {
        Ok(revision) => no_content_with_etag(revision),
        Err(UserDataWriteError::Conflict { expected, actual }) => {
            user_data_conflict_response(expected, actual)
        }
        Err(UserDataWriteError::Other(msg)) => {
            (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response()
        }
    }
}

pub(crate) async fn get_mcp_servers_handler(
    State(_http): State<AppStateHttpCore>,
) -> Json<McpServersFilePublic> {
    let _ = ensure_user_data_tree();
    let file = load_mcp_servers();
    Json(mcp_servers_file_public(&file))
}

fn decode_mcp_servers_put(value: Value) -> Result<McpServersFile, String> {
    if let Ok(file) = serde_json::from_value::<McpServersFile>(value.clone())
        && !file.servers.is_empty()
    {
        return Ok(file);
    }
    if value.get("mcpServers").is_some() {
        let imported = crate::user_data::mcp_json_import::import_mcp_json_value(&value)?;
        let global_enabled = value
            .get("global_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let tool_timeout_secs = value
            .get("tool_timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(60)
            .max(1);
        return Ok(McpServersFile {
            schema_version: crate::user_data::SCHEMA_VERSION,
            global_enabled,
            tool_timeout_secs,
            servers: imported.entries,
        });
    }
    serde_json::from_value::<McpServersFile>(value).map_err(|e| {
        format!(
            "MCP 配置 JSON 无效（须为 CrabMate mcp_servers 或含 mcpServers 的 MCP 配置 JSON）: {e}"
        )
    })
}

pub(crate) async fn put_mcp_servers_handler(
    State(_http): State<AppStateHttpCore>,
    Json(body): Json<Value>,
) -> Result<StatusCode, (StatusCode, String)> {
    let file =
        decode_mcp_servers_put(body).map_err(|e| user_data_err(StatusCode::BAD_REQUEST, e))?;
    let file = merge_mcp_commands_from_stored(file);
    let file =
        normalize_mcp_servers_file(file).map_err(|e| user_data_err(StatusCode::BAD_REQUEST, e))?;
    save_mcp_servers(&file).map_err(|e| user_data_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    crate::mcp::clear_mcp_process_cache().await;
    Ok(StatusCode::NO_CONTENT)
}

fn decode_mcp_json_import_body(body: Value) -> Result<Value, String> {
    if let Some(text) = body.as_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("JSON 为空".to_string());
        }
        return serde_json::from_str(trimmed).map_err(|e| format!("JSON 解析失败: {e}"));
    }
    Ok(body)
}

pub(crate) async fn post_mcp_servers_import_handler(
    Json(body): Json<Value>,
) -> Result<Json<McpServersImportResponse>, (StatusCode, String)> {
    let _ = ensure_user_data_tree();
    let value =
        decode_mcp_json_import_body(body).map_err(|e| user_data_err(StatusCode::BAD_REQUEST, e))?;
    let resp =
        append_mcp_json_import(&value).map_err(|e| user_data_err(StatusCode::BAD_REQUEST, e))?;
    crate::mcp::clear_mcp_process_cache().await;
    Ok(Json(resp))
}

pub(crate) async fn get_mcp_servers_status_handler(
    State(http): State<AppStateHttpCore>,
) -> Json<McpServersStatusResponse> {
    let _ = ensure_user_data_tree();
    let file = load_mcp_servers();
    let cfg = http.cfg.read().await;
    let resolved = crate::mcp::resolve_mcp_config(&cfg);
    let runtime = crate::mcp::mcp_servers_runtime_status(&resolved).await;
    let servers: Vec<McpServerStatusEntry> =
        runtime.into_iter().map(mcp_status_from_runtime).collect();
    Json(McpServersStatusResponse {
        global_enabled: file.global_enabled,
        tool_timeout_secs: file.tool_timeout_secs,
        servers,
    })
}

pub(crate) async fn put_mcp_server_remote_auth_handler(
    State(_http): State<AppStateHttpCore>,
    Path(server_id): Path<String>,
    Json(body): Json<McpRemoteAuthBody>,
) -> Result<StatusCode, (StatusCode, String)> {
    let id = validate_mcp_secret_server_id(&server_id)
        .map_err(|e| user_data_err(StatusCode::BAD_REQUEST, e))?
        .to_string();
    let file = load_mcp_servers();
    let Some(srv) = file.servers.iter().find(|s| s.id == id) else {
        return Err(user_data_err(StatusCode::NOT_FOUND, "未找到 MCP 服务器"));
    };
    if !srv.has_remote_url() {
        return Err(user_data_err(
            StatusCode::BAD_REQUEST,
            "仅远程（url）MCP 服务器可设置 Bearer",
        ));
    }
    let token = body.bearer_token.unwrap_or_default();
    write_secret_mcp_bearer(&id, &token)
        .map_err(|e| user_data_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    crate::mcp::clear_mcp_process_cache().await;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn post_mcp_server_probe_handler(
    State(http): State<AppStateHttpCore>,
    Path(server_id): Path<String>,
) -> Result<Json<McpServerStatusEntry>, (StatusCode, String)> {
    let cfg = http.cfg.read().await;
    let resolved = crate::mcp::resolve_mcp_config(&cfg);
    let Some(server) = resolved.servers.iter().find(|s| s.id == server_id) else {
        return Err(user_data_err(StatusCode::NOT_FOUND, "未找到 MCP 服务器"));
    };
    let st = crate::mcp::probe_mcp_server(server).await;
    Ok(Json(mcp_status_from_runtime(st)))
}

pub(crate) async fn post_mcp_servers_probe_all_handler(
    State(http): State<AppStateHttpCore>,
) -> Json<Vec<McpServerStatusEntry>> {
    let cfg = http.cfg.read().await;
    let resolved = crate::mcp::resolve_mcp_config(&cfg);
    let mut out = Vec::new();
    for server in resolved.servers.iter().filter(|s| s.enabled) {
        let st = crate::mcp::probe_mcp_server(server).await;
        out.push(mcp_status_from_runtime(st));
    }
    Json(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::user_data::test_support::{lock_prefs, user_data_root};

    fn if_match(raw: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            "if-match",
            HeaderValue::from_str(raw).expect("if-match header value"),
        );
        h
    }

    fn etag_revision(resp: &Response) -> Option<u64> {
        resp.headers()
            .get(ETAG)?
            .to_str()
            .ok()?
            .trim_matches('"')
            .parse()
            .ok()
    }

    async fn body_text(resp: Response) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("read body");
        String::from_utf8_lossy(&bytes).to_string()
    }

    /// #1597：`PUT /user-data/prefs` 写入的 `show_turn_context_inject` 必须经 `GET` 回显。
    ///
    /// 直调 handler（两者都不需要 `AppState`），避免为一条 DTO 往返引入 HTTP 测试基建。
    /// 自带 current-thread runtime 而非 `#[tokio::test]`：`prefs.json` 的串行锁是 std 锁，
    /// 不能持着它跨 `await`（clippy `await_holding_lock`），故锁留在 `block_on` 之外。
    #[test]
    fn put_then_get_prefs_echoes_show_turn_context_inject() {
        let _g = lock_prefs();
        let _root = user_data_root();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("current-thread runtime");
        rt.block_on(async {
            let prefs = UserPrefs {
                locale: Some("zh".to_string()),
                show_turn_context_inject: Some(true),
                ..UserPrefs::default()
            };
            let resp = put_prefs_handler(HeaderMap::new(), Json(prefs)).await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT);
            let put_rev = etag_revision(&resp).expect("PUT 成功应带 ETag");

            let resp = get_prefs_handler().await;
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(
                etag_revision(&resp),
                Some(put_rev),
                "GET 的 ETag 应与 PUT 回的那个一致（`#1621`）"
            );
            let loaded: UserPrefs = serde_json::from_str(&body_text(resp).await).expect("prefs");
            assert_eq!(loaded.show_turn_context_inject, Some(true));
            assert_eq!(loaded.locale.as_deref(), Some("zh"));
            assert_eq!(loaded.revision, put_rev, "body 里的 revision 与 ETag 同值");

            // 缺省（`None`）不落 `null` 键：写回默认值后 GET 连该字段都没有。
            let resp = put_prefs_handler(HeaderMap::new(), Json(UserPrefs::default())).await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT);
            let resp = get_prefs_handler().await;
            let loaded: UserPrefs = serde_json::from_str(&body_text(resp).await).expect("prefs");
            assert_eq!(loaded.show_turn_context_inject, None);

            // 缺省 prefs 的 `schema_version` 须与 `SCHEMA_VERSION` 一致（`derive(Default)` 曾给出 0）。
            assert_eq!(loaded.schema_version, crate::user_data::SCHEMA_VERSION);
        });
    }

    /// `#1621`：两个写者基于同一份旧快照各写一次 —— 先到的改动不能静默消失。
    ///
    /// 第二个写者用过期 `If-Match` ⇒ **409 `USER_DATA_CONFLICT`** 且不写盘；不带 `If-Match`
    /// （旧 Client）行为不变。
    #[test]
    fn stale_if_match_is_409_and_first_writer_wins() {
        let _g = lock_prefs();
        let _root = user_data_root();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("current-thread runtime");
        rt.block_on(async {
            let base = etag_revision(
                &put_prefs_handler(HeaderMap::new(), Json(UserPrefs::default())).await,
            )
            .expect("seed ETag");

            let first = UserPrefs {
                locale: Some("zh".to_string()),
                ..UserPrefs::default()
            };
            let resp = put_prefs_handler(if_match(&format!("\"{base}\"")), Json(first)).await;
            assert_eq!(
                resp.status(),
                StatusCode::NO_CONTENT,
                "命中 revision 应成功"
            );

            // 第二个写者仍拿着 base ⇒ 409 + 可机读的冲突码。
            let second = UserPrefs {
                locale: Some("en".to_string()),
                ..UserPrefs::default()
            };
            let resp = put_prefs_handler(if_match(&format!("\"{base}\"")), Json(second)).await;
            assert_eq!(resp.status(), StatusCode::CONFLICT);
            let body = body_text(resp).await;
            assert!(
                body.contains("USER_DATA_CONFLICT"),
                "冲突码须可机读（Client 据此重读后重试）：{body}"
            );

            // 冲突**不写盘**：先到者的内容还在。
            let loaded: UserPrefs =
                serde_json::from_str(&body_text(get_prefs_handler().await).await).expect("prefs");
            assert_eq!(loaded.locale.as_deref(), Some("zh"), "冲突不得写盘");
            assert_eq!(loaded.revision, base + 1);

            // 旧 Client（不带 If-Match）⇒ 仍 204，修订号继续 +1。
            let resp = put_prefs_handler(HeaderMap::new(), Json(UserPrefs::default())).await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT);
            assert_eq!(etag_revision(&resp), Some(base + 2));
        });
    }

    /// `If-Match` 只认单个强 ETag：弱 ETag / 列表 / 垃圾串 ⇒ 400 `INVALID_IF_MATCH`。
    #[test]
    fn weak_or_list_if_match_is_400() {
        let _g = lock_prefs();
        let _root = user_data_root();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("current-thread runtime");
        rt.block_on(async {
            for raw in ["W/\"1\"", "\"1\", \"2\"", "abc", "\"\""] {
                let resp = put_prefs_handler(if_match(raw), Json(UserPrefs::default())).await;
                assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "If-Match={raw}");
                let body = body_text(resp).await;
                assert!(body.contains("INVALID_IF_MATCH"), "{raw}: {body}");
            }
            // `*` 与缺省等价：无版本约束，照常写。
            let resp = put_prefs_handler(if_match("*"), Json(UserPrefs::default())).await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        });
    }

    /// `#1689`：`PUT /user-data/llm-overrides` 与 prefs 同一套条件写 —— 持旧 / 不全视图的写者
    /// （body 里 `saved_models: []`）拿过期 `If-Match` 必须 409 且**不写盘**，先到者的
    /// `saved_models` 不丢；`GET` 的 `ETag` 与 body 的 `revision` 同值。
    #[test]
    fn llm_overrides_stale_if_match_is_409_and_saved_models_survive() {
        let _g = lock_prefs();
        let _root = user_data_root();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("current-thread runtime");
        rt.block_on(async {
            let base = etag_revision(
                &put_llm_overrides_handler(HeaderMap::new(), Json(LlmOverridesFile::default()))
                    .await,
            )
            .expect("PUT 成功应带 ETag");

            // 端 A（完整视图）：连 `saved_models` 一起写，带 If-Match。
            let rich: LlmOverridesFile = serde_json::from_value(serde_json::json!({
                "client_llm": { "api_base": "https://api.deepseek.com", "model": "deepseek-flash" },
                "saved_models": [{ "api_base": "https://api.deepseek.com", "model": "gpt-6-luna" }]
            }))
            .expect("llm overrides body");
            let resp =
                put_llm_overrides_handler(if_match(&format!("\"{base}\"")), Json(rich)).await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT);
            let rev = etag_revision(&resp).expect("写后应回 ETag");
            assert_eq!(rev, base + 1);

            // 端 B（旧视图：`saved_models` 为空）仍拿着 base ⇒ 409，且盘上内容不动。
            let resp = put_llm_overrides_handler(
                if_match(&format!("\"{base}\"")),
                Json(LlmOverridesFile::default()),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::CONFLICT);
            let body = body_text(resp).await;
            assert!(
                body.contains("USER_DATA_CONFLICT"),
                "冲突码须可机读（Client 据此重读后重试）：{body}"
            );

            let resp = get_llm_overrides_handler().await;
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(
                etag_revision(&resp),
                Some(rev),
                "GET 的 ETag 应与 PUT 回的那个一致（`#1689`）"
            );
            let loaded: LlmOverridesFile =
                serde_json::from_str(&body_text(resp).await).expect("llm overrides");
            assert_eq!(loaded.revision, rev, "body 里的 revision 与 ETag 同值");
            assert_eq!(
                loaded.saved_models.len(),
                1,
                "过期 If-Match 的写入不得抹掉 saved_models"
            );

            // 旧 Client（不带 If-Match）⇒ 仍 204，修订号继续 +1。
            let resp =
                put_llm_overrides_handler(HeaderMap::new(), Json(LlmOverridesFile::default()))
                    .await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT);
            assert_eq!(etag_revision(&resp), Some(rev + 1));
        });
    }

    /// `#1689`：llm-overrides 复用 prefs 的 `If-Match` 解析 —— 弱 ETag / 垃圾串 ⇒ 400
    /// `INVALID_IF_MATCH`；`*` 与缺省等价（无条件写）。
    #[test]
    fn llm_overrides_bad_if_match_is_400() {
        let _g = lock_prefs();
        let _root = user_data_root();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("current-thread runtime");
        rt.block_on(async {
            for raw in ["W/\"1\"", "abc"] {
                let resp =
                    put_llm_overrides_handler(if_match(raw), Json(LlmOverridesFile::default()))
                        .await;
                assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "If-Match={raw}");
                let body = body_text(resp).await;
                assert!(body.contains("INVALID_IF_MATCH"), "{raw}: {body}");
            }
            let resp =
                put_llm_overrides_handler(if_match("*"), Json(LlmOverridesFile::default())).await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT, "`*` = 无条件写");
        });
    }
}
