//! `tasks` 组声明：`GET /tasks`、`POST /tasks`。
//!
//! 文案与原 `openapi_paths.rs` 的 `openapi_paths_fragment_workspace_tasks_and_config`
//! 手写片段逐字一致 —— `docs/openapi.json` 快照是判据。

use super::{
    HttpMethod, MediaDecl, Override, RequestBody, RespBody, RespDecl, RouteDecl, SchemaDecl,
};

static TASKS_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/tasks",
        method: HttpMethod::Get,
        tag: "tasks",
        summary: "读取当前工作区任务清单（进程内存）",
        description: None,
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "任务数据",
            body: RespBody::Json(SchemaDecl::Ref("TasksData")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/tasks",
        method: HttpMethod::Post,
        tag: "tasks",
        summary: "保存当前工作区任务清单",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("TasksData"),
        }),
        responses: &[RespDecl {
            status: "200",
            description: "回显保存后的数据",
            body: RespBody::Json(SchemaDecl::Ref("TasksData")),
        }],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    TASKS_DECLS
}
