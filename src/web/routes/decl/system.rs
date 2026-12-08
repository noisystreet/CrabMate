//! `system` 组声明：`GET /openapi.json`、`/health`、`/status`、`/web-ui`。
//!
//! 四条 `.route(` 散在三处——`web/server.rs`（`/openapi.json`）、`routes/system/mod.rs`
//! （`/health`、`/status`）、`cm_web_host/routes/web_ui.rs`（`/web-ui`，经 `system::router()`
//! merge）。表按语义分组，故能收在一处；`cm_web_host` 的注册与再导出结构不动。
//!
//! 文案与 `openapi_paths.rs` 原手写片段逐字一致 —— `docs/openapi.json` 快照测试是判据。

use super::{
    HttpMethod, Override, ParamDecl, ParamLocation, RespBody, RespDecl, RouteDecl, SchemaDecl,
};

/// `GET /status?view=shell`：切到壳层稳定子集。
const VIEW_PARAM: ParamDecl = ParamDecl {
    name: "view",
    location: ParamLocation::Query,
    required: false,
    description: Some(
        "为 shell 时返回 Web 壳层稳定子集 StatusShellView；省略则返回完整运行状态（StatusResponseBody）",
    ),
    schema: SchemaDecl::StrEnum(&["shell"]),
};

static SYSTEM_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/openapi.json",
        method: HttpMethod::Get,
        tag: "system",
        summary: "OpenAPI 本文档",
        description: Some("返回运行时构造的 OpenAPI 3.0 JSON 文档（即本声明表），无需鉴权。"),
        protected: false,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "OpenAPI 3.0 JSON",
            body: RespBody::Json(SchemaDecl::Object),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/health",
        method: HttpMethod::Get,
        tag: "system",
        summary: "健康检查（依赖、可选 LLM models 探活等）",
        description: Some(
            "执行依赖检查并返回 `status` 与 `checks`；可含可选的 LLM models 端探活（受配置开关与缓存影响）。无需鉴权，`checks` 键随运行环境动态增减。",
        ),
        protected: false,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "健康报告 JSON（status + checks；checks 键随运行环境动态增减）",
            body: RespBody::Json(SchemaDecl::Ref("HealthReportView")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/status",
        method: HttpMethod::Get,
        tag: "system",
        summary: "运行状态（模型、工具数、会话模式默认、规划配置等）",
        description: Some(
            "返回进程有效运行态（模型、工具清单、规划与编排参数、token 估算等）；`view=shell` 时只返回 Web 壳层稳定子集。无需鉴权。",
        ),
        protected: false,
        params: &[VIEW_PARAM],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "状态 JSON",
            body: RespBody::Json(SchemaDecl::OneOfRefs(&[
                "StatusShellView",
                "StatusResponseBody",
            ])),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/web-ui",
        method: HttpMethod::Get,
        tag: "system",
        summary: "CSR 展示开关（Markdown、助手展示过滤；受 CM_WEB_* 环境变量影响）",
        description: Some(
            "返回 Web 客户端的 CSR 展示开关（Markdown 渲染、助手展示过滤等），取值受 `CM_WEB_*` 环境变量影响。无需鉴权。",
        ),
        protected: false,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "Web UI 配置 JSON",
            body: RespBody::Json(SchemaDecl::Ref("WebUiConfigResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/permission",
        method: HttpMethod::Get,
        tag: "system",
        summary: "权限等级与六轴投影（只读策略投影）",
        description: Some(
            "客户端等级选择器的数据源：`available` 是选项集（全部 ≤ 上限，并已扣除角色上限与会话模式钳制），`clamped_by` 与 `ceiling_source` 解释「为什么本机不能选 L4」。刻意不提供写上限的接口（设计 §16.3）。",
        ),
        protected: true,
        params: &[
            ParamDecl {
                name: "agent_role",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "即将使用的命名角色 id（决定角色上限 max_permission_level）；省略时按默认角色计算，未知角色返回 400 INVALID_AGENT_ROLE",
                ),
                schema: SchemaDecl::Str,
            },
            ParamDecl {
                name: "conversation_id",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "可选会话 id：取该会话持久化的 agent_role 与 session_mode；不带时只返回静态投影",
                ),
                schema: SchemaDecl::Str,
            },
        ],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "权限投影",
                body: RespBody::Json(SchemaDecl::Ref("PermissionView")),
            },
            RespDecl {
                status: "400",
                description: "agent_role / conversation_id 非法",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "会话不存在或已过期",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    SYSTEM_DECLS
}
