//! `tasks` 组声明：`GET /tasks`、`POST /tasks`。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述后需重新 BLESS 快照。

use super::{
    HttpMethod, MediaDecl, Override, RequestBody, RespBody, RespDecl, RouteDecl, SchemaDecl,
};

static TASKS_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/tasks",
        method: HttpMethod::Get,
        tag: "tasks",
        summary: "读取当前工作区任务清单（进程内存）",
        description: Some(
            "读取当前工作区对应的任务清单；数据仅存进程内存，工作区无记录时返回空默认值，重启后丢失。",
        ),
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
        description: Some(
            "用请求体整体覆盖当前工作区的任务清单并回显（服务端会刷新 `updated_at`）；仅存进程内存，不写入任何工作区文件。",
        ),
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
