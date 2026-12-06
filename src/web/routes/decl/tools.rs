//! `tools` 组声明：`/tools`、`/tools/plugins*`、`/tools/{tool_name}`、`/tools/{tool_name}/enabled`。
//!
//! 文案与原 `openapi_paths_tools.rs` 手写片段逐字一致 —— `docs/openapi.json` 快照是判据。

use serde_json::{Value, json};

use super::{
    HttpMethod, MediaDecl, Override, ParamDecl, ParamLocation, RequestBody, RespBody, RespDecl,
    RouteDecl, SchemaDecl,
};

fn tools_list_response() -> Value {
    json!({
        "type": "object",
        "properties": {
            "tools": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "category": { "type": "string", "enum": ["basic", "development"] },
                        "source": { "type": "string", "enum": ["builtin", "dynamic", "mcp"] },
                        "dev_tags": { "type": "array", "items": { "type": "string" } },
                        "present": { "type": "boolean" },
                        "absent_reason": { "type": "string" },
                        "available_at_level": {
                            "type": "boolean",
                            "description": "该工具在 `permission_level` 档下是否可调用；与 `present` 是两条独立的轴（在场 ≠ 调得动）"
                        }
                    }
                }
            },
            "total": { "type": "integer" },
            "limit": { "type": "integer" },
            "offset": { "type": "integer" },
            "has_more": { "type": "boolean" },
            "counts": {
                "type": "object",
                "properties": {
                    "builtin": { "type": "integer" },
                    "dynamic": { "type": "integer" },
                    "mcp": { "type": "integer" },
                    "present": { "type": "integer" }
                }
            },
            "permission_level": {
                "type": "string",
                "enum": ["chat", "read", "workspace", "approved", "unrestricted"],
                "description": "`available_at_level` 的等级基准（进程默认档经 `permission_level_max` 钳制）；会话可持久化自己的等级，故这是解释该字段的前提"
            },
            "workspace_root": { "type": "string" }
        }
    })
}

fn tools_plugins_response() -> Value {
    json!({
        "type": "object",
        "properties": {
            "plugins": { "type": "array", "items": { "type": "object" } },
            "total": { "type": "integer" }
        }
    })
}

fn tool_plugin_detail_response() -> Value {
    json!({
        "type": "object",
        "properties": {
            "file": { "type": "string" },
            "name": { "type": "string" },
            "description": { "type": "string" },
            "valid": { "type": "boolean" },
            "error": { "type": "string" },
            "command_allowed": { "type": "boolean" },
            "parameters": { "type": "object" },
            "args": { "type": "array", "items": { "type": "string" } },
            "pass_args_json": { "type": "boolean" }
        }
    })
}

fn tool_detail_response() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "category": { "type": "string" },
            "source": { "type": "string" },
            "dev_tags": { "type": "array", "items": { "type": "string" } },
            "present": { "type": "boolean" },
            "absent_reason": { "type": "string" },
            "available_at_level": {
                "type": "boolean",
                "description": "与 `GET /tools` 清单同一条判据、同一档基准"
            },
            "parameters": { "type": "object" },
            "policy": {
                "type": "object",
                "properties": {
                    "read_only": { "type": "boolean" },
                    "write_effect": { "type": "boolean" },
                    "parallel_readonly_batch_allowed": { "type": "boolean" },
                    "sync_default_inline": { "type": "boolean" },
                    "wall_timeout_secs": { "type": "integer" },
                    "sub_agent_extra_allow": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "命中的 sub_agent_*_extra_tools 集合名"
                    },
                    "background_job_capable": { "type": "boolean" },
                    "retry_eligible": { "type": "boolean" }
                }
            }
        }
    })
}

fn tool_enabled_request() -> Value {
    json!({
        "type": "object",
        "required": ["enabled"],
        "properties": { "enabled": { "type": "boolean" } }
    })
}

fn tool_enabled_response() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "enabled": { "type": "boolean" },
            "source": { "type": "string" },
            "effective_after_reload": { "type": "boolean" },
            "present": { "type": "boolean" },
            "absent_reason": { "type": "string" }
        }
    })
}

const TOOL_NAME: ParamDecl = ParamDecl {
    name: "tool_name",
    location: ParamLocation::Path,
    required: true,
    description: Some(
        "注册工具名：仅 `[A-Za-z0-9_.:-]`、长度 ≤ 128；不合法回 400 INVALID_TOOL_NAME，未注册回 404 TOOL_NOT_FOUND",
    ),
    schema: SchemaDecl::Str,
};

static TOOLS_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/tools",
        method: HttpMethod::Get,
        tag: "tools",
        summary: "枚举工具（内置 / 工作区动态 / MCP 三源只读清单）",
        description: Some(
            "只读投影；**绝不建立 MCP 会话**，MCP 源仅取已缓存会话快照与已配置 server。`counts` 为过滤后、分页前计数。每项另有 `available_at_level: bool`：是否在当前权限等级（进程默认档，经 `permission_level_max` 钳制）下可用——它与 `present` 是两条独立的轴（在场 ≠ 调得动），本端点**不**按等级过滤，等级选择器请用 `GET /permission`。",
        ),
        protected: true,
        params: &[
            ParamDecl {
                name: "source",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "按来源过滤，可重复；取值 builtin / dynamic / mcp。非法取值 400 INVALID_TOOL_FILTER",
                ),
                schema: SchemaDecl::StrEnumArray(&["builtin", "dynamic", "mcp"]),
            },
            ParamDecl {
                name: "category",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "按分类过滤；取值 basic / development。非法取值 400 INVALID_TOOL_FILTER",
                ),
                schema: SchemaDecl::StrEnum(&["basic", "development"]),
            },
            ParamDecl {
                name: "dev_tag",
                location: ParamLocation::Query,
                required: false,
                description: Some("按开发标签过滤（仅内置工具有标签）"),
                schema: SchemaDecl::Str,
            },
            ParamDecl {
                name: "q",
                location: ParamLocation::Query,
                required: false,
                description: Some("名称/描述大小写不敏感子串匹配"),
                schema: SchemaDecl::Str,
            },
            ParamDecl {
                name: "limit",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "分页大小，默认 50，clamp 到 1..=200；非数值 400 INVALID_TOOL_FILTER",
                ),
                schema: SchemaDecl::Integer {
                    format: None,
                    minimum: Some(1),
                    maximum: Some(200),
                    default: Some(50),
                },
            },
            ParamDecl {
                name: "offset",
                location: ParamLocation::Query,
                required: false,
                description: Some("分页偏移，默认 0；非数值 400 INVALID_TOOL_FILTER"),
                schema: SchemaDecl::Integer {
                    format: None,
                    minimum: Some(0),
                    maximum: None,
                    default: Some(0),
                },
            },
        ],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "工具清单（含 total/limit/offset/has_more/counts）",
                body: RespBody::Json(SchemaDecl::Inline(tools_list_response)),
            },
            RespDecl {
                status: "400",
                description: "非法过滤参数（INVALID_TOOL_FILTER）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/tools/plugins",
        method: HttpMethod::Get,
        tag: "tools",
        summary: "列出工作区动态工具文件（`<workspace>/plugins/*.json`，只读）",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "动态工具文件清单（含校验失败原因与命令白名单判定）",
            body: RespBody::Json(SchemaDecl::Inline(tools_plugins_response)),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/tools/plugins/{file}",
        method: HttpMethod::Get,
        tag: "tools",
        summary: "读取工作区单个动态工具文件（`<workspace>/plugins/{file}`，只读）",
        description: Some(
            "返回该文件的 `parameters` / `args` / `pass_args_json` 与校验结果；不做写/删。`file` 仅允许 `[A-Za-z0-9_-]+\\.json`（显式拒绝分隔符与 `..`）。",
        ),
        protected: true,
        params: &[ParamDecl {
            name: "file",
            location: ParamLocation::Path,
            required: true,
            description: Some("插件文件名，须匹配 `[A-Za-z0-9_-]+\\.json`"),
            schema: SchemaDecl::Str,
        }],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "单文件详情（含校验结果与原始参数）",
                body: RespBody::Json(SchemaDecl::Inline(tool_plugin_detail_response)),
            },
            RespDecl {
                status: "400",
                description: "文件名不合法（INVALID_PLUGIN_DEFINITION）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "未找到动态工具文件（PLUGIN_NOT_FOUND）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/tools/{tool_name}",
        method: HttpMethod::Get,
        tag: "tools",
        summary: "单工具详情与策略投影",
        description: None,
        protected: true,
        params: &[TOOL_NAME],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "工具详情（含 parameters 与 policy）",
                body: RespBody::Json(SchemaDecl::Inline(tool_detail_response)),
            },
            RespDecl {
                status: "400",
                description: "工具名不合法（INVALID_TOOL_NAME）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "未注册的工具（TOOL_NOT_FOUND）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/tools/{tool_name}/enabled",
        method: HttpMethod::Put,
        tag: "tools",
        summary: "启用/停用工具（写 tool_overrides.json 并就地生效）",
        description: Some(
            "幂等：始终写入显式 bool。写入后立即更新运行中配置，无需重启；重启/reload 亦生效。`tool_overrides.json` 仅解除精确禁用集；若该名仍被 `disabled_tool_prefixes` 命中，响应 `present:false` 且带 `absent_reason`（不谎报生效）。",
        ),
        protected: true,
        params: &[TOOL_NAME],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonInline(tool_enabled_request),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "已写入并生效",
                body: RespBody::Json(SchemaDecl::Inline(tool_enabled_response)),
            },
            RespDecl {
                status: "400",
                description: "工具名不合法（INVALID_TOOL_NAME）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "未注册的工具（TOOL_NOT_FOUND）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "500",
                description: "写入 tool_overrides.json 失败（INTERNAL_ERROR）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    TOOLS_DECLS
}
