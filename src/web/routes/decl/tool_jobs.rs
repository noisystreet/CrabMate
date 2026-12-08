//! `tool_jobs` 组声明：`/tools/jobs/{tool_job_id}` 的查询、输出与取消。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述后需重新 BLESS 快照。

use super::{
    HttpMethod, Override, ParamDecl, ParamLocation, RespBody, RespDecl, RouteDecl, SchemaDecl,
};

const JOB_ID: ParamDecl = ParamDecl {
    name: "tool_job_id",
    location: ParamLocation::Path,
    required: true,
    description: Some(
        "后台任务 id（形如 `tooljob_…`），来自工具结果里的 `tool_job_id`；过期后 410 JOB_EXPIRED",
    ),
    schema: SchemaDecl::Str,
};

const WORKSPACE_ROOT_HEADER: ParamDecl = ParamDecl {
    name: "X-Workspace-Root",
    location: ParamLocation::Header,
    required: false,
    description: Some(
        "可选归属校验：与任务创建时记录的工作区比对，不符 403 JOB_OWNERSHIP_MISMATCH",
    ),
    schema: SchemaDecl::Str,
};

// 三个共用错误响应：handler 一律经 `tool_jobs::err()` 构造，体就是 `ApiError`
// （`(StatusCode, Json<ApiError>)`），所以这里给 `$ref`，客户端才能生成类型化的错误处理。
const OWNERSHIP_403: RespDecl = RespDecl {
    status: "403",
    description: "X-Workspace-Root 与任务归属不符（JOB_OWNERSHIP_MISMATCH）",
    body: RespBody::Json(SchemaDecl::Ref("ApiError")),
};

const NOT_FOUND_404: RespDecl = RespDecl {
    status: "404",
    description: "不存在 / 从未创建（JOB_NOT_FOUND）",
    body: RespBody::Json(SchemaDecl::Ref("ApiError")),
};

const EXPIRED_410: RespDecl = RespDecl {
    status: "410",
    description: "已过 TTL+宽限被清理（JOB_EXPIRED）",
    body: RespBody::Json(SchemaDecl::Ref("ApiError")),
};

static TOOL_JOB_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/tools/jobs/{tool_job_id}",
        method: HttpMethod::Get,
        tag: "tool_jobs",
        summary: "轮询后台工具任务状态与（终态）输出",
        description: Some(
            "轮询后台工具任务的状态快照；`X-Workspace-Root` 与任务归属不符回 403，id 不存在回 404，超过 TTL 被清理后回 410。增量输出请拉 `/output`。",
        ),
        protected: true,
        params: &[JOB_ID, WORKSPACE_ROOT_HEADER],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "任务状态快照",
                body: RespBody::Json(SchemaDecl::Ref("ToolJobStatusResponseBody")),
            },
            OWNERSHIP_403,
            NOT_FOUND_404,
            EXPIRED_410,
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/tools/jobs/{tool_job_id}/output",
        method: HttpMethod::Get,
        tag: "tool_jobs",
        summary: "轮询后台工具任务实时输出（增量游标；tail -f 语义）",
        description: Some(
            "按 `cursor` 增量返回后台任务输出（tail -f 语义）：响应带 `status` / `cursor` / `truncated` / `eof`，用新游标续拉；省略或非法游标从最早可用输出起。归属不符 403、不存在 404、过期 410。",
        ),
        protected: true,
        params: &[
            JOB_ID,
            ParamDecl {
                name: "cursor",
                location: ParamLocation::Query,
                required: false,
                description: Some("上次响应返回的游标；省略/非法值从最早可用起（可能 truncated）"),
                schema: SchemaDecl::Integer {
                    format: Some("int64"),
                    minimum: Some(0),
                    maximum: None,
                    default: None,
                },
            },
            WORKSPACE_ROOT_HEADER,
        ],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "输出增量快照（含 status/cursor/truncated/eof）",
                body: RespBody::Json(SchemaDecl::Ref("ToolJobOutputResponseBody")),
            },
            OWNERSHIP_403,
            NOT_FOUND_404,
            EXPIRED_410,
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/tools/jobs/{tool_job_id}/cancel",
        method: HttpMethod::Post,
        tag: "tool_jobs",
        summary: "取消后台工具任务（queued 直接转移；running 置取消标记）",
        description: Some(
            "请求取消后台工具任务：queued 直接转 cancelled，running 仅置取消标记；已 cancelled 幂等回 200，其它终态不覆盖回 409。",
        ),
        protected: true,
        params: &[JOB_ID, WORKSPACE_ROOT_HEADER],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "已取消（幂等；已是 cancelled 亦 200）",
                body: RespBody::Json(SchemaDecl::Ref("ToolJobCancelResponseBody")),
            },
            OWNERSHIP_403,
            NOT_FOUND_404,
            RespDecl {
                status: "409",
                description: "已是其它终态（不覆盖；body `{ \"status\": <当前状态> }`）",
                body: RespBody::None,
            },
            EXPIRED_410,
        ],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    TOOL_JOB_DECLS
}
