//! OpenAPI `paths` 对象（由 `openapi::build_openapi_spec` 组装）；多段 `json!` 合并，降低单函数 `nloc`。

use serde_json::{Value, json};

use super::fragment_merge::merge_object_fragments;
use super::{
    openapi_paths_chat_stream, openapi_paths_session_state, openapi_paths_user_data,
    openapi_paths_user_data_mcp,
};

fn openapi_paths_fragment_chat_core() -> Value {
    json!({
        "/chat": {
            "post": {
                "tags": ["chat"],
                "summary": "非流式对话",
                "security": super::openapi_helpers::protected_security(),
                "requestBody": {
                    "required": true,
                    "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatRequestBody" }))
                },
                "responses": {
                    "200": {
                        "description": "助手回复",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatResponseBody" }))
                    },
                    "4XX": { "description": "业务或参数错误", "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" })) },
                    "429": { "description": "进程内限流（RATE_LIMITED）", "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" })) },
                    "5XX": { "description": "服务器错误" }
                }
            }
        },
        "/chat/stream": {
            "post": {
                "tags": ["chat"],
                "summary": "SSE 流式对话",
                "description": "响应 `Content-Type: text/event-stream`；成功时响应头可含 `x-conversation-id`。事件载荷见 `docs/SSE协议.md`。",
                "security": super::openapi_helpers::protected_security(),
                "requestBody": {
                    "required": true,
                    "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatRequestBody" }))
                },
                "responses": {
                    "200": {
                        "description": "SSE 字节流",
                        "content": { "text/event-stream": { "schema": { "type": "string", "format": "binary" } } }
                    },
                    "4XX": { "description": "错误（部分场景仍为 SSE 控制面 `error` 事件）" },
                    "429": { "description": "进程内限流（RATE_LIMITED；JSON 体，非 SSE）" },
                    "5XX": { "description": "服务器错误" }
                }
            }
        }
    })
}

fn openapi_paths_fragment_chat_async() -> Value {
    json!({
        "/chat/async": {
            "post": {
                "tags": ["chat"],
                "summary": "异步非流式对话（轮询 / Webhook）",
                "description": "立即返回 job_id；执行与 POST /chat 相同 JSON 队列路径。状态仅存本进程内存，serve 重启丢失。需工具审批请用 POST /chat/stream。",
                "security": super::openapi_helpers::protected_security(),
                "requestBody": {
                    "required": true,
                    "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatAsyncRequestBody" }))
                },
                "responses": {
                    "200": {
                        "description": "已接受",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatAsyncSubmitResponseBody" }))
                    },
                    "4XX": { "description": "参数或业务错误", "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" })) },
                    "503": { "description": "队列满（QUEUE_FULL）" }
                }
            }
        },
        "/chat/jobs/{job_id}": {
            "get": {
                "tags": ["chat"],
                "summary": "查询异步对话任务状态",
                "security": super::openapi_helpers::protected_security(),
                "parameters": [
                    {
                        "name": "job_id",
                        "in": "path",
                        "required": true,
                        "schema": { "type": "integer", "format": "int64" }
                    }
                ],
                "responses": {
                    "200": {
                        "description": "任务状态",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatJobStatusResponseBody" }))
                    },
                    "404": { "description": "未知 job_id（UNKNOWN_JOB）" }
                }
            }
        }
    })
}

fn openapi_paths_fragment_chat_extras() -> Value {
    json!({
        "/chat/approval": {
            "post": {
                "tags": ["chat"],
                "summary": "工具/HTTP 审批决策",
                "security": super::openapi_helpers::protected_security(),
                "requestBody": {
                    "required": true,
                    "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatApprovalRequestBody" }))
                },
                "responses": {
                    "200": {
                        "description": "审批结果",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatApprovalResponseBody" }))
                    },
                    "400": {
                        "description": "approval_session_id 或 decision 非法（JSON ApiError）",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" }))
                    },
                    "404": {
                        "description": "审批会话不存在或已结束（JSON ApiError）",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" }))
                    },
                    "410": {
                        "description": "审批会话已关闭（JSON ApiError）",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" }))
                    }
                }
            }
        },
        "/chat/branch": {
            "post": {
                "tags": ["chat"],
                "summary": "会话分叉截断（持久化会话）",
                "security": super::openapi_helpers::protected_security(),
                "requestBody": {
                    "required": true,
                    "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatBranchRequestBody" }))
                },
                "responses": {
                    "200": {
                        "description": "截断结果",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ChatBranchResponseBody" }))
                    },
                    "400": {
                        "description": "conversation_id 非法（JSON ApiError）",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" }))
                    },
                    "404": {
                        "description": "会话不存在或已过期（JSON ApiError）",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" }))
                    },
                    "409": {
                        "description": "revision 缺失或不匹配（JSON ApiError）",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" }))
                    },
                    "422": {
                        "description": "分支点早于归档保留窗口，无法安全回放（JSON ApiError）",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ApiError" }))
                    }
                }
            }
        },
        "/conversation/messages": {
            "get": {
                "tags": ["chat"],
                "summary": "只读拉取已持久化会话消息与 revision",
                "description": "供 Web 刷新后与 `conversation_id` 对齐；不含长期记忆/变更集/首轮工作区画像注入；404 表示不存在或已过期。",
                "security": super::openapi_helpers::protected_security(),
                "parameters": [
                    {
                        "name": "conversation_id",
                        "in": "query",
                        "required": true,
                        "schema": { "type": "string" }
                    },
                    {
                        "name": "limit",
                        "in": "query",
                        "required": false,
                        "description": "分页每页条数。省略或 0 表示返回过滤后的全量（兼容旧客户端）；超过单页上限按上限截断（见 maximum）。**服务端没有默认页长**。",
                        "schema": {
                            "type": "integer",
                            // 与 `ConversationMessagesQuery::limit: Option<u32>` 对齐（u32 是 uint32，
                            // 不是 int32；同文件响应里的 `total_count` 也是 uint32）。
                            "format": "uint32",
                            "minimum": 0,
                            // 取自实现常量，避免「clamp(1, 200)」与文档各写一遍。
                            "maximum": crate::web::conversation_messages_window::MAX_CONVERSATION_MESSAGES_PAGE_LIMIT
                        }
                    },
                    {
                        "name": "before_index",
                        "in": "query",
                        "required": false,
                        "description": "取该下标之前的更早消息（窗口的右开端点）。**仅当 `limit` > 0 时生效**——`limit` 省略或为 0 时本参数被忽略；超过当前总条数时按尾部一页处理（过期游标不报错）。",
                        // 与 `ConversationMessagesQuery::before_index: Option<u32>` 对齐。
                        "schema": { "type": "integer", "format": "uint32", "minimum": 0 }
                    },
                    {
                        "name": "include_archive",
                        "in": "query",
                        "required": false,
                        "description": "为 true 时在响应 archive 字段返回该会话已归档（被移出 canonical）的原文；默认 false 不返回（保持体积与旧客户端兼容）",
                        "schema": { "type": "boolean", "default": false }
                    }
                ],
                "responses": {
                    "200": {
                        "description": "会话快照",
                        "content": super::openapi_helpers::json_content(json!({ "$ref": "#/components/schemas/ConversationMessagesResponseBody" }))
                    },
                    "400": { "description": "参数错误" },
                    "404": { "description": "会话不存在或已过期" }
                }
            }
        },
        "/conversation/{conversation_id}": {
            "delete": {
                "tags": ["chat"],
                "summary": "删除已持久化会话（幂等）",
                "description": "删除服务端会话记录；会话不存在或已过期同样返回 204。仅删服务端记录，Client 侧栏索引由其自行维护。",
                "security": super::openapi_helpers::protected_security(),
                "parameters": [
                    {
                        "name": "conversation_id",
                        "in": "path",
                        "required": true,
                        "schema": { "type": "string" },
                        "description": "与 `/chat*` 的 `x-conversation-id` 同一命名空间；仅允许字母、数字、- _ . :，长度上限 128"
                    }
                ],
                "responses": {
                    "204": { "description": "已删除（或本就不存在）" },
                    "400": { "description": "conversation_id 非法" }
                }
            }
        },
    })
}

pub(super) fn openapi_paths_value() -> Value {
    // `system` 组已迁入声明表（`web/routes/decl/system.rs`），由渲染器生成；
    // 其余分组仍是手写片段，按 `routes/` 逐批迁移（issue #1382）。
    merge_object_fragments(
        "openapi path",
        "OpenAPI path",
        &[
            super::route_render::render_route_decls(crate::web::routes::decl::system_decls()),
            openapi_paths_fragment_chat_core(),
            openapi_paths_chat_stream::openapi_paths_fragment_chat_stream_cancel(),
            openapi_paths_fragment_chat_async(),
            openapi_paths_fragment_chat_extras(),
            super::route_render::render_route_decls(crate::web::routes::decl::uploads_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::workspace_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::skills_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::github_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::tasks_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::config_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::memory_decls()),
            openapi_paths_session_state::openapi_paths_fragment_conversation_state(),
            super::route_render::render_route_decls(crate::web::routes::decl::tool_job_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::tools_decls()),
            openapi_paths_user_data::openapi_paths_fragment_user_data(),
            openapi_paths_user_data_mcp::openapi_paths_fragment_user_data_mcp(),
        ],
    )
}
