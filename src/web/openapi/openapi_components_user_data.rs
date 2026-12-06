//! OpenAPI `components/schemas`：`/user-data` 相关类型。

use serde_json::{Value, json};

pub(super) fn openapi_components_schemas_user_data() -> Value {
    json!({
            "UserPrefs": {
                "type": "object",
                "description": "prefs.json（非机密壳层偏好）"
            },
            "LlmOverridesFile": {
                "type": "object",
                "description": "llm_overrides.json"
            },
            "SecretsStatusResponse": {
                "type": "object",
                "properties": {
                    "web_api_bearer": { "$ref": "#/components/schemas/SecretSlotStatus" }
                }
            },
            "SecretSlotStatus": {
                "type": "object",
                "properties": {
                    "set": { "type": "boolean" },
                    "suffix": { "type": "string", "nullable": true }
                }
            },
            "SecretWriteBody": {
                "type": "object",
                "properties": {
                    "api_key": { "type": "string" },
                    "token": { "type": "string" }
                }
            },
            "WebSessionsFile": {
                "type": "object",
                "properties": {
                    "schema_version": { "type": "integer" },
                    "sessions": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/SessionListRow" }
                    },
                    "active_session_id": { "type": "string", "nullable": true }
                }
            },
            "PutWebSessionsBody": {
                "type": "object",
                "properties": {
                    "sessions": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/SessionListRow" }
                    },
                    "active_session_id": { "type": "string", "nullable": true }
                }
            },
            "SessionListRow": {
                "type": "object",
                "description": "sessions 数组元素的瘦投影（存储行为 Client 全量 ChatSession，未知字段容忍）",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" },
                    "title": { "type": "string" },
                    "updated_at": { "type": "integer", "format": "int64" },
                    "pinned": { "type": "boolean" },
                    "starred": { "type": "boolean" },
                    "server_conversation_id": { "type": "string", "nullable": true },
                    "server_revision": { "type": "integer", "format": "int64", "nullable": true },
                    "workspace_root": { "type": "string", "nullable": true }
                }
            },
            "WorkspaceListEntry": {
                "type": "object",
                "properties": {
                    "hash": { "type": "string" },
                    "workspace_root": { "type": "string" }
                }
            },
            "McpServerEntryPublic": {
                "type": "object",
                "description": "MCP 服务器公开视图（命令/参数/环境变量只暴露是否存在，不回传明文）",
                "required": ["id", "name", "slug", "enabled", "has_command", "created_at_ms", "updated_at_ms"],
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "slug": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "has_command": { "type": "boolean" },
                    "has_args": { "type": "boolean" },
                    "has_env": { "type": "boolean" },
                    "has_cwd": { "type": "boolean" },
                    "has_url": { "type": "boolean" },
                    "has_headers": { "type": "boolean" },
                    "has_bearer": { "type": "boolean", "description": "系统钥匙串中是否已设置 Bearer" },
                    "created_at_ms": { "type": "integer", "format": "int64" },
                    "updated_at_ms": { "type": "integer", "format": "int64" }
                }
            },
            "McpServersFilePublic": {
                "type": "object",
                "required": ["schema_version", "global_enabled", "tool_timeout_secs", "servers"],
                "properties": {
                    "schema_version": { "type": "integer" },
                    "global_enabled": { "type": "boolean" },
                    "tool_timeout_secs": { "type": "integer", "format": "int64" },
                    "servers": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/McpServerEntryPublic" }
                    }
                }
            },
            "McpServersImportResponse": {
                "type": "object",
                "required": ["file", "imported_count", "warnings", "skipped_remote"],
                "properties": {
                    "file": { "$ref": "#/components/schemas/McpServersFilePublic" },
                    "imported_count": { "type": "integer" },
                    "warnings": { "type": "array", "items": { "type": "string" } },
                    "skipped_remote": { "type": "array", "items": { "type": "string" } }
                }
            },
            "McpRemoteToolSummary": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": { "type": "string" },
                    "description": { "type": "string", "nullable": true }
                }
            },
            "McpServerStatusEntry": {
                "type": "object",
                "required": ["id", "name", "slug", "enabled", "connected", "transport", "openai_tool_names", "remote_tools"],
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "slug": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "connected": { "type": "boolean" },
                    "transport": { "type": "string", "enum": ["stdio", "remote", "none"] },
                    "openai_tool_names": { "type": "array", "items": { "type": "string" } },
                    "remote_tools": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/McpRemoteToolSummary" }
                    },
                    "last_error": { "type": "string", "nullable": true },
                    "last_error_kind": {
                        "type": "string",
                        "nullable": true,
                        "description": "连接失败分类（如 dns / tls / unauthorized / handshake）"
                    }
                }
            },
            "McpServersStatusResponse": {
                "type": "object",
                "required": ["global_enabled", "tool_timeout_secs", "servers"],
                "properties": {
                    "global_enabled": { "type": "boolean" },
                    "tool_timeout_secs": { "type": "integer", "format": "int64" },
                    "servers": {
                        "type": "array",
                        "items": { "$ref": "#/components/schemas/McpServerStatusEntry" }
                    }
                }
            },
    })
}
