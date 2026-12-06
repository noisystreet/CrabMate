//! `config` 组声明：`POST /config/reload`、`POST /config/session/conversation-store`。
//!
//! 文案与原 `openapi_paths.rs` 的 `openapi_paths_fragment_workspace_tasks_and_config`
//! 手写片段逐字一致 —— `docs/openapi.json` 快照是判据。

use serde_json::json;

use super::{
    HttpMethod, MediaDecl, Override, RequestBody, RespBody, RespDecl, RouteDecl, SchemaDecl,
};

/// `/config/reload` 的请求体：开放对象 + `example: {}`（schema 之外的键，故用原样 content）。
fn config_reload_request_content() -> serde_json::Value {
    json!({
        "application/json": {
            "schema": { "type": "object" },
            "example": {}
        }
    })
}

static CONFIG_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/config/reload",
        method: HttpMethod::Post,
        tag: "config",
        summary: "热重载 AgentConfig（不含部分字段，见 CONFIGURATION.md）",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: false,
            media: MediaDecl::JsonInlineContent(config_reload_request_content),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "重载结果",
                body: RespBody::Json(SchemaDecl::Ref("ConfigReloadResponseBody")),
            },
            RespDecl {
                status: "400",
                description: "配置加载或校验失败（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/config/session/conversation-store",
        method: HttpMethod::Post,
        tag: "config",
        summary: "切换 Web 会话存储后端（内存 / SQLite，仅当前进程）",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("SessionConversationStoreRequestBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "切换结果",
                body: RespBody::Json(SchemaDecl::Ref("ConfigReloadResponseBody")),
            },
            RespDecl {
                status: "400",
                description: "切换失败（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    CONFIG_DECLS
}
