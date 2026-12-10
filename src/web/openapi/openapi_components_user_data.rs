//! OpenAPI `components/schemas`：`/user-data` 相关类型。

use serde_json::{Map, Value, json};

use crate::cm_api_contract::openapi::insert_adapted_schema;
use crate::cm_api_contract::sessions::PutWebSessionsBody;
use crate::user_data::{
    McpServersFilePublic, McpServersImportResponse, McpServersStatusResponse, SecretWriteBody,
    SecretsStatusResponse, WebSessionsFile, WorkspaceListEntry,
};

pub(super) fn openapi_components_schemas_user_data_derived() -> Value {
    let mut map = Map::new();
    // 嵌套类型（`SecretSlotStatus` / `SessionListRow` / `McpServerEntryPublic` /
    // `McpRemoteToolSummary` / `McpServerStatusEntry`）由 `$defs` 提升自动注册，
    // 不要重复 insert（`insert_adapted_schema` 遇重复键会 panic）。
    insert_adapted_schema::<SecretsStatusResponse>(&mut map, "SecretsStatusResponse");
    insert_adapted_schema::<SecretWriteBody>(&mut map, "SecretWriteBody");
    insert_adapted_schema::<WebSessionsFile>(&mut map, "WebSessionsFile");
    insert_adapted_schema::<PutWebSessionsBody>(&mut map, "PutWebSessionsBody");
    insert_adapted_schema::<WorkspaceListEntry>(&mut map, "WorkspaceListEntry");
    insert_adapted_schema::<McpServersFilePublic>(&mut map, "McpServersFilePublic");
    insert_adapted_schema::<McpServersImportResponse>(&mut map, "McpServersImportResponse");
    insert_adapted_schema::<McpServersStatusResponse>(&mut map, "McpServersStatusResponse");
    Value::Object(map)
}

/// 有意保持宽松的 `/user-data` 文件格式：字段集会随 Client / 后续版本演进。
pub(super) fn openapi_components_schemas_user_data_loose() -> Value {
    json!({
        "UserPrefs": {
            "type": "object",
            "description": "prefs.json（非机密壳层偏好）"
        },
        "LlmOverridesFile": {
            "type": "object",
            "description": "llm_overrides.json"
        }
    })
}
