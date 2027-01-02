//! [Model Context Protocol](https://modelcontextprotocol.io/)：**客户端**（stdio 子进程 / Streamable HTTP）与可选 **服务端**（`mcp serve`，stdio / TCP）。
//!
//! - **客户端**：同一进程内按服务器 id + 指纹 **复用**连接，将远端 `tools/list` 合并进 OpenAI 兼容工具表，经 `tools/call` 执行。
//! - **服务端**（[`server`]）：支持 stdio 与 TCP 两种传输模式，将 CrabMate 内置 `tools::run_tool` 暴露给外部 MCP 客户端；**无传输层鉴权**，与 `run_command` / 工作区策略一致。
//!
//! **安全**：`command` 由 user-data 显式指定，等效于允许启动任意子进程；`url` 仅允许 HTTPS 或 loopback HTTP（见 `validate_mcp_remote_url`）。仅应在信任的配置源下启用。输出与错误信息经截断，避免过大响应撑爆上下文。

pub mod server;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::LazyLock;
use std::time::Duration;

use tokio::sync::Mutex as TokioMutex;

use http::{HeaderName, HeaderValue};
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, ClientCapabilities, ClientConfig, ContentBlock,
    ResourceContents,
};
use rmcp::service::{PeerRequestOptions, RequestHandle, RunningService, ServiceError};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{ConfigureCommandExt, StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::cm_types::McpRemoteToolSummary;
use crate::cm_types::{FunctionDef, Tool};

use crate::mcp::resolve::{ResolvedMcpConfig, ResolvedMcpServer, validate_mcp_remote_url};
use crate::mcp::turn_handle::{McpTurnHandle, McpTurnSessions};

pub use crate::cm_kernel::MCP_PROXY_PREFIX;

/// 单轮持有的 MCP 客户端（`rmcp` 在 Drop 时会清理子进程 / HTTP 会话）。
pub type McpClientSession = RunningService<RoleClient, ClientConfig>;

pub fn mcp_tool_openai_name(server_slug: &str, tool_name: &str) -> String {
    format!("{MCP_PROXY_PREFIX}{server_slug}__{tool_name}")
}

/// 解析 `mcp__{slug}__{remote}`；`slug` 与 `remote` 均非空时返回。
pub fn parse_mcp_openai_tool_name(openai_name: &str) -> Option<(String, String)> {
    if !openai_name.starts_with(MCP_PROXY_PREFIX) {
        return None;
    }
    let rest = openai_name.strip_prefix(MCP_PROXY_PREFIX)?;
    let (slug, remote) = rest.split_once("__")?;
    if slug.is_empty() || remote.is_empty() {
        return None;
    }
    Some((slug.to_string(), remote.to_string()))
}

fn new_client_config() -> ClientConfig {
    ClientConfig::new(
        ClientCapabilities::default(),
        rmcp::model::Implementation::new("crabmate", env!("CARGO_PKG_VERSION")),
    )
}

/// 连接 MCP server（stdio，legacy 整行命令）。失败时返回 `Err`；调用方可降级为不启用 MCP。
/// **保留但当前无 crate 内调用者**（S4-P1b，见 #1300）：并入 `crate::mcp` 后该模块仍为
/// `pub(crate)`，原先靠 `cm_internal::mcp` 的 `#[doc(hidden)]` 可达性免于 `dead_code` 的
/// 接入点就此暴露。它是 MCP stdio 客户端入口，接线或删除应另立 Issue。
#[allow(dead_code)]
pub async fn connect_stdio_client(cmdline: &str) -> Result<McpClientSession, String> {
    let server = ResolvedMcpServer {
        id: String::new(),
        name: String::new(),
        slug: String::new(),
        command: cmdline.to_string(),
        args: Vec::new(),
        env: std::collections::BTreeMap::new(),
        cwd: None,
        url: None,
        headers: std::collections::BTreeMap::new(),
        enabled: true,
    };
    connect_stdio_client_launch(&server.stdio_launch()?).await
}

/// 按结构化 / legacy 规格连接 MCP stdio 子进程。
pub async fn connect_stdio_client_launch(
    launch: &crate::mcp::resolve::McpStdioLaunch,
) -> Result<McpClientSession, String> {
    if launch.program.trim().is_empty() {
        return Err("MCP command 为空或仅空白".to_string());
    }
    let program = launch.program.clone();
    let args = launch.args.clone();
    let env = launch.env.clone();
    let cwd = launch.cwd.clone();

    let transport = TokioChildProcess::new(Command::new(&program).configure(move |c| {
        c.args(&args);
        for (k, v) in &env {
            c.env(k, v);
        }
        if let Some(dir) = &cwd {
            c.current_dir(dir);
        }
        c.kill_on_drop(true);
    }))
    .map_err(|e| format!("启动 MCP 子进程失败: {e}"))?;

    let client = new_client_config()
        .serve(transport)
        .await
        .map_err(|e| format!("MCP 握手失败: {e}"))?;

    Ok(client)
}

fn apply_mcp_http_headers(
    mut config: StreamableHttpClientTransportConfig,
    headers: &std::collections::BTreeMap<String, String>,
) -> Result<StreamableHttpClientTransportConfig, String> {
    let mut custom = HashMap::new();
    for (k, v) in headers {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        if key.eq_ignore_ascii_case("authorization") {
            let token = v
                .trim()
                .strip_prefix("Bearer ")
                .or_else(|| v.trim().strip_prefix("bearer "))
                .unwrap_or(v.trim());
            if !token.is_empty() {
                config = config.auth_header(token.to_string());
            }
            continue;
        }
        let name = HeaderName::from_bytes(key.as_bytes())
            .map_err(|e| format!("非法 header 名「{key}」: {e}"))?;
        let value =
            HeaderValue::from_str(v).map_err(|e| format!("非法 header 值「{key}」: {e}"))?;
        custom.insert(name, value);
    }
    if !custom.is_empty() {
        config = config.custom_headers(custom);
    }
    Ok(config)
}

/// 经 Streamable HTTP 连接远程 MCP。
pub async fn connect_streamable_http_client(
    url: &str,
    headers: &std::collections::BTreeMap<String, String>,
) -> Result<McpClientSession, String> {
    validate_mcp_remote_url(url)?;
    let config = StreamableHttpClientTransportConfig::with_uri(url.trim().to_string());
    let config = apply_mcp_http_headers(config, headers)?;
    let transport = StreamableHttpClientTransport::from_config(config);
    let client = new_client_config()
        .serve(transport)
        .await
        .map_err(|e| format!("远程 MCP 握手失败: {e}"))?;
    Ok(client)
}

fn json_schema_to_parameters(schema: &serde_json::Map<String, Value>) -> Value {
    crate::mcp::sanitize_mcp_json_schema(schema)
}

/// 将 MCP 工具转为 OpenAI `Tool` 列表（名称带 `mcp__` 前缀以免与内建工具冲突）。
pub fn mcp_tools_as_openai(server_slug: &str, mcp_tools: &[rmcp::model::Tool]) -> Vec<Tool> {
    let mut out = Vec::with_capacity(mcp_tools.len());
    for t in mcp_tools {
        let name = mcp_tool_openai_name(server_slug, t.name.as_ref());
        let desc = t
            .description
            .as_ref()
            .map(|c| c.to_string())
            .unwrap_or_else(|| format!("MCP 工具 `{}`（服务器 `{}`）", t.name, server_slug));
        let params = json_schema_to_parameters(t.input_schema.as_ref());
        out.push(Tool {
            typ: "function".to_string(),
            function: FunctionDef {
                name,
                description: desc,
                parameters: params,
            },
        });
    }
    out
}

fn remote_tool_summaries(mcp_tools: &[rmcp::model::Tool]) -> Vec<McpRemoteToolSummary> {
    mcp_tools
        .iter()
        .map(|t| McpRemoteToolSummary {
            name: t.name.to_string(),
            description: t.description.as_ref().map(|c| c.to_string()),
        })
        .collect()
}

/// 合并内建工具与 MCP 工具（MCP 名冲突时跳过并打日志）。
pub fn merge_tool_lists(base: Vec<Tool>, extra: Vec<Tool>) -> Vec<Tool> {
    use std::collections::HashSet;
    // `extra`（MCP / 动态工具）的顺序取决于服务端返回顺序与目录遍历，均无稳定保证。
    // 这里**只排 extra、不动 base**：内建工具表在 Web 是进程级建一次的，保持原序可避免
    // 工具表 golden 漂移；extra 排序已足够让整张表可复现（#1475，前缀缓存要求逐字节一致）。
    let mut extra = extra;
    extra.sort_by(|a, b| a.function.name.cmp(&b.function.name));
    let mut seen: HashSet<String> = base.iter().map(|t| t.function.name.clone()).collect();
    let mut merged = base;
    for t in extra {
        if seen.contains(&t.function.name) {
            log::warn!(
                target: "crabmate",
                "MCP 工具名与已有工具冲突，已跳过: {}",
                t.function.name
            );
            continue;
        }
        seen.insert(t.function.name.clone());
        merged.push(t);
    }
    merged
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let n = s.chars().count();
    if n <= max_chars {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(max_chars).collect();
        format!("{prefix}…（已截断，共 {n} 字符）")
    }
}

fn format_call_tool_result(
    r: rmcp::model::CallToolResult,
    max_chars: usize,
    workspace_root: Option<&Path>,
) -> Result<String, String> {
    if r.is_error == Some(true) {
        let body = content_to_text(&r.content, workspace_root);
        return Err(if body.is_empty() {
            "MCP 工具返回 is_error".to_string()
        } else {
            truncate_str(&body, max_chars)
        });
    }
    let mut parts = Vec::new();
    let text = content_to_text(&r.content, workspace_root);
    if !text.is_empty() {
        parts.push(text);
    }
    if let Some(sc) = r.structured_content {
        let s = serde_json::to_string_pretty(&sc).unwrap_or_else(|_| sc.to_string());
        if !s.is_empty() && s != "null" {
            parts.push(s);
        }
    }
    let joined = parts.join("\n\n");
    if joined.is_empty() {
        Ok("(MCP 工具无文本内容)".to_string())
    } else {
        Ok(truncate_str(&joined, max_chars))
    }
}

/// `ContentBlock::Image` → 落盘工作区并给出 **`@相对路径`**：出站由
/// `cm_llm::outbound_workspace_images` 那条「`@路径` → 合成 `user` 图片消息」的通道打成
/// `image_url`（`#1683`）。没有工作区 / 落盘失败 ⇒ 占位文本（原因写清，不吞错）。
fn image_block_note(workspace_root: Option<&Path>, mime_type: &str, data: &str) -> String {
    let Some(root) = workspace_root else {
        return "[图像内容已省略：未设置工作区]".to_string();
    };
    match super::mcp_images::persist_mcp_image(root, mime_type, data) {
        Ok(rel) => format!("@{rel}"),
        Err(why) => format!("[图像内容已省略：{why}]"),
    }
}

fn content_to_text(contents: &[ContentBlock], workspace_root: Option<&Path>) -> String {
    let mut buf = String::new();
    for c in contents {
        let piece = match c {
            ContentBlock::Text(t) => t.text.clone(),
            ContentBlock::Resource(r) => match &r.resource {
                ResourceContents::TextResourceContents { text, .. } => text.clone(),
                _ => "[嵌入资源（非文本）已省略]".to_string(),
            },
            ContentBlock::Image(img) => image_block_note(workspace_root, &img.mime_type, &img.data),
            ContentBlock::Audio(_) => "[音频内容已省略]".to_string(),
            ContentBlock::ResourceLink(_) => "[资源链接已省略]".to_string(),
            _ => "[未知内容块已省略]".to_string(),
        };
        if !buf.is_empty() && !piece.is_empty() {
            buf.push('\n');
        }
        buf.push_str(&piece);
    }
    buf
}

/// 执行 MCP `tools/call`（须在 async 上下文中持有 `session` 锁）。
///
/// `workspace_root` 给 `ContentBlock::Image` 的落盘用（`#1683`：落 `agent_space/mcp_images/` 后
/// 把 `@相对路径` 写进结果文本，出站再由视觉通道打成 `image_url`）；`None` ⇒ 图像块压成占位文本。
pub async fn call_mcp_tool(
    session: &McpClientSession,
    remote_name: &str,
    arguments_json: &str,
    timeout: Duration,
    max_out_chars: usize,
    workspace_root: Option<&Path>,
) -> String {
    let args_map: serde_json::Map<String, Value> = match serde_json::from_str(arguments_json) {
        Ok(Value::Object(m)) => m,
        Ok(Value::Null) => serde_json::Map::new(),
        Ok(_) => {
            return "错误：MCP 工具参数须为 JSON 对象".to_string();
        }
        Err(e) => {
            return format!("错误：无法解析工具参数 JSON: {e}");
        }
    };

    let params =
        CallToolRequestParams::new(Cow::Owned(remote_name.to_string())).with_arguments(args_map);

    let mut peer_opts = PeerRequestOptions::default();
    peer_opts.timeout = Some(timeout);
    let req: RequestHandle<RoleClient> = match session
        .send_cancellable_request(CallToolRequest::new(params).into(), peer_opts)
        .await
    {
        Ok(h) => h,
        Err(e) => {
            return format!("错误：MCP 请求发送失败: {e}");
        }
    };

    let resp = match req.await_response().await {
        Ok(r) => r,
        Err(ServiceError::Timeout { .. }) => {
            return format!("错误：MCP 工具调用超时（{:?}）", timeout);
        }
        Err(e) => {
            return format!("错误：MCP 工具调用失败: {e}");
        }
    };

    match resp {
        rmcp::model::ServerResult::CallToolResult(r) => {
            match format_call_tool_result(r, max_out_chars, workspace_root) {
                Ok(s) => s,
                Err(s) => format!("错误：{s}"),
            }
        }
        _ => "错误：MCP 返回了非 CallToolResult".to_string(),
    }
}

struct McpServerCacheEntry {
    fingerprint: String,
    slug: String,
    session: Arc<Mutex<McpClientSession>>,
    mcp_tools: Vec<Tool>,
    remote_tools: Vec<McpRemoteToolSummary>,
    last_error: Option<String>,
}

impl Clone for McpServerCacheEntry {
    fn clone(&self) -> Self {
        Self {
            fingerprint: self.fingerprint.clone(),
            slug: self.slug.clone(),
            session: Arc::clone(&self.session),
            mcp_tools: self.mcp_tools.clone(),
            remote_tools: self.remote_tools.clone(),
            last_error: self.last_error.clone(),
        }
    }
}

fn server_fingerprint(server: &ResolvedMcpServer) -> String {
    let env_part = server
        .env
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");
    let headers_part = server
        .headers
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "v4\0{}\0{}\0{}\0{}\0{}\0{}\0{}",
        server.id,
        server.command.trim(),
        server.args.join("\0"),
        env_part,
        server.cwd.as_deref().unwrap_or("").trim(),
        server.url.as_deref().unwrap_or("").trim(),
        headers_part,
    )
}

static MCP_MULTI_CACHE: LazyLock<TokioMutex<HashMap<String, McpServerCacheEntry>>> =
    LazyLock::new(|| TokioMutex::new(HashMap::new()));

/// 连接失败时保留的最近错误（成功连接后清除），供 status API 展示。
static MCP_LAST_ERRORS: LazyLock<TokioMutex<HashMap<String, String>>> =
    LazyLock::new(|| TokioMutex::new(HashMap::new()));

/// 丢弃进程内 MCP 连接缓存（user-data 变更或配置热重载后调用）。
pub async fn clear_mcp_process_cache() {
    let mut guard = MCP_MULTI_CACHE.lock().await;
    guard.clear();
    let mut errs = MCP_LAST_ERRORS.lock().await;
    errs.clear();
}

fn launch_for_log(server: &ResolvedMcpServer) -> String {
    if server.has_remote_url() {
        let url = server.url.as_deref().unwrap_or("").trim();
        let host = url
            .split("://")
            .nth(1)
            .unwrap_or(url)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("");
        let hdr = if server.headers.is_empty() {
            String::new()
        } else {
            format!(" headers={}", server.headers.len())
        };
        return format!("url=https?://{host}/…{hdr}");
    }
    let Ok(launch) = server.stdio_launch() else {
        return crate::cm_tools::redact::mcp_command_line_for_log(server.command.trim());
    };
    let mut parts = vec![launch.program];
    parts.extend(launch.args);
    let mut s = parts.join(" ");
    if !launch.env.is_empty() {
        let env_preview: Vec<String> = launch.env.keys().map(|k| format!("{k}=…")).collect();
        s.push_str(" env=[");
        s.push_str(&env_preview.join(","));
        s.push(']');
    }
    if let Some(dir) = &launch.cwd {
        s.push_str(" cwd=");
        s.push_str(&dir.display().to_string());
    }
    crate::cm_tools::redact::mcp_command_line_for_log(&s)
}

async fn open_server_fresh(server: &ResolvedMcpServer) -> Result<McpServerCacheEntry, String> {
    if let Some(err) = server.config_error() {
        return Err(err.to_string());
    }
    log::info!(
        target: "crabmate",
        "MCP 启动 id={} slug={} launch={}",
        server.id,
        server.slug,
        launch_for_log(server),
    );
    let client = if server.has_remote_url() {
        let url = server.url.as_deref().unwrap_or("").trim();
        connect_streamable_http_client(url, &server.headers).await?
    } else {
        let launch = server.stdio_launch()?;
        connect_stdio_client_launch(&launch).await?
    };
    let list = client
        .list_all_tools()
        .await
        .map_err(|e| format!("tools/list 失败: {e}"))?;
    if list.is_empty() {
        return Err("tools/list 为空".to_string());
    }
    let extra = mcp_tools_as_openai(&server.slug, &list);
    log::info!(
        target: "crabmate",
        "MCP 已连接 id={} slug={} tools={}",
        server.id,
        server.slug,
        list.len()
    );
    Ok(McpServerCacheEntry {
        fingerprint: server_fingerprint(server),
        slug: server.slug.clone(),
        session: Arc::new(Mutex::new(client)),
        mcp_tools: extra,
        remote_tools: remote_tool_summaries(&list),
        last_error: None,
    })
}

async fn get_or_open_cached(server: &ResolvedMcpServer) -> Result<McpServerCacheEntry, String> {
    let fp = server_fingerprint(server);
    {
        let guard = MCP_MULTI_CACHE.lock().await;
        if let Some(cached) = guard.get(&server.id)
            && cached.fingerprint == fp
        {
            return Ok(McpServerCacheEntry {
                fingerprint: cached.fingerprint.clone(),
                slug: cached.slug.clone(),
                session: Arc::clone(&cached.session),
                mcp_tools: cached.mcp_tools.clone(),
                remote_tools: cached.remote_tools.clone(),
                last_error: cached.last_error.clone(),
            });
        }
    }
    match open_server_fresh(server).await {
        Ok(entry) => {
            {
                let mut errs = MCP_LAST_ERRORS.lock().await;
                errs.remove(&server.id);
            }
            let mut guard = MCP_MULTI_CACHE.lock().await;
            guard.insert(server.id.clone(), entry.clone());
            Ok(entry)
        }
        Err(e) => {
            {
                let mut errs = MCP_LAST_ERRORS.lock().await;
                errs.insert(server.id.clone(), e.clone());
            }
            let mut guard = MCP_MULTI_CACHE.lock().await;
            guard.remove(&server.id);
            Err(e)
        }
    }
}

/// 单服务器连接跳过信息（本轮打开失败）。
#[derive(Debug, Clone)]
pub struct McpServerSkipInfo {
    pub id: String,
    pub name: String,
    pub error: String,
}

/// `try_open_turn_handle` 结果：可能部分服务器失败但仍有可用会话。
#[derive(Default)]
pub struct McpTurnOpenResult {
    pub handle: Option<McpTurnHandle>,
    pub tools: Vec<Tool>,
    pub skipped: Vec<McpServerSkipInfo>,
}

impl McpTurnOpenResult {
    pub fn empty() -> Self {
        Self::default()
    }

    /// **保留但当前无 crate 内调用者**（S4-P1b，见 #1300）：便利方法，原先靠
    /// `cm_internal::mcp` 的 `#[doc(hidden)]` 可达性免于 `dead_code`。
    #[allow(dead_code)]
    pub fn into_option_pair(self) -> Option<(McpTurnHandle, Vec<Tool>)> {
        self.handle.map(|h| (h, self.tools))
    }
}

/// 打开多 server 会话并拉取合并工具列表；失败的服务器记入 `skipped` 并写 `last_error`。
pub async fn try_open_turn_handle(resolved: &ResolvedMcpConfig) -> McpTurnOpenResult {
    if !resolved.global_enabled {
        return McpTurnOpenResult::empty();
    }
    let enabled: Vec<&ResolvedMcpServer> = resolved.enabled_servers().collect();
    if enabled.is_empty() {
        return McpTurnOpenResult::empty();
    }
    let mut sessions = HashMap::new();
    let mut all_tools = Vec::new();
    let mut skipped = Vec::new();
    for srv in enabled {
        match get_or_open_cached(srv).await {
            Ok(entry) => {
                sessions.insert(entry.slug.clone(), Arc::clone(&entry.session));
                all_tools.extend(entry.mcp_tools);
            }
            Err(e) => {
                log::warn!(
                    target: "crabmate",
                    "MCP 服务器跳过 id={} name={}: {}",
                    srv.id,
                    srv.name,
                    e
                );
                skipped.push(McpServerSkipInfo {
                    id: srv.id.clone(),
                    name: srv.name.clone(),
                    error: e,
                });
            }
        }
    }
    if sessions.is_empty() {
        return McpTurnOpenResult {
            handle: None,
            tools: Vec::new(),
            skipped,
        };
    }
    McpTurnOpenResult {
        handle: Some(Arc::new(McpTurnSessions::new(
            resolved.tool_timeout_secs.max(1),
            sessions,
        ))),
        tools: all_tools,
        skipped,
    }
}

/// 运维用：单 server 缓存状态（不发起新连接）。
#[derive(Debug, Clone)]
pub struct McpServerRuntimeStatus {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub enabled: bool,
    pub connected: bool,
    /// `stdio` | `remote` | `none`
    pub transport: String,
    pub openai_tool_names: Vec<String>,
    pub remote_tools: Vec<McpRemoteToolSummary>,
    pub last_error: Option<String>,
    /// 稳定英文 kind：配置矛盾由 [`ResolvedMcpServer::config_error`] 直接给出，
    /// 其余外部错误见 `classify_mcp_connect_error`；无错误时为 `None`。
    pub last_error_kind: Option<String>,
}

/// 错误归因：服务器自身配置矛盾由**形状**判定，外部错误才走文案规则表。
fn classify_server_error(server: &ResolvedMcpServer, err: &str) -> String {
    if server.config_error().is_some() {
        return crate::mcp::resolve::McpConfigError::KIND.to_string();
    }
    crate::mcp::resolve::classify_mcp_connect_error(err).to_string()
}

fn runtime_status_connected(
    server: &ResolvedMcpServer,
    entry: &McpServerCacheEntry,
) -> McpServerRuntimeStatus {
    McpServerRuntimeStatus {
        id: server.id.clone(),
        name: server.name.clone(),
        slug: entry.slug.clone(),
        enabled: server.enabled,
        connected: true,
        transport: server.transport_label().to_string(),
        openai_tool_names: entry
            .mcp_tools
            .iter()
            .map(|t| t.function.name.clone())
            .collect(),
        remote_tools: entry.remote_tools.clone(),
        last_error: entry.last_error.clone(),
        last_error_kind: entry
            .last_error
            .as_deref()
            .map(|e| classify_server_error(server, e)),
    }
}

fn runtime_status_disconnected(
    server: &ResolvedMcpServer,
    last_error: Option<String>,
) -> McpServerRuntimeStatus {
    let last_error_kind = last_error
        .as_deref()
        .map(|e| classify_server_error(server, e));
    McpServerRuntimeStatus {
        id: server.id.clone(),
        name: server.name.clone(),
        slug: server.slug.clone(),
        enabled: server.enabled,
        connected: false,
        transport: server.transport_label().to_string(),
        openai_tool_names: Vec::new(),
        remote_tools: Vec::new(),
        last_error,
        last_error_kind,
    }
}

pub async fn mcp_servers_runtime_status(
    resolved: &ResolvedMcpConfig,
) -> Vec<McpServerRuntimeStatus> {
    let guard = MCP_MULTI_CACHE.lock().await;
    let errs = MCP_LAST_ERRORS.lock().await;
    resolved
        .servers
        .iter()
        .map(|srv| {
            let fp = server_fingerprint(srv);
            if let Some(cached) = guard.get(&srv.id)
                && cached.fingerprint == fp
            {
                return runtime_status_connected(srv, cached);
            }
            runtime_status_disconnected(srv, errs.get(&srv.id).cloned())
        })
        .collect()
}

/// 探测单条 server（刷新缓存）；返回运行时状态。
pub async fn probe_mcp_server(server: &ResolvedMcpServer) -> McpServerRuntimeStatus {
    match get_or_open_cached(server).await {
        Ok(entry) => runtime_status_connected(server, &entry),
        Err(e) => runtime_status_disconnected(server, Some(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn parse_openai_tool_name_roundtrip() {
        let slug = "filesystem";
        let remote = "read_file";
        let openai = mcp_tool_openai_name(slug, remote);
        assert_eq!(
            parse_mcp_openai_tool_name(&openai),
            Some((slug.to_string(), remote.to_string()))
        );
    }

    #[test]
    fn split_sh_c_mcp_json_import_cmdline() {
        let line = "sh -c 'cd /tmp/ws && export RUST_LOG=warn; /bin/mcp-server mcp serve --profile summary'";
        let parts = crate::cmd_mate::split_command_line(line);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "sh");
        assert_eq!(parts[1], "-c");
        assert!(parts[2].contains("mcp-server"));
        assert!(parts[2].contains("cd /tmp/ws"));
    }

    #[test]
    fn fingerprint_includes_structured_fields() {
        let mut env = std::collections::BTreeMap::new();
        env.insert("A".into(), "1".into());
        let a = ResolvedMcpServer {
            id: "id".into(),
            name: "n".into(),
            slug: "s".into(),
            command: "bin".into(),
            args: vec!["x".into()],
            env: env.clone(),
            cwd: Some("/tmp".into()),
            url: None,
            headers: std::collections::BTreeMap::new(),
            enabled: true,
        };
        let mut b = a.clone();
        b.args = vec!["y".into()];
        assert_ne!(server_fingerprint(&a), server_fingerprint(&b));
    }

    fn image_block(bytes: &[u8], mime: &str) -> ContentBlock {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        ContentBlock::Image(rmcp::model::ImageContent::new(b64, mime))
    }

    /// `#1683`：MCP 的 `ContentBlock::Image` 落盘工作区并把 `@相对路径` 写进结果文本
    /// （出站由 `#1684` 那条合成 `user` 图片消息打成 `image_url`）。
    #[test]
    fn image_content_block_lands_in_workspace_and_yields_at_path() {
        let ws = tempfile::tempdir().expect("tmp");
        let blocks = vec![
            ContentBlock::Text(rmcp::model::TextContent::new("截图如下")),
            image_block(b"fake-png-bytes", "image/png"),
        ];
        let text = content_to_text(&blocks, Some(ws.path()));
        assert!(text.contains("截图如下"), "{text}");
        let rel = text
            .lines()
            .find_map(|l| l.strip_prefix('@'))
            .unwrap_or_else(|| panic!("图像块应给出 `@路径` 行：{text}"));
        assert!(rel.starts_with("agent_space/mcp_images/"), "{rel}");
        assert!(ws.path().join(rel).is_file(), "落盘文件须真的存在：{rel}");
        assert!(!text.contains("已省略"), "落盘成功不该再有占位文案：{text}");
    }

    /// 没有工作区（Web 未选目录 / CLI 未设 `--workspace`）⇒ 占位文本说明原因，不报错。
    #[test]
    fn image_content_block_without_workspace_falls_back_to_placeholder() {
        let blocks = vec![image_block(b"fake-png-bytes", "image/png")];
        let text = content_to_text(&blocks, None);
        assert!(text.contains("未设置工作区"), "{text}");
        assert!(!text.contains('@'), "没有工作区就不该给路径：{text}");
    }

    /// 落盘失败（这里是不支持的图片类型）⇒ 占位文本带原因，不让整个 MCP 结果变成错误。
    #[test]
    fn image_content_block_persist_failure_keeps_reason_in_placeholder() {
        let ws = tempfile::tempdir().expect("tmp");
        let blocks = vec![image_block(b"<svg/>", "image/svg+xml")];
        let text = content_to_text(&blocks, Some(ws.path()));
        assert!(text.contains("已省略"), "{text}");
        assert!(text.contains("不支持的图片类型"), "{text}");
    }

    /// 音频块仍是占位文本（不落盘、不进视觉通路）。
    #[test]
    fn audio_content_block_keeps_its_own_placeholder() {
        let blocks = vec![ContentBlock::Audio(rmcp::model::AudioContent::new(
            "AAAA",
            "audio/wav",
        ))];
        assert_eq!(content_to_text(&blocks, None), "[音频内容已省略]");
    }
}
