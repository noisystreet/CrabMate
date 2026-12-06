//! `user_data` 组声明：本机偏好、LLM 覆盖、密钥状态、工作区会话与 MCP 服务器。
//!
//! 文案与原 `openapi_paths_user_data.rs` / `openapi_paths_user_data_mcp.rs` 手写片段
//! 逐字一致 —— `docs/openapi.json` 快照是判据。

use serde_json::{Value, json};

use super::{
    HttpMethod, MediaDecl, MediaTypeDecl, Override, ParamDecl, ParamLocation, RequestBody,
    RespBody, RespDecl, RouteDecl, SchemaDecl,
};

fn mcp_servers_put_request() -> Value {
    json!({ "type": "object" })
}

fn mcp_import_request() -> Value {
    json!({})
}

fn mcp_remote_auth_request() -> Value {
    json!({
        "type": "object",
        "properties": { "bearer_token": { "type": "string" } }
    })
}

/// handler 返回 `(StatusCode, String)` 时的 `text/plain` 线型。
static TEXT_PLAIN: &[MediaTypeDecl] = &[MediaTypeDecl {
    media: "text/plain",
    schema: SchemaDecl::Str,
}];

const MCP_SERVER_ID: ParamDecl = ParamDecl {
    name: "id",
    location: ParamLocation::Path,
    required: true,
    description: Some("MCP 服务器 id（`GET /user-data/mcp-servers` 列表中该条目的 `id`）"),
    schema: SchemaDecl::Str,
};

static USER_DATA_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/user-data/prefs",
        method: HttpMethod::Get,
        tag: "user_data",
        summary: "读取本机用户偏好",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "prefs.json",
            body: RespBody::Json(SchemaDecl::Ref("UserPrefs")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/prefs",
        method: HttpMethod::Put,
        tag: "user_data",
        summary: "写回本机用户偏好",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("UserPrefs"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已保存",
                body: RespBody::None,
            },
            RespDecl {
                status: "500",
                description: "写盘失败（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/llm-overrides",
        method: HttpMethod::Get,
        tag: "user_data",
        summary: "读取 LLM 非机密覆盖",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "llm_overrides.json",
            body: RespBody::Json(SchemaDecl::Ref("LlmOverridesFile")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/llm-overrides",
        method: HttpMethod::Put,
        tag: "user_data",
        summary: "写回 LLM 非机密覆盖",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("LlmOverridesFile"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已保存",
                body: RespBody::None,
            },
            RespDecl {
                status: "500",
                description: "写盘失败（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/secrets/status",
        method: HttpMethod::Get,
        tag: "user_data",
        summary: "密钥槽脱敏状态（无明文）",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "密钥槽脱敏状态（web_api_bearer 来自系统钥匙串）",
            body: RespBody::Json(SchemaDecl::Ref("SecretsStatusResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/workspaces/current/sessions",
        method: HttpMethod::Get,
        tag: "user_data",
        summary: "当前工作区侧栏会话列表",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "web_sessions.json",
            body: RespBody::Json(SchemaDecl::Ref("WebSessionsFile")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/workspaces/current/sessions",
        method: HttpMethod::Put,
        tag: "user_data",
        summary: "写当前工作区侧栏会话",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("PutWebSessionsBody"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已保存",
                body: RespBody::None,
            },
            RespDecl {
                status: "400",
                description: "会话列表结构非法（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
            RespDecl {
                status: "500",
                description: "写盘失败（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/workspaces",
        method: HttpMethod::Get,
        tag: "user_data",
        summary: "列举已分桶工作区",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "manifest 摘要列表",
                body: RespBody::Json(SchemaDecl::ArrayRef("WorkspaceListEntry")),
            },
            RespDecl {
                status: "500",
                description: "读取工作区清单失败（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/secrets/web-api-bearer",
        method: HttpMethod::Put,
        tag: "user_data",
        summary: "写入或清除本机 Web API Bearer（钥匙串；body.token 或 api_key）",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("SecretWriteBody"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已写入或已清除",
                body: RespBody::None,
            },
            RespDecl {
                status: "500",
                description: "钥匙串写入失败（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/mcp-servers",
        method: HttpMethod::Get,
        tag: "user_data",
        summary: "读取本机 MCP 服务器清单（脱敏）",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "mcp_servers 公共视图",
            body: RespBody::Json(SchemaDecl::Ref("McpServersFilePublic")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/mcp-servers",
        method: HttpMethod::Put,
        tag: "user_data",
        summary: "写回 MCP 服务器清单（CrabMate 形状或含 mcpServers 的导入 JSON）",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonInline(mcp_servers_put_request),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已保存",
                body: RespBody::None,
            },
            RespDecl {
                status: "400",
                description: "MCP 配置 JSON 无效（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
            RespDecl {
                status: "500",
                description: "写盘失败（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/mcp-servers/import",
        method: HttpMethod::Post,
        tag: "user_data",
        summary: "追加导入 MCP 配置 JSON（对象或 JSON 字符串）",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonInline(mcp_import_request),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "导入结果",
                body: RespBody::Json(SchemaDecl::Ref("McpServersImportResponse")),
            },
            RespDecl {
                status: "400",
                description: "JSON 无效（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/mcp-servers/status",
        method: HttpMethod::Get,
        tag: "user_data",
        summary: "MCP 服务器运行时状态（不探测）",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "global_enabled / servers[]",
            body: RespBody::Json(SchemaDecl::Ref("McpServersStatusResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/mcp-servers/probe-all",
        method: HttpMethod::Post,
        tag: "user_data",
        summary: "探测所有已启用的 MCP 服务器",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "各服务器探测结果",
            body: RespBody::Json(SchemaDecl::ArrayRef("McpServerStatusEntry")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/mcp-servers/{id}/remote-auth",
        method: HttpMethod::Put,
        tag: "user_data",
        summary: "为远程（url）MCP 服务器设置或清除 Bearer",
        description: None,
        protected: true,
        params: &[MCP_SERVER_ID],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonInline(mcp_remote_auth_request),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已写入或已清除",
                body: RespBody::None,
            },
            RespDecl {
                status: "400",
                description: "非远程服务器或 id 无效（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
            RespDecl {
                status: "404",
                description: "未找到 MCP 服务器（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
            RespDecl {
                status: "500",
                description: "钥匙串写入失败（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/user-data/mcp-servers/{id}/probe",
        method: HttpMethod::Post,
        tag: "user_data",
        summary: "探测单个 MCP 服务器",
        description: None,
        protected: true,
        params: &[MCP_SERVER_ID],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "探测结果",
                body: RespBody::Json(SchemaDecl::Ref("McpServerStatusEntry")),
            },
            RespDecl {
                status: "404",
                description: "未找到 MCP 服务器（text/plain 错误信息）",
                body: RespBody::Media(TEXT_PLAIN),
            },
        ],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    USER_DATA_DECLS
}
