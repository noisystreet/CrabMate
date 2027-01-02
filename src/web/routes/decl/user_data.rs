//! `user_data` 组声明：本机偏好、LLM 覆盖、密钥状态、工作区会话与 MCP 服务器。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述后需重新 BLESS 快照。

use serde_json::{Value, json};

use super::{
    HttpMethod, MediaDecl, MediaTypeDecl, Override, ParamDecl, ParamLocation, RequestBody,
    RespBody, RespDecl, RouteDecl, SchemaDecl,
};

fn mcp_servers_put_request() -> Value {
    json!({
        "type": "object",
        "description": "CrabMate `mcp_servers` 形状，或含 `mcpServers` 的 MCP 导入 JSON；结构无效时返回 400。"
    })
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
        description: Some(
            "读取本机 `prefs.json` 用户偏好；文件缺失时返回默认值（读取前会确保用户数据目录存在）。\
             响应头 **`ETag: \"<revision>\"`** 与 body 的 `revision` 同值（乐观锁，见 #1621）。",
        ),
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
        description: Some(
            "用请求体整体覆盖写本机 `prefs.json`，成功 204（响应头 `ETag` 为写后的 revision）。\
             可选请求头 **`If-Match: \"<revision>\"`** 做条件写：与盘上不符回 409 `USER_DATA_CONFLICT` \
             且**不写盘**（#1621）；缺省 / `*` = 无条件写（旧 Client 行为不变）。\
             写盘失败回 500 与 text/plain 错误信息。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("UserPrefs"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已保存（响应头 `ETag` 为写后的 revision）",
                body: RespBody::None,
            },
            RespDecl {
                status: "400",
                description: "`If-Match` 形状非法（须是单个强 ETag `\"<revision>\"` 或 `*`；JSON ApiError `INVALID_IF_MATCH`）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "409",
                description: "`If-Match` 与盘上 `revision` 不符 —— 乐观锁冲突，**未写盘**（JSON ApiError `USER_DATA_CONFLICT`）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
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
        description: Some(
            "读取本机 `llm_overrides.json`（非机密 LLM 覆盖），供 Client 回显；文件缺失时返回默认值。\\\n             响应头 **`ETag: \"<revision>\"`** 与 body 的 `revision` 同值（乐观锁，见 #1689）。",
        ),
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
        description: Some(
            "用请求体整体覆盖写本机 `llm_overrides.json`，成功 204（响应头 `ETag` 为写后的 revision）。\\\
             可选请求头 **`If-Match: \"<revision>\"`** 做条件写：与盘上不符回 409 `USER_DATA_CONFLICT` \\\
             且**不写盘**（#1689）；缺省 / `*` = 无条件写（旧 Client 行为不变）。\\\
             `saved_models[*].api_key` 落盘前剥离（服务端不持有模型密钥）。写盘失败回 500 与 text/plain 错误信息。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("LlmOverridesFile"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已保存（响应头 `ETag` 为写后的 revision）",
                body: RespBody::None,
            },
            RespDecl {
                status: "400",
                description: "`If-Match` 形状非法（须是单个强 ETag `\"<revision>\"` 或 `*`；JSON ApiError `INVALID_IF_MATCH`）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "409",
                description: "`If-Match` 与盘上 `revision` 不符 —— 乐观锁冲突，**未写盘**（JSON ApiError `USER_DATA_CONFLICT`）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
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
        description: Some(
            "返回各密钥槽是否已配置的脱敏视图（不含明文）；`web_api_bearer` 来自系统钥匙串。",
        ),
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
        description: Some(
            "读取当前工作区桶的 `web_sessions.json` 侧栏会话索引与 `active_session_id`；缺失时返回默认空结构。\
             响应头 **`ETag: \"<revision>\"`** 与 body 的 `revision` 同值（乐观锁，见 #1621）。",
        ),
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
        description: Some(
            "整体覆盖写当前工作区桶的侧栏会话索引；列表结构非法回 400、写盘失败 500（均为 text/plain）。\
             可选请求头 **`If-Match: \"<revision>\"`** 做条件写：与盘上不符回 409 `USER_DATA_CONFLICT` \
             且**不写盘**（#1621）；缺省 / `*` = 无条件写（旧 Client 行为不变）。成功 204，响应头 `ETag` 为写后的 revision。",
        ),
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
                description: "会话列表结构非法（text/plain 错误信息），或 `If-Match` 形状非法（JSON ApiError `INVALID_IF_MATCH`）",
                body: RespBody::Media(TEXT_PLAIN),
            },
            RespDecl {
                status: "409",
                description: "`If-Match` 与盘上 `revision` 不符 —— 乐观锁冲突，**未写盘**（JSON ApiError `USER_DATA_CONFLICT`）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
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
        description: Some(
            "列举已分桶工作区的 manifest 摘要列表；读取工作区清单失败回 500 与 text/plain 错误信息。",
        ),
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
        description: Some(
            "把 `body.token`（或 `api_key`）写入系统钥匙串作为本机 Web API Bearer，空值表示清除；成功 204，钥匙串写入失败 500（text/plain）。",
        ),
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
        description: Some("读取本机 MCP 服务器清单的脱敏公共视图，不返回 bearer 等密钥明文。"),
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
        description: Some(
            "整体写回 MCP 服务器清单，接受 CrabMate 自身形状或含 `mcpServers` 的导入 JSON；结构无效 400、写盘失败 500（text/plain）。",
        ),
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
        description: Some(
            "把请求体的 MCP 配置对象（或 JSON 字符串）合并导入本机清单，返回导入结果并清空 MCP 进程缓存；JSON 无效或结构不被接受回 400（text/plain）。",
        ),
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
        description: Some(
            "返回 MCP 运行时状态：`global_enabled`、超时与各 server 状态；只读，不主动探测连接。",
        ),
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
        description: Some(
            "对所有已启用 MCP 服务器发起探测并返回各自结果（可能耗时）；不修改配置。",
        ),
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
        description: Some(
            "为远程（`url`）MCP 服务器写入或清除 Bearer（空值清除）并清空 MCP 进程缓存；非远程或 id 无效 400，服务器不存在 404，写入失败 500（text/plain）。",
        ),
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
        description: Some("探测单个 MCP 服务器并返回其状态条目；id 不存在回 404（text/plain）。"),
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
