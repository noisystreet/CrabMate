//! OpenAPI `components` 对象（由 `openapi::build_openapi_spec` 组装）。
//!
//! 拆成多段 `json!` + `merge_component_objects`，降低单函数 `nloc`（`fn-nloc` 棘轮）；运行时合并为单一 object。

use serde_json::{Value, json};

use super::fragment_merge::merge_object_fragments;

use super::openapi_components_user_data;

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
            "WorkspaceEntry": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "is_dir": { "type": "boolean" }
                }
            },
            "WorkspaceResponse": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "entries": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/WorkspaceEntry" }
                    },
                    "error": { "type": "string", "nullable": true }
                }
            },
            "WorkspaceSetBody": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "nullable": true },
                    "project": { "type": "string", "nullable": true }
                }
            },
            "WorkspacePickResponse": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "nullable": true }
                }
            },
            "WorkspaceSearchBody": {
                "type": "object",
                "required": ["pattern"],
                "properties": {
                    "pattern": { "type": "string" },
                    "path": { "type": "string" },
                    "max_results": { "type": "integer" },
                    "case_insensitive": { "type": "boolean" },
                    "ignore_hidden": { "type": "boolean" }
                }
            },
            "WorkspaceSearchResponse": {
                "type": "object",
                "properties": {
                    "output": { "type": "string" },
                    "error": { "type": "string", "nullable": true }
                }
            },
            "WorkspaceProfileResponse": {
                "type": "object",
                "properties": {
                    "markdown": { "type": "string" },
                    "error": { "type": "string", "nullable": true }
                }
            },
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
            "WorkspaceChangelogResponse": {
                "type": "object",
                "properties": {
                    "revision": { "type": "integer", "format": "int64" },
                    "markdown": { "type": "string" },
                    "error": { "type": "string", "nullable": true }
                }
            },
            "WorkspaceFileMoveBody": {
                "type": "object",
                "required": ["from", "to"],
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "overwrite": { "type": "boolean" },
                    "conversation_id": { "type": "string" }
                }
            },
            "WorkspaceFileWriteBody": {
                "type": "object",
                "required": ["path", "content"],
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" },
                    "create_only": { "type": "boolean" },
                    "update_only": { "type": "boolean" },
                    "create_directory": { "type": "boolean", "description": "为 true 时在 path 创建目录（content 须为空）" },
                    "parents": { "type": "boolean", "description": "create_directory 时递归创建父目录" }
                }
            },
            "WorkspaceFileWriteResponse": {
                "type": "object",
                "properties": {
                    "error": { "type": "string", "nullable": true }
                }
            },
            "WorkspaceFileDeleteResponse": {
                "type": "object",
                "properties": {
                    "error": { "type": "string", "nullable": true, "description": "单路径删除或整批校验失败时的错误信息；批量部分失败时为空（看 failed）" },
                    "deleted": { "type": "array", "items": { "type": "string" }, "description": "批量删除成功删除的相对路径（单路径删除时为空数组）" },
                    "failed": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/WorkspaceFileDeleteFailure" },
                        "description": "批量删除失败项（非空时 error 为空）"
                    }
                }
            },
            "WorkspaceFileDeleteFailure": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "error": { "type": "string" }
                }
            },
            "WorkspaceDirCreateBody": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "parents": { "type": "boolean" },
                    "delete": { "type": "boolean", "description": "为 true 时删除目录（须 confirm=true；非空目录须 recursive=true）" },
                    "confirm": { "type": "boolean" },
                    "recursive": { "type": "boolean" }
                }
            },
            "WorkspaceDirCreateResponse": {
                "type": "object",
                "properties": {
                    "error": { "type": "string", "nullable": true }
                }
            },
            "WorkspaceDirDeleteResponse": {
                "type": "object",
                "properties": {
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

/// `GET /workspace/git` 的响应 schema。
///
/// 单独成函数：`openapi_components_schemas_workspace_tasks_config` 已接近 fn nloc ≤ 200 的门禁，
/// 再塞进去会直接顶到上限。
fn openapi_components_schemas_workspace_git() -> Value {
    json!({
        "WorkspaceGitStatusResponse": {
            "type": "object",
            "required": ["state", "untracked_mode", "computed_at_unix", "source"],
            "properties": {
                "state": {
                    "type": "string",
                    "enum": ["ok", "not_a_repo", "git_unavailable", "failed"]
                },
                "reason_code": { "type": "string" },
                "message": { "type": "string" },
                "head": {
                    "type": "object",
                    "required": ["kind"],
                    "properties": {
                        "kind": { "type": "string", "enum": ["branch", "detached"] },
                        "name": { "type": "string" },
                        "oid": { "type": "string", "nullable": true }
                    }
                },
                "upstream": { "type": "string", "nullable": true },
                "ahead": { "type": "integer", "nullable": true },
                "behind": { "type": "integer", "nullable": true },
                "dirty": { "type": "boolean" },
                "counts": {
                    "type": "object",
                    "required": ["staged", "unstaged", "untracked", "conflicted", "total"],
                    "properties": {
                        "staged": { "type": "integer" },
                        "unstaged": { "type": "integer" },
                        "untracked": { "type": "integer" },
                        "conflicted": { "type": "integer" },
                        "total": { "type": "integer" }
                    }
                },
                "files": {
                    "type": "object",
                    "required": ["items", "truncated", "limit"],
                    "description": "未提交改动的文件清单；仅 ?files=true 且 state=ok 时出现，\\
                                  字段缺失即「本次没要列表 / 没有列表可给」",
                    "properties": {
                        "items": {
                            "type": "array",
                            "items": { "$ref": "#/components/schemas/WorkspaceGitFileEntry" }
                        },
                        "truncated": {
                            "type": "boolean",
                            "description": "为真时 items 只是前 limit 条，counts.total 才是全量"
                        },
                        "limit": { "type": "integer" }
                    }
                },
                "untracked_mode": {
                    "type": "string",
                    "enum": ["folded"],
                    "description": "本轮取数口径；当前恒为 folded，\\
                                  将来若出 --untracked-files=all 会新增取值且 counts 语义随之改变"
                },
                "computed_at_unix": { "type": "integer", "format": "int64" },
                "source": { "type": "string", "enum": ["probe", "cache", "stale_cache"] }
            }
        },
        "WorkspaceGitFileEntry": {
            "type": "object",
            "required": ["path", "kind", "staged", "unstaged", "untracked", "conflicted"],
            "description": "一条未提交改动 = 一条 porcelain v2 记录；四个布尔与 counts 四桶一一对应",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "工作区根相对路径，从不带引号或转义；折叠目录的尾斜杠已去掉"
                },
                "kind": { "type": "string", "enum": ["file", "dir"] },
                "staged": { "type": "boolean" },
                "unstaged": { "type": "boolean" },
                "untracked": { "type": "boolean" },
                "conflicted": { "type": "boolean" }
            }
        }
    })
}

/// 工作区项目池与文件读取的响应/请求体 schema。
///
/// 这些类型在 `cm_api_contract::workspace` 里尚未派生 `JsonSchema`，故按实现形状手写；
/// 字段与 serde 的 `skip_serializing_if` 保持一致（可选字段不进 `required`）。
fn openapi_components_schemas_workspace_projects() -> Value {
    json!({
        "WorkspaceSetResponse": {
            "type": "object",
            "required": ["ok"],
            "properties": {
                "ok": { "type": "boolean" },
                "path": {
                    "type": "string",
                    "description": "成功时为规范化的绝对路径；显式复位为空串"
                },
                "code": {
                    "type": "string",
                    "description": "失败时的机器可读错误码（如 WORKSPACE_ALREADY_SET）"
                },
                "error": { "type": "string", "description": "失败时的用户可读错误信息" }
            }
        },
        "WorkspaceProjectsListResponse": {
            "type": "object",
            "required": ["enabled"],
            "properties": {
                "enabled": { "type": "boolean", "description": "是否配置了 web_workspace_pool" },
                "pool_path": { "type": "string", "nullable": true },
                "projects": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "项目池内的目录名；为空时整个字段省略"
                }
            }
        },
        "WorkspaceProjectPostBody": {
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": { "type": "string", "description": "项目名（项目池内的目录名）" },
                "create": {
                    "type": "boolean",
                    "default": false,
                    "description": "为 true 且目录不存在时创建；默认 false 仅切换到已存在项目"
                }
            }
        },
        "WorkspaceProjectPostResponse": {
            "type": "object",
            "required": ["ok", "name", "path"],
            "properties": {
                "ok": { "type": "boolean" },
                "name": { "type": "string" },
                "path": {
                    "type": "string",
                    "description": "成功时为规范化的项目绝对路径；失败时为空串"
                },
                "error": { "type": "string", "description": "失败时的用户可读错误信息" }
            }
        },
        "WorkspaceFileReadResponse": {
            "type": "object",
            "required": ["content"],
            "properties": {
                "content": { "type": "string", "description": "文件文本内容（按 encoding 解码）" },
                "error": { "type": "string", "description": "读取或解码失败时的错误信息" }
            }
        }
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
            openapi_components_schemas_workspace_git(),
            openapi_components_schemas_workspace_projects(),
            openapi_components_schemas_github(),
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
