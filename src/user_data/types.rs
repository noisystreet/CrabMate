//! `~/.local/share/crabmate` JSON 契约（与 `docs/design/user_data_dir.md` 对齐）。

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cm_types::McpRemoteToolSummary;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserDataMeta {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrated_from: Vec<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserPrefs {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// 写版本（乐观锁，`#1621`）：`PUT /user-data/prefs` 的 **`If-Match: "<n>"`** 比的就是它。
    ///
    /// 每次成功写 +1（文件缺失 / 旧文件读成 0）。**旧 Client 不带 `If-Match` ⇒ 行为不变**，
    /// 但这个字段仍会随 `GET` body 回来，且 `ETag` 响应头与它同值。
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_workspace_root: Option<String>,
    /// 最近打开的工作区根（新在前；与 `last_workspace_root` 同步为首项）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_workspace_roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_panel_view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_layout_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_panel_expanded: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_rail_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ui_font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_chat_font: Option<String>,
    /// 聊天气泡与输入框正文字号（px）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_chat_font_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide_editor_font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide_editor_font_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide_editor_line_numbers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide_editor_word_wrap: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide_editor_tab_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg_decor: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_bar_visible: Option<bool>,
    /// 聊天主列是否展示本轮 `timeline_log` 的 `context_inject` / `context_trim` 旁注；缺省（`None`）视为关。
    ///
    /// 纯壳层呈现开关，服务端不参与判定；放在 prefs 里只是为了让开关跨端 / 刷新存活。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_turn_context_inject: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cm_role: Option<String>,
    /// 上次选用的会话工作模式（`ask` / `plan` / `act`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_readonly_tool_ttl_cache: Option<bool>,
}

/// 手写而非 `derive(Default)`：derive 会把 `schema_version` 给成 `0`，
/// 与 serde 缺键时的 `default_schema_version()`（`SCHEMA_VERSION`）不一致——
/// 空 `prefs.json` 经 `GET /user-data/prefs` 会回 `{"schema_version":0}`，让按 `SCHEMA_VERSION` 校验的客户端误判。
impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            last_workspace_root: None,
            recent_workspace_roots: Vec::new(),
            locale: None,
            theme: None,
            side_panel_view: None,
            side_width: None,
            editor_layout_mode: None,
            timeline_panel_expanded: None,
            sidebar_rail_collapsed: None,
            session_ui_font: None,
            session_chat_font: None,
            session_chat_font_size: None,
            ide_editor_font: None,
            ide_editor_font_size: None,
            ide_editor_line_numbers: None,
            ide_editor_word_wrap: None,
            ide_editor_tab_size: None,
            bg_decor: None,
            status_bar_visible: None,
            show_turn_context_inject: None,
            cm_role: None,
            session_mode: None,
            disable_readonly_tool_ttl_cache: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmEndpointOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_context_tokens: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_thinking_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmOverridesFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// 写版本（乐观锁，`#1689`）：`PUT /user-data/llm-overrides` 的 **`If-Match: "<n>"`** 比的就是它。
    ///
    /// 每次成功写 +1（文件缺失 / 旧文件读成 0）；`GET` body 与 `ETag` 响应头同值。
    /// 没有它时，持旧 / 不全视图的写者一次整份 PUT 就能抹掉别人的字段（如只由别的端维护的
    /// `saved_models`）且不留痕迹；口径与 `UserPrefs` / `WebSessionsFile` 的 `#1621` 一致。
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub client_llm: LlmEndpointOverride,
    #[serde(default)]
    pub executor_llm: LlmEndpointOverride,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_models: Vec<Value>,
}

/// `~/.local/share/crabmate/tool_overrides.json`：进程级工具启停覆写（`name -> enabled`）。
///
/// 覆写整段替换 `tool_registry_disabled_tools` 的语义：`false` 入禁用集、`true` 从禁用集移除。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ToolOverridesFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WebSessionsFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// 写版本（乐观锁，`#1621`）：`PUT .../sessions` 的 **`If-Match: "<n>"`** 比的就是它。
    ///
    /// 每次成功写 +1（旧文件读成 0）；`GET` body 与 `ETag` 响应头同值。**不改 `sessions` 行形状**。
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    #[schemars(schema_with = "crate::cm_api_contract::sessions::session_rows_schema")]
    pub sessions: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<String>,
}

impl Default for WebSessionsFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            sessions: Value::Array(vec![]),
            active_session_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceManifest {
    pub workspace_root: String,
    #[serde(default)]
    pub normalized: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceListEntry {
    pub hash: String,
    pub workspace_root: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct SecretSlotStatus {
    pub set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
}

/// Web 侧密钥槽脱敏状态。模型密钥槽（`client_llm` / `executor_llm`）已退役：
/// 权威在本机 Client 请求体，服务端不再持有。
#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct SecretsStatusResponse {
    pub web_api_bearer: SecretSlotStatus,
}

/// `PUT /user-data/secrets/web-api-bearer` 请求体（`api_key` 为 `token` 的别名）。
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SecretWriteBody {
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
}

/// `mcp_servers.json` 单条 MCP 服务器（用户数据目录，非 TOML）。
/// stdio（`command`）或远程 Streamable HTTP（`url`）；二者勿同时用于同一条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerEntry {
    pub id: String,
    pub name: String,
    pub slug: String,
    /// 可执行文件，或 legacy 整行命令（`args`/`env`/`cwd` 皆空时按词法拆分启动）。
    #[serde(default)]
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Streamable HTTP MCP 端点（与非空 `command` 互斥）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// 远程请求头（如 `Authorization`）；GET 公开体仅暴露 `has_headers`。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    pub enabled: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl McpServerEntry {
    pub fn has_stdio(&self) -> bool {
        !self.command.trim().is_empty()
    }

    pub fn has_remote_url(&self) -> bool {
        self.url.as_ref().is_some_and(|u| !u.trim().is_empty())
    }
}

/// Web `GET /user-data/mcp-servers`：不返回启动命令/URL/头明文（仅 `has_*` 标志）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct McpServerEntryPublic {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub enabled: bool,
    pub has_command: bool,
    #[serde(default)]
    pub has_args: bool,
    #[serde(default)]
    pub has_env: bool,
    #[serde(default)]
    pub has_cwd: bool,
    #[serde(default)]
    pub has_url: bool,
    #[serde(default)]
    pub has_headers: bool,
    /// 本机系统钥匙串中 `mcp_bearer_{id}` 是否已设置（不回传明文）。
    #[serde(default)]
    pub has_bearer: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Web `GET /user-data/mcp-servers` 响应体（字段全部必出，不按输入缺省处理）。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct McpServersFilePublic {
    pub schema_version: u32,
    pub global_enabled: bool,
    pub tool_timeout_secs: u64,
    pub servers: Vec<McpServerEntryPublic>,
}

impl McpServersFilePublic {
    /// 构造公开体；`has_bearer` 由调用方按 server id 查询 secrets。
    pub fn from_file_with_bearer<F>(file: &McpServersFile, mut bearer_set: F) -> Self
    where
        F: FnMut(&str) -> bool,
    {
        Self {
            schema_version: file.schema_version,
            global_enabled: file.global_enabled,
            tool_timeout_secs: file.tool_timeout_secs,
            servers: file
                .servers
                .iter()
                .map(|s| McpServerEntryPublic {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    slug: s.slug.clone(),
                    enabled: s.enabled,
                    has_command: s.has_stdio(),
                    has_args: !s.args.is_empty(),
                    has_env: !s.env.is_empty(),
                    has_cwd: s.cwd.as_ref().is_some_and(|c| !c.trim().is_empty()),
                    has_url: s.has_remote_url(),
                    has_headers: !s.headers.is_empty(),
                    has_bearer: bearer_set(&s.id),
                    created_at_ms: s.created_at_ms,
                    updated_at_ms: s.updated_at_ms,
                })
                .collect(),
        }
    }
}

impl From<&McpServersFile> for McpServersFilePublic {
    fn from(file: &McpServersFile) -> Self {
        Self::from_file_with_bearer(file, |_| false)
    }
}

/// `POST /user-data/mcp-servers/import` 响应。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct McpServersImportResponse {
    pub file: McpServersFilePublic,
    pub imported_count: usize,
    pub warnings: Vec<String>,
    pub skipped_remote: Vec<String>,
}

/// `~/.local/share/crabmate/mcp_servers.json`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServersFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_mcp_global_enabled")]
    pub global_enabled: bool,
    #[serde(default = "default_mcp_tool_timeout_secs")]
    pub tool_timeout_secs: u64,
    #[serde(default)]
    pub servers: Vec<McpServerEntry>,
}

fn default_mcp_global_enabled() -> bool {
    true
}

fn default_mcp_tool_timeout_secs() -> u64 {
    60
}

impl Default for McpServersFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            global_enabled: default_mcp_global_enabled(),
            tool_timeout_secs: default_mcp_tool_timeout_secs(),
            servers: Vec::new(),
        }
    }
}

/// MCP 传输方式词汇（`stdio` / `remote` / `none`）。
fn mcp_transport_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "string",
        "enum": ["stdio", "remote", "none"]
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct McpServerStatusEntry {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub enabled: bool,
    pub connected: bool,
    /// `stdio` | `remote` | `none`
    #[schemars(schema_with = "mcp_transport_schema")]
    pub transport: String,
    pub openai_tool_names: Vec<String>,
    pub remote_tools: Vec<McpRemoteToolSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// 连接失败分类（如 `dns` / `tls` / `unauthorized` / `handshake`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct McpServersStatusResponse {
    pub global_enabled: bool,
    pub tool_timeout_secs: u64,
    pub servers: Vec<McpServerStatusEntry>,
}
