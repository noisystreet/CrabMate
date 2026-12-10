//! OpenAPI `components` 对象（由 `openapi::build_openapi_spec` 组装）。
//!
//! 拆成多段 `json!` + `merge_object_fragments`，降低单函数 `nloc`（`fn-nloc` 棘轮）；运行时合并为单一 object。

use serde_json::{Map, Value, json};
#[cfg(test)]
use std::collections::BTreeSet;

use super::fragment_merge::merge_object_fragments;

use super::openapi_components_user_data;

use crate::cm_api_contract::openapi::insert_adapted_schema;

/// 有意保持宽松、**不**逐字段派生的 component。
///
/// 新增手写 schema 必须先在这里登记，否则 `component_schemas_are_derived_or_loose` 会失败；
/// 登记时须确认「类型本身是开放对象」，而不是省事跳过派生。
#[cfg(test)]
pub(super) const INTENTIONALLY_LOOSE_SCHEMAS: &[&str] =
    &["StatusResponseBody", "UserPrefs", "LlmOverridesFile"];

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

fn openapi_components_schemas_workspace_tasks_config() -> Value {
    use crate::cm_tool_fs::tasks_side::{TaskItem, TasksData};
    use crate::cm_web_host::http_types::skills::{SkillListItem, SkillsListResponse};

    let mut map = Map::new();
    insert_adapted_schema::<SkillListItem>(&mut map, "SkillListItem");
    insert_adapted_schema::<SkillsListResponse>(&mut map, "SkillsListResponse");
    insert_adapted_schema::<TaskItem>(&mut map, "TaskItem");
    insert_adapted_schema::<TasksData>(&mut map, "TasksData");
    Value::Object(map)
}

/// GitHub 只读在线模式与 Device Flow 的响应 schema。
///
/// `GithubApiResponse<T>` 把 `data` 直接 flatten 到响应根上；schemars 产物是
/// `allOf: [{$ref: <data>}]` + `properties.error`，与摊平形状语义等价。
fn openapi_components_schemas_github() -> Value {
    use crate::cm_tools::tools::{GithubPrCurrentChecksData, GithubRepoContextData};
    use crate::cm_web_host::http_types::github::GithubApiResponse;
    use crate::web::github::{DeviceStartResponse, DeviceStatusResponse, TokenRefreshResponse};

    let mut map = Map::new();
    insert_adapted_schema::<GithubApiResponse<GithubRepoContextData>>(
        &mut map,
        "GithubRepoContextResponse",
    );
    insert_adapted_schema::<GithubApiResponse<GithubPrCurrentChecksData>>(
        &mut map,
        "GithubPrCurrentChecksResponse",
    );
    insert_adapted_schema::<DeviceStartResponse>(&mut map, "GithubDeviceStartResponse");
    insert_adapted_schema::<DeviceStatusResponse>(&mut map, "GithubDeviceStatusResponse");
    insert_adapted_schema::<TokenRefreshResponse>(&mut map, "GithubTokenRefreshResponse");
    Value::Object(map)
}

fn openapi_components_schemas_memory() -> Value {
    use crate::web::http_types::memory::{MemoryEntryView, MemoryListResponse};

    let mut map = Map::new();
    insert_adapted_schema::<MemoryEntryView>(&mut map, "MemoryEntryView");
    insert_adapted_schema::<MemoryListResponse>(&mut map, "MemoryListResponse");
    Value::Object(map)
}

/// 由 serde 类型派生（`insert_adapted_schema`）的 component 片段。
fn openapi_components_schemas_derived() -> Value {
    merge_object_fragments(
        "openapi components",
        "OpenAPI components/schemas",
        &[
            openapi_components_schemas_from_contract(),
            openapi_components_schemas_workspace_tasks_config(),
            openapi_components_schemas_github(),
            openapi_components_schemas_tools(),
            openapi_components_schemas_memory(),
            openapi_components_user_data::openapi_components_schemas_user_data_derived(),
        ],
    )
}

/// 仍由手写 `json!` 提供的 component 片段；最终应只剩 [`INTENTIONALLY_LOOSE_SCHEMAS`]。
fn openapi_components_schemas_handwritten() -> Value {
    merge_object_fragments(
        "openapi components",
        "OpenAPI components/schemas",
        &[
            openapi_components_schemas_chat_llm_webui(),
            openapi_components_user_data::openapi_components_schemas_user_data_loose(),
        ],
    )
}

#[cfg(test)]
fn schema_names(fragment: &Value) -> BTreeSet<String> {
    fragment
        .as_object()
        .expect("OpenAPI components/schemas fragment must be a JSON object")
        .keys()
        .cloned()
        .collect()
}

/// 派生注册产生的 component 名（含 `$defs` 提升项），供来源分类测试比对。
#[cfg(test)]
pub(super) fn derived_component_schema_names() -> BTreeSet<String> {
    schema_names(&openapi_components_schemas_derived())
}

/// 手写 `json!` 产生的 component 名，供来源分类测试比对。
#[cfg(test)]
pub(super) fn handwritten_component_schema_names() -> BTreeSet<String> {
    schema_names(&openapi_components_schemas_handwritten())
}

pub(super) fn openapi_components_value() -> Value {
    let schemas_merged = merge_object_fragments(
        "openapi components",
        "OpenAPI components/schemas",
        &[
            openapi_components_schemas_derived(),
            openapi_components_schemas_handwritten(),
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
