//! `chat` 组声明：对话、流式/异步任务、审批、分支、会话消息与运行态。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述后需重新 BLESS 快照。

use serde_json::{Value, json};

use super::{
    HttpMethod, MediaDecl, MediaTypeDecl, Override, ParamDecl, ParamLocation, RequestBody,
    RespBody, RespDecl, RouteDecl, SchemaDecl,
};

fn stream_cancel_response() -> Value {
    json!({
        "type": "object",
        "required": ["job_id", "cancelled", "background_tools_cancelled"],
        "properties": {
            "job_id": { "type": "integer", "format": "int64" },
            "cancelled": { "type": "boolean" },
            "background_tools_cancelled": { "type": "integer" }
        }
    })
}

/// `job_id` 路径参数：取消流用 `x-stream-job-id`，查异步任务用 `POST /chat/async` 的 `job_id`。
const STREAM_JOB_ID: ParamDecl = ParamDecl {
    name: "job_id",
    location: ParamLocation::Path,
    required: true,
    description: Some(
        "异步任务 id：`POST /chat/async` 返回的 `job_id`，或 `POST /chat/stream` 响应头 `x-stream-job-id` 的值（取消该流时用）",
    ),
    schema: SchemaDecl::Integer {
        format: Some("int64"),
        minimum: None,
        maximum: None,
        default: None,
    },
};

static CHAT_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/chat",
        method: HttpMethod::Post,
        tag: "chat",
        summary: "非流式对话",
        description: Some(
            "同步执行一轮对话并返回最后一条助手消息（`reply`），响应回带 `conversation_id` 与 `conversation_revision`；`/` 开头的内置命令可短路直接返回。与 `POST /chat/async` 共用同一 JSON 队列，失败按 4XX/5XX 返回，进程内限流回 429 `RATE_LIMITED`。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("ChatRequestBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "助手回复",
                body: RespBody::Json(SchemaDecl::Ref("ChatResponseBody")),
            },
            RespDecl {
                status: "4XX",
                description: "业务或参数错误",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "429",
                description: "进程内限流（RATE_LIMITED）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "5XX",
                description: "服务器错误",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/chat/stream",
        method: HttpMethod::Post,
        tag: "chat",
        summary: "SSE 流式对话",
        description: Some(
            "响应 `Content-Type: text/event-stream`；成功时响应头可含 `x-conversation-id`。事件载荷见 `docs/SSE协议.md`。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("ChatRequestBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "SSE 字节流",
                body: RespBody::Media(&[MediaTypeDecl {
                    media: "text/event-stream",
                    schema: SchemaDecl::Binary,
                }]),
            },
            RespDecl {
                status: "4XX",
                description: "错误（部分场景仍为 SSE 控制面 `error` 事件）",
                body: RespBody::None,
            },
            RespDecl {
                status: "429",
                description: "进程内限流（RATE_LIMITED；JSON 体，非 SSE）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "5XX",
                description: "服务器错误",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/chat/async",
        method: HttpMethod::Post,
        tag: "chat",
        summary: "异步非流式对话（轮询 / Webhook）",
        description: Some(
            "立即返回 job_id；执行与 POST /chat 相同 JSON 队列路径。状态仅存本进程内存，serve 重启丢失。需工具审批请用 POST /chat/stream。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("ChatAsyncRequestBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "已接受",
                body: RespBody::Json(SchemaDecl::Ref("ChatAsyncSubmitResponseBody")),
            },
            RespDecl {
                status: "4XX",
                description: "参数或业务错误",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "503",
                description: "队列满（QUEUE_FULL）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/chat/jobs/{job_id}",
        method: HttpMethod::Get,
        tag: "chat",
        summary: "查询异步对话任务状态",
        description: Some(
            "轮询 `POST /chat/async` 提交的任务：`status` 为 pending/running/completed/failed，完成后带 `reply`、失败带 `error`。记录仅存本进程内存，重启或从未提交过的 id 返回 404 `UNKNOWN_JOB`。",
        ),
        protected: true,
        params: &[STREAM_JOB_ID],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "任务状态",
                body: RespBody::Json(SchemaDecl::Ref("ChatJobStatusResponseBody")),
            },
            RespDecl {
                status: "404",
                description: "未知 job_id（UNKNOWN_JOB）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/chat/approval",
        method: HttpMethod::Post,
        tag: "chat",
        summary: "工具/HTTP 审批决策",
        description: Some(
            "向流式回合打开的审批会话提交 `deny` / `allow_once` / `allow_always`，决策经内部通道交给等待中的回合；会话不存在或已结束 404，接收端已关闭 410，参数非法 400。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("ChatApprovalRequestBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "审批结果",
                body: RespBody::Json(SchemaDecl::Ref("ChatApprovalResponseBody")),
            },
            RespDecl {
                status: "400",
                description: "approval_session_id 或 decision 非法（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "审批会话不存在或已结束（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "410",
                description: "审批会话已关闭（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/chat/branch",
        method: HttpMethod::Post,
        tag: "chat",
        summary: "会话分叉截断（持久化会话）",
        description: Some(
            "在同一 `conversation_id` 下把历史截断到 `before_user_ordinal` 指定的位置并落库，用于从较早消息重新分叉。`expected_revision` 缺失或不匹配回 409，分支点早于归档保留窗口回 422。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("ChatBranchRequestBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "截断结果",
                body: RespBody::Json(SchemaDecl::Ref("ChatBranchResponseBody")),
            },
            RespDecl {
                status: "400",
                description: "conversation_id 非法（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "会话不存在或已过期（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "409",
                description: "revision 缺失或不匹配（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "422",
                description: "分支点早于归档保留窗口，无法安全回放（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/chat/stream/{job_id}/cancel",
        method: HttpMethod::Post,
        tag: "chat",
        summary: "取消进行中的 SSE 流式回合",
        description: Some(
            "置位与 `x-stream-job-id` 相同的协作取消标志，并取消该回合发起的后台 `run_command` 任务。仅断开 SSE **不会**取消（以便 `stream_resume`）。任务已结束或不存在则 410 `STREAM_JOB_GONE`（与 `stream_resume` 同码）。",
        ),
        protected: true,
        params: &[STREAM_JOB_ID],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "已请求取消",
                body: RespBody::Json(SchemaDecl::Inline(stream_cancel_response)),
            },
            RespDecl {
                status: "410",
                description: "任务已结束或不存在（STREAM_JOB_GONE）",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/conversation/messages",
        method: HttpMethod::Get,
        tag: "chat",
        summary: "只读拉取已持久化会话消息与 revision",
        description: Some(
            "供 Web 刷新后与 `conversation_id` 对齐；不含长期记忆/变更集/首轮工作区画像注入；404 表示不存在或已过期。",
        ),
        protected: true,
        params: &[
            ParamDecl {
                name: "conversation_id",
                location: ParamLocation::Query,
                required: true,
                description: Some(
                    "会话 id；与请求头 / 回包 `x-conversation-id` 同一命名空间（仅字母、数字与 `- _ . :`，长度上限 128）",
                ),
                schema: SchemaDecl::Str,
            },
            ParamDecl {
                name: "limit",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "分页每页条数。省略或 0 表示返回过滤后的全量（兼容旧客户端）；超过单页上限按上限截断（见 maximum）。**服务端没有默认页长**。",
                ),
                schema: SchemaDecl::Integer {
                    format: Some("uint32"),
                    minimum: Some(0),
                    maximum: Some(
                        crate::web::conversation_messages_window::MAX_CONVERSATION_MESSAGES_PAGE_LIMIT
                            as i64,
                    ),
                    default: None,
                },
            },
            ParamDecl {
                name: "before_index",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "取该下标之前的更早消息（窗口的右开端点）。**仅当 `limit` > 0 时生效**——`limit` 省略或为 0 时本参数被忽略；超过当前总条数时按尾部一页处理（过期游标不报错）。",
                ),
                schema: SchemaDecl::Integer {
                    format: Some("uint32"),
                    minimum: Some(0),
                    maximum: None,
                    default: None,
                },
            },
            ParamDecl {
                name: "include_archive",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "为 true 时在响应 archive 字段返回该会话已归档（被移出 canonical）的原文；默认 false 不返回（保持体积与旧客户端兼容）",
                ),
                schema: SchemaDecl::BoolDefault(false),
            },
        ],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "会话快照",
                body: RespBody::Json(SchemaDecl::Ref("ConversationMessagesResponseBody")),
            },
            RespDecl {
                status: "400",
                description: "参数错误",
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
    RouteDecl {
        path: "/conversation/{conversation_id}",
        method: HttpMethod::Delete,
        tag: "chat",
        summary: "删除已持久化会话（幂等）",
        description: Some(
            "删除服务端会话记录；会话不存在或已过期同样返回 204。仅删服务端记录，Client 侧栏索引由其自行维护。",
        ),
        protected: true,
        params: &[ParamDecl {
            name: "conversation_id",
            location: ParamLocation::Path,
            required: true,
            description: Some(
                "与 `/chat*` 的 `x-conversation-id` 同一命名空间；仅允许字母、数字、- _ . :，长度上限 128",
            ),
            schema: SchemaDecl::Str,
        }],
        request: None,
        responses: &[
            RespDecl {
                status: "204",
                description: "已删除（或本就不存在）",
                body: RespBody::None,
            },
            RespDecl {
                status: "400",
                description: "conversation_id 非法",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/conversation/{conversation_id}",
        method: HttpMethod::Patch,
        tag: "chat",
        summary: "设置 / 清除会话标题（元数据局部改）",
        description: Some(
            "会话**元数据**的空闲态写入口（当前只有 `title`）。请求体 `{title}` 三态：字符串 = 写显式标题（`trim` 后校验）；`null` = 清除显式标题、回落「首条真实用户消息」派生；缺字段 = **400** `EMPTY_CONVERSATION_TITLE_PATCH`（不猜意图；拼错的键也落这一条——不用 `deny_unknown_fields`，不让它在 axum 提取阶段变成 422）。与 `POST /conversation/state` 同属窄列写：**不**碰消息、**不** bump `revision`（改标题不会让进行中回合的落盘变成 `CONVERSATION_CONFLICT`），回合落盘也不会覆盖标题。会话不存在 **404**（不做 upsert）；库写失败 **500** `CONVERSATION_STORE_ERROR`。响应回带**生效**标题与 `title_source`（`explicit` / `derived` / `none`），与 `GET /conversation/messages` 同一口径。标题权威在服务端，Client 侧栏行的 `title` 自此是缓存。",
        ),
        protected: true,
        params: &[ParamDecl {
            name: "conversation_id",
            location: ParamLocation::Path,
            required: true,
            description: Some(
                "与 `/chat*` 的 `x-conversation-id` 同一命名空间；仅允许字母、数字、- _ . :，长度上限 128",
            ),
            schema: SchemaDecl::Str,
        }],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("ConversationTitlePatch"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "写入后的生效标题与来源",
                body: RespBody::Json(SchemaDecl::Ref("ConversationTitleView")),
            },
            RespDecl {
                status: "400",
                description: "参数错误：INVALID_CONVERSATION_ID / INVALID_CONVERSATION_TITLE / EMPTY_CONVERSATION_TITLE_PATCH",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "会话不存在或已过期（CONVERSATION_NOT_FOUND）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "500",
                description: "会话存储写入失败（CONVERSATION_STORE_ERROR）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/conversation/state",
        method: HttpMethod::Post,
        tag: "chat",
        summary: "写入会话级运行态意图（agent_role / session_mode / permission_level）",
        description: Some(
            "供 Client 在**空闲态**切换权限等级 / 会话模式 / 命名角色后立即落库：只改 `active_*` 意图列，不碰消息、不 bump revision（因此不会让进行中回合的落盘变成 CONVERSATION_CONFLICT）。三个字段至少给一个；未知取值 400；会话不存在 404（不做 upsert）。写入的是**意图**，生效仍按回合内的 min 链重算，故不构成提权通道。响应回带与 `GET /permission` 同一份 `PermissionView`。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("ConversationStatePatch"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "写入后的会话状态与权限投影",
                body: RespBody::Json(SchemaDecl::Ref("ConversationStateView")),
            },
            RespDecl {
                status: "400",
                description: "参数错误：INVALID_CONVERSATION_ID / INVALID_PERMISSION_LEVEL / INVALID_SESSION_MODE / INVALID_AGENT_ROLE / EMPTY_CONVERSATION_STATE_PATCH",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "会话不存在或已过期（CONVERSATION_NOT_FOUND）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "500",
                description: "会话存储写入失败（CONVERSATION_STORE_ERROR）：锁中毒 / SQLite 报错 / 阻塞任务崩溃。刻意不伪装成 404，否则磁盘满会被误判成「会话不存在」",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    CHAT_DECLS
}
