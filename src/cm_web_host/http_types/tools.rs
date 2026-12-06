//! 工具管理 HTTP JSON 契约（`GET /tools`、`GET /tools/{tool_name}`、`PUT /tools/{tool_name}/enabled`、`GET /tools/plugins`）。
//!
//! 仅 serde 类型，进程级只读投影 + 启停写入响应；与 `routes` / handler 共享。
//!
//! **OpenAPI schema 由本文件派生**（`JsonSchema`），不再在 `routes/decl/tools.rs` 手抄一份
//! （issue #1566）：两份定义会各自漂移。component 注册在
//! `web/openapi/openapi_components.rs`（那里能看见本模块；本模块不能反向依赖 `protocol` 层的
//! 适配器之外的东西）。

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

// 下面这批 `schema_with` 只负责**形状**（`type` / `enum` / `additionalProperties` / `nullable`）。
// 属性**描述**由 schemars 从**字段 doc 注释**取；这里写的 `description` 会被丢弃
// （实测：字段 doc 一旦存在就覆盖 `schema_with` 里的 description），所以文案别在这里维护。

/// 工具 `parameters`：工具自行声明的 JSON Schema，对服务端是**开放对象**。
fn schema_open_json_object(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "object",
        "additionalProperties": true
    })
}

/// 同上，但允许 `null`（`GET /tools/plugins/{file}` 在 `parameters` 解析失败时给 `null`）。
fn schema_open_json_object_nullable(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "object",
        "additionalProperties": true,
        "nullable": true
    })
}

/// `category` 的取值集合（serde 侧是 `String`，枚举只存在于契约侧）。
fn schema_tool_category(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "string",
        "enum": ["basic", "development"]
    })
}

/// `source` 的取值集合（工具三源）。
fn schema_tool_source(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "string",
        "enum": ["builtin", "dynamic", "mcp"]
    })
}

/// 权限等级取值集合（与 `GET /permission` 的等级同名）。
fn schema_permission_level(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "string",
        "enum": ["chat", "read", "workspace", "approved", "unrestricted"]
    })
}

/// 过滤后、分页前按来源计数（满足 `builtin + dynamic + mcp == total`）。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolSourceCounts {
    pub builtin: usize,
    pub dynamic: usize,
    pub mcp: usize,
    /// 在场（可被本回合注册）工具数。
    pub present: usize,
}

/// `GET /tools` 单条工具投影。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolListItem {
    pub name: String,
    pub description: String,
    /// 工具类别：`basic` / `development`。
    // 枚举约束由 `schema_with` 表达（serde 侧仍是 `String`，运行期行为不变）；
    // 注意 schemars 取的是**字段 doc 注释**做属性描述，`schema_with` 里的 description 会被忽略，
    // 所以对外文案写在这里，实现说明只能写在普通注释里。
    #[schemars(schema_with = "schema_tool_category")]
    pub category: String,
    /// 工具来源：`builtin` / `dynamic` / `mcp`。
    #[schemars(schema_with = "schema_tool_source")]
    pub source: String,
    pub dev_tags: Vec<String>,
    /// 是否在场；`false` 时给出 `absent_reason`。
    pub present: bool,
    /// `feature_not_built` / `config_disabled` / `disabled_by_policy`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absent_reason: Option<String>,
    /// 是否在**当前权限等级**下可用（设计 `permission_levels.md` §16.4）。
    ///
    /// 与 `present` 是两条独立的轴：`present` 说「本回合能不能被注册」（feature /
    /// 配置开关 / `disabled_tools`），本字段说「注册了能不能调」（等级投影后的
    /// `tool_allowed_by_caps`）。两者都为 `true` 才真的调得动。
    ///
    /// 基准是**进程默认等级**（`permission_level` 经 ceiling 钳制），不是某个会话的
    /// 等级——`GET /tools` 是「枚举 + 策略投影」，不引入 `?permission_level=` 过滤（Q7）。
    pub available_at_level: bool,
}

/// `GET /tools` 响应。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolsListResponse {
    pub tools: Vec<ToolListItem>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
    pub has_more: bool,
    pub counts: ToolSourceCounts,
    /// 本清单的**等级基准**（`chat` / `read` / `workspace` / `approved` / `unrestricted`）。
    ///
    /// 即 `available_at_level` 按哪一档算出来的：进程默认档经 `permission_level_max`
    /// 钳制后的值。必须回传——会话可以持久化自己的等级（S5b），与该档常常不同；
    /// 只给 bool 不给基准，客户端看到 `false` 无从解释，看到 `true` 也不知道能不能当真。
    #[schemars(schema_with = "schema_permission_level")]
    pub permission_level: String,
    /// 当前工作区根；未设置工作区时省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
}

/// `GET /tools/{tool_name}` 策略投影。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolPolicyView {
    pub read_only: bool,
    pub write_effect: bool,
    pub parallel_readonly_batch_allowed: bool,
    pub sync_default_inline: bool,
    pub wall_timeout_secs: u64,
    /// 命中的 `sub_agent_*_extra_tools` 集合名（如 `sub_agent_patch_write_extra_tools`）。
    pub sub_agent_extra_allow: Vec<String>,
    pub background_job_capable: bool,
    pub retry_eligible: bool,
}

/// `GET /tools/{tool_name}` 响应。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolDetailView {
    pub name: String,
    pub description: String,
    /// 工具类别：`basic` / `development`。
    #[schemars(schema_with = "schema_tool_category")]
    pub category: String,
    /// 工具来源：`builtin` / `dynamic` / `mcp`。
    #[schemars(schema_with = "schema_tool_source")]
    pub source: String,
    pub dev_tags: Vec<String>,
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absent_reason: Option<String>,
    /// 是否在**当前权限等级**下可用；与 [`ToolListItem::available_at_level`] 同一条判据、
    /// 同一档基准，否则清单与详情页会给出互相矛盾的答案（设计 §16.4）。
    pub available_at_level: bool,
    /// 工具的 JSON Schema `parameters`（内置走编译期缓存；动态工具读盘）。
    #[schemars(schema_with = "schema_open_json_object")]
    pub parameters: serde_json::Value,
    pub policy: ToolPolicyView,
}

/// `PUT /tools/{tool_name}/enabled` 请求体。
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ToolEnabledBody {
    pub enabled: bool,
}

/// `PUT /tools/{tool_name}/enabled` 响应。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolEnabledResponse {
    pub name: String,
    pub enabled: bool,
    /// 工具来源：`builtin` / `dynamic` / `mcp`。
    #[schemars(schema_with = "schema_tool_source")]
    pub source: String,
    /// 已写入 `tool_overrides.json` 并就地生效，无需重启。
    pub effective_after_reload: bool,
    /// 落盘并就地生效后，按 D1 口径重算的真实在场态（供调用方察觉被前缀策略拦截等）。
    pub present: bool,
    /// 仍不在场时的原因（`feature_not_built` / `config_disabled` / `disabled_by_policy`）；在场时省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absent_reason: Option<String>,
}

/// `GET /tools/plugins` 单条工作区动态工具文件投影。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DynamicToolFileView {
    /// 文件名（相对 `<workspace>/plugins/`）。
    pub file: String,
    pub name: String,
    pub description: String,
    /// 是否通过 `plugins/*.json` 校验。
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 其 `command` 程序名是否在 `allowed_commands` 白名单中。
    pub command_allowed: bool,
}

/// `GET /tools/plugins` 响应。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PluginsListResponse {
    pub plugins: Vec<DynamicToolFileView>,
    pub total: usize,
}

/// `GET /tools/plugins/{file}` 单文件详情投影（只读）。
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DynamicToolFileDetail {
    /// 文件名（相对 `<workspace>/plugins/`）。
    pub file: String,
    pub name: String,
    pub description: String,
    /// 是否通过 `plugins/*.json` 校验。
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 其 `command` 程序名是否在 `allowed_commands` 白名单中。
    pub command_allowed: bool,
    /// 原始 `parameters` JSON Schema（解析失败时为 `null`）。
    #[schemars(schema_with = "schema_open_json_object_nullable")]
    pub parameters: serde_json::Value,
    /// 原始 `args` 字段。
    pub args: Vec<String>,
    /// 原始 `pass_args_json` 字段。
    pub pass_args_json: bool,
}
