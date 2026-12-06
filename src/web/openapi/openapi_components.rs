//! OpenAPI `components` 对象（由 `openapi::build_openapi_spec` 组装）。
//!
//! 拆成多段 `json!` + `merge_component_objects`，降低单函数 `nloc`（`fn-nloc` 棘轮）；运行时合并为单一 object。

use serde_json::{Map, Value, json};

use super::fragment_merge::merge_object_fragments;

use super::openapi_components_user_data;

use crate::cm_api_contract::openapi::insert_adapted_schema;

fn openapi_components_schemas_from_contract() -> Value {
    Value::Object(crate::cm_api_contract::openapi::openapi_component_schemas())
}

fn openapi_components_security_schemes() -> Value {
    json!({
        "securitySchemes": {
            "bearerAuth": {
                "type": "http",
                "scheme": "bearer",
                "description": "与 `[agent].web_api_bearer_token` / `CM_WEB_API_BEARER_TOKEN` 一致；未启用服务端密钥时可为空。"
            },
            "apiKeyAuth": {
                "type": "apiKey",
                "in": "header",
                "name": "X-API-Key",
                "description": "与 `web_api_bearer_token` 相同密钥；与 Bearer 二选一即可（常见于 Dify / Open WebUI 类网关习惯）。"
            }
        }
    })
}

fn openapi_components_schemas_chat_llm_webui() -> Value {
    json!({
            "StatusResponseBody": {
                "type": "object",
                "description": "GET /status（无 view 参数）完整运行状态；字段集以后端实现为准，此处不逐项枚举",
                "additionalProperties": true
            },
    })
}

fn openapi_components_schemas_chat_core() -> Value {
    merge_object_fragments(
        "openapi components",
        "OpenAPI components/schemas",
        &[openapi_components_schemas_chat_llm_webui()],
    )
}

fn openapi_components_schemas_workspace_tasks_config() -> Value {
    json!({
            "SkillListItem": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string", "nullable": true },
                    "description": { "type": "string" },
                    "path": { "type": "string" }
                }
            },
            "SkillsListResponse": {
                "type": "object",
                "properties": {
                    "enabled": { "type": "boolean" },
                    "skills_dir": { "type": "string" },
                    "skills_user_dir": { "type": "string" },
                    "skills_system_dir": { "type": "string" },
                    "skills": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/SkillListItem" }
                    },
                    "error": { "type": "string", "nullable": true }
                }
            },
            "TaskItem": {
                "type": "object",
                "required": ["id", "title", "done"],
                "properties": {
                    "id": { "type": "string" },
                    "title": { "type": "string" },
                    "done": { "type": "boolean" }
                }
            },
            "TasksData": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "nullable": true },
                    "updated_at": { "type": "string", "nullable": true },
                    "items": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/TaskItem" }
                    }
                }
            },
    })
}

/// GitHub 只读在线模式与 Device Flow 的响应 schema。
///
/// `GithubApiResponse<T>` 把 `data` 直接 flatten 到响应根上，因此下面按摊平后的字段声明。
fn openapi_components_schemas_github() -> Value {
    json!({
        "GithubRepoContextResponse": {
            "type": "object",
            "required": ["connected", "is_git_repo", "gh_available"],
            "properties": {
                "connected": { "type": "boolean" },
                "is_git_repo": { "type": "boolean" },
                "gh_available": { "type": "boolean" },
                "repo": { "type": "string", "nullable": true },
                "url": { "type": "string", "nullable": true },
                "default_branch": { "type": "string", "nullable": true },
                "current_branch": { "type": "string", "nullable": true },
                "error": { "type": "string", "nullable": true }
            }
        },
        "GithubPrCheckItem": {
            "type": "object",
            "required": ["name", "state"],
            "properties": {
                "name": { "type": "string" },
                "state": { "type": "string" },
                "bucket": { "type": "string", "nullable": true },
                "link": { "type": "string", "nullable": true }
            }
        },
        "GithubChecksSummary": {
            "type": "object",
            "required": ["total", "passing", "failing", "pending"],
            "properties": {
                "total": { "type": "integer" },
                "passing": { "type": "integer" },
                "failing": { "type": "integer" },
                "pending": { "type": "integer" }
            }
        },
        "GithubPrCurrentChecksResponse": {
            "type": "object",
            "required": ["checks", "summary"],
            "properties": {
                "pr_number": { "type": "integer", "format": "int64", "nullable": true },
                "pr_title": { "type": "string", "nullable": true },
                "pr_url": { "type": "string", "nullable": true },
                "checks": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/GithubPrCheckItem" }
                },
                "summary": { "$ref": "#/components/schemas/GithubChecksSummary" },
                "error": { "type": "string", "nullable": true }
            }
        },
        "GithubDeviceStartResponse": {
            "type": "object",
            "required": ["user_code", "verification_uri", "verification_uri_complete", "expires_in", "interval"],
            "properties": {
                "user_code": { "type": "string" },
                "verification_uri": { "type": "string" },
                "verification_uri_complete": { "type": "string" },
                "expires_in": { "type": "integer", "format": "int64" },
                "interval": { "type": "integer", "format": "int64" }
            }
        },
        "GithubDeviceStatusResponse": {
            "type": "object",
            "required": ["state"],
            "properties": {
                "state": {
                    "type": "string",
                    "enum": ["pending", "slow_down", "success", "denied", "expired", "cancelled", "error"]
                },
                "login": { "type": "string", "nullable": true },
                "scopes": { "type": "string", "nullable": true },
                "error": { "type": "string", "nullable": true },
                "access_token": { "type": "string", "nullable": true },
                "refresh_token": { "type": "string", "nullable": true },
                "expires_in": { "type": "integer", "format": "int64", "nullable": true },
                "refresh_token_expires_in": { "type": "integer", "format": "int64", "nullable": true }
            }
        },
        "GithubTokenRefreshResponse": {
            "type": "object",
            "required": ["access_token"],
            "properties": {
                "access_token": { "type": "string" },
                "refresh_token": { "type": "string", "nullable": true },
                "expires_in": { "type": "integer", "format": "int64", "nullable": true },
                "refresh_token_expires_in": { "type": "integer", "format": "int64", "nullable": true },
                "scope": { "type": "string", "nullable": true }
            }
        }
    })
}

fn openapi_components_schemas_memory() -> Value {
    json!({
        "MemoryEntryView": {
            "type": "object",
            "required": ["id", "text", "kind", "tags", "created_at_unix"],
            "properties": {
                "id": { "type": "integer", "format": "int64" },
                "text": { "type": "string" },
                "kind": {
                    "type": "string",
                    "enum": ["turn", "explicit", "experience", "other"],
                    "description": "对外稳定枚举；不暴露内部 source_role / source_kind"
                },
                "tags": { "type": "array", "items": { "type": "string" } },
                "created_at_unix": { "type": "integer", "format": "int64" },
                "expires_at_unix": {
                    "type": "integer",
                    "format": "int64",
                    "nullable": true,
                    "description": "null 表示不过期"
                }
            }
        },
        "MemoryListResponse": {
            "type": "object",
            "required": ["conversation_id", "entries", "total", "limit", "offset", "has_more"],
            "properties": {
                "conversation_id": { "type": "string", "description": "作用域（即 scope_id）" },
                "entries": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/MemoryEntryView" }
                },
                "total": { "type": "integer", "format": "int64", "description": "过滤后（不含分页）总数" },
                "limit": { "type": "integer" },
                "offset": { "type": "integer" },
                "has_more": { "type": "boolean" }
            }
        }
    })
}

pub(super) fn openapi_components_value() -> Value {
    let schemas_merged = merge_object_fragments(
        "openapi components",
        "OpenAPI components/schemas",
        &[
            openapi_components_schemas_from_contract(),
            openapi_components_schemas_chat_core(),
            openapi_components_schemas_workspace_tasks_config(),
            openapi_components_schemas_github(),
            openapi_components_schemas_tools(),
            openapi_components_schemas_memory(),
            openapi_components_schemas_tool_jobs(),
            openapi_components_user_data::openapi_components_schemas_user_data(),
        ],
    );
    let Value::Object(sec_root) = openapi_components_security_schemes() else {
        panic!("openapi security fragment must be a JSON object");
    };
    let mut root = sec_root;
    root.insert("schemas".to_string(), schemas_merged);
    Value::Object(root)
}

fn openapi_components_schemas_tools() -> Value {
    use crate::cm_web_host::http_types::tools::{
        DynamicToolFileDetail, DynamicToolFileView, PluginsListResponse, ToolDetailView,
        ToolEnabledBody, ToolEnabledResponse, ToolListItem, ToolPolicyView, ToolSourceCounts,
        ToolsListResponse,
    };

    // 这些类型住在 `cm_web_host`（`server + web` 门控），`cm_api_contract` 属 `protocol`
    // 层、不能反向引用它们（`--no-default-features` 下模块不存在）。所以 component 在
    // **本层**注册，但适配逻辑复用 `cm_api_contract::openapi::insert_adapted_schema`，
    // 与契约层同一套 OAS 3.0 处理（issue #1566）。
    let mut map = Map::new();
    insert_adapted_schema::<ToolSourceCounts>(&mut map, "ToolSourceCounts");
    insert_adapted_schema::<ToolListItem>(&mut map, "ToolListItem");
    insert_adapted_schema::<ToolsListResponse>(&mut map, "ToolsListResponse");
    insert_adapted_schema::<ToolPolicyView>(&mut map, "ToolPolicyView");
    insert_adapted_schema::<ToolDetailView>(&mut map, "ToolDetailView");
    insert_adapted_schema::<ToolEnabledBody>(&mut map, "ToolEnabledBody");
    insert_adapted_schema::<ToolEnabledResponse>(&mut map, "ToolEnabledResponse");
    insert_adapted_schema::<DynamicToolFileView>(&mut map, "DynamicToolFileView");
    insert_adapted_schema::<PluginsListResponse>(&mut map, "PluginsListResponse");
    insert_adapted_schema::<DynamicToolFileDetail>(&mut map, "DynamicToolFileDetail");
    Value::Object(map)
}

fn openapi_components_schemas_tool_jobs() -> Value {
    json!({
        "ToolJobStatusResponseBody": {
            "type": "object",
            "required": ["tool_job_id", "status", "workspace_changed", "result_version"],
            "properties": {
                "tool_job_id": { "type": "string" },
                "status": {
                    "type": "string",
                    "enum": ["queued", "running", "succeeded", "failed", "cancelled", "timed_out"]
                },
                "exit_code": { "type": "integer", "nullable": true },
                "stdout": { "type": "string", "nullable": true },
                "stderr": { "type": "string", "nullable": true },
                "summary": { "type": "string", "nullable": true },
                "error_code": { "type": "string", "nullable": true },
                "failure_category": { "type": "string", "nullable": true },
                "workspace_changed": { "type": "boolean" },
                "result_version": { "type": "integer" }
            }
        },
        "ToolJobCancelResponseBody": {
            "type": "object",
            "required": ["tool_job_id", "status"],
            "properties": {
                "tool_job_id": { "type": "string" },
                "status": { "type": "string" }
            }
        },
        "ToolJobOutputResponseBody": {
            "type": "object",
            "required": ["tool_job_id", "status", "cursor", "truncated", "eof", "items"],
            "properties": {
                "tool_job_id": { "type": "string" },
                "status": {
                    "type": "string",
                    "enum": ["queued", "running", "succeeded", "failed", "cancelled", "timed_out"]
                },
                "cursor": { "type": "integer", "format": "int64" },
                "truncated": { "type": "boolean" },
                "eof": { "type": "boolean" },
                "items": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/ToolJobOutputItem" }
                }
            }
        },
        "ToolJobOutputItem": {
            "type": "object",
            "required": ["seq", "stream", "text"],
            "properties": {
                "seq": { "type": "integer", "format": "int64" },
                "stream": { "type": "string", "enum": ["stdout", "stderr"] },
                "text": { "type": "string" }
            }
        }
    })
}
