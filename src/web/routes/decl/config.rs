//! `config` 组声明：`POST /config/reload`、`POST /config/session/conversation-store`。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述或结构后需重新 BLESS 快照。

use super::{
    HttpMethod, MediaDecl, Override, RequestBody, RespBody, RespDecl, RouteDecl, SchemaDecl,
};

static CONFIG_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/config/reload",
        method: HttpMethod::Post,
        tag: "config",
        summary: "热重载 AgentConfig（不含部分字段，见 CONFIGURATION.md）",
        description: Some(
            "从配置文件重新加载大部分 `AgentConfig` 字段；`API_KEY` 不从环境重读，`conversation_store_sqlite_path` 与 reqwest Client 不重建。该端点不读取请求体。",
        ),
        protected: true,
        params: &[],
        request: None,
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
        description: Some("仅在当前进程内切换 Web 会话存储后端；重启后回到配置文件中的设置。"),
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
