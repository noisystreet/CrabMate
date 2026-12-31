//! OpenAPI `components.schemas`：从 `schemars` 生成并适配为 **OpenAPI 3.0** 形状。
//!
//! schemars 默认 JSON Schema 含 `$schema` / `$defs` / `type: [T,"null"]` / `items: true` 等，
//! 不能直接塞进本仓库声明的 OAS 3.0.3 `components.schemas`。

use schemars::JsonSchema;
use serde_json::{Map, Value, json};

use crate::cm_api_contract::api::{
    ApiError, ConfigReloadResponseBody, DeleteUploadsBody, DeleteUploadsResponseBody,
    SessionConversationStoreRequestBody, UploadResponseBody, UploadedFileInfo,
};
use crate::cm_api_contract::chat::{
    ChatApprovalRequestBody, ChatApprovalResponseBody, ChatAsyncRequestBodyOpenApi,
    ChatAsyncSubmitResponseBody, ChatBranchRequestBody, ChatBranchResponseBody,
    ChatJobStatusResponseBody, ChatRequestBodyWire, ChatResponseBody, ClientLlmBody,
    ConversationMessagesResponseBodyOpenApi, ExecutorLlmBody, StreamResumeBody,
};
use crate::cm_api_contract::conversation_title::{ConversationTitlePatch, ConversationTitleView};
use crate::cm_api_contract::health::HealthReportView;
use crate::cm_api_contract::permission::PermissionView;
use crate::cm_api_contract::session_state::{ConversationStatePatch, ConversationStateView};
use crate::cm_api_contract::status::StatusShellView;
use crate::cm_api_contract::tool_jobs::{
    ToolJobCancelResponseBody, ToolJobOutputItem, ToolJobOutputResponseBody,
    ToolJobStatusResponseBody,
};
use crate::cm_api_contract::web_ui::WebUiConfigResponse;
use crate::cm_api_contract::workspace::{
    WorkspaceChangelogDiffResponse, WorkspaceChangelogResponse, WorkspaceChangelogRestoreBody,
    WorkspaceChangelogRestoreResponse, WorkspaceDirCreateBody, WorkspaceDirCreateResponse,
    WorkspaceDirDeleteResponse, WorkspaceFileDeleteResponse, WorkspaceFileMoveBody,
    WorkspaceFileReadResponse, WorkspaceFileWriteBody, WorkspaceFileWriteResponse,
    WorkspaceGitCommitBody, WorkspaceGitCommitResponse, WorkspaceGitStageBody,
    WorkspaceGitStageResponse, WorkspaceGitStatusResponse, WorkspacePickResponse,
    WorkspaceProfileResponse, WorkspaceProjectPostBody, WorkspaceProjectPostResponse,
    WorkspaceProjectsListResponse, WorkspaceResponse, WorkspaceSearchBody, WorkspaceSearchResponse,
    WorkspaceSetBody, WorkspaceSetResponse,
};

fn schema_value_raw<T: JsonSchema>() -> Value {
    let root = schemars::schema_for!(T);
    serde_json::to_value(root).expect("schema serializes")
}

/// 剥掉根上的 `$defs`，返回 (本体 schema, defs map)。
fn peel_defs(mut root: Value) -> (Value, Map<String, Value>) {
    let mut defs = Map::new();
    if let Value::Object(ref mut obj) = root {
        obj.remove("$schema");
        if let Some(Value::Object(d)) = obj.remove("$defs") {
            defs = d;
        }
        // 部分生成器用 `definitions`
        if let Some(Value::Object(d)) = obj.remove("definitions") {
            for (k, v) in d {
                defs.entry(k).or_insert(v);
            }
        }
    }
    (root, defs)
}

fn adapt_type_null_array(map: &mut Map<String, Value>) {
    let Some(Value::Array(types)) = map.get("type").cloned() else {
        return;
    };
    let mut non_null = Vec::new();
    let mut has_null = false;
    for t in types {
        if t.as_str() == Some("null") {
            has_null = true;
        } else {
            non_null.push(t);
        }
    }
    if !has_null {
        return;
    }
    match non_null.len() {
        0 => {
            map.insert("type".into(), Value::String("object".into()));
        }
        1 => {
            map.insert("type".into(), non_null.pop().expect("len 1"));
        }
        _ => {
            map.insert("type".into(), Value::Array(non_null));
        }
    }
    map.insert("nullable".into(), Value::Bool(true));
}

/// `anyOf: [X, {type:"null"}]` → `nullable: true` + `allOf: [X]`。
///
/// schemars 对 `Option<结构体/枚举>` 生成这种形态；OAS 3.0 没有 `type: "null"`，
/// 且 `$ref` 不能与 `nullable` 并列（同级键会被忽略），故用单元素 `allOf` 包一层。
fn adapt_any_of_null(map: &mut Map<String, Value>) {
    let Some(Value::Array(branches)) = map.get("anyOf").cloned() else {
        return;
    };
    let mut non_null = Vec::new();
    let mut has_null = false;
    for branch in branches {
        if branch
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "null")
        {
            has_null = true;
        } else {
            non_null.push(branch);
        }
    }
    if !has_null {
        return;
    }
    map.remove("anyOf");
    map.insert("nullable".into(), Value::Bool(true));
    match non_null.len() {
        0 => {
            map.insert("type".into(), Value::String("object".into()));
        }
        1 => {
            map.insert("allOf".into(), Value::Array(non_null));
        }
        _ => {
            map.insert("anyOf".into(), Value::Array(non_null));
        }
    }
}

fn adapt_bare_value_property(map: &mut Map<String, Value>) {
    if map.contains_key("type")
        || map.contains_key("$ref")
        || map.contains_key("anyOf")
        || map.contains_key("oneOf")
        || map.contains_key("allOf")
        || map.contains_key("properties")
        || map.contains_key("items")
    {
        return;
    }
    if !(map.contains_key("description") || map.contains_key("default")) {
        return;
    }
    map.insert("type".into(), Value::String("object".into()));
    map.insert("additionalProperties".into(), Value::Bool(true));
}

/// OAS 3.0 没有 `const`（JSON Schema 2019+ 才有）；单值等价为 `enum: [value]`。
fn adapt_const(map: &mut Map<String, Value>) {
    if let Some(value) = map.remove("const") {
        map.insert("enum".into(), Value::Array(vec![value]));
    }
}

fn adapt_items_true(map: &mut Map<String, Value>) {
    if matches!(map.get("items"), Some(Value::Bool(true))) {
        map.insert(
            "items".into(),
            json!({
                "type": "object",
                "additionalProperties": true
            }),
        );
    }
}

/// `default: null` 必须配 `nullable: true`。
///
/// OAS 3.0 要求 `default` **符合同级 `type`**：`{"type":"object","default":null}` 是非法
/// schema（`null` 不是 object），`openapi-spec-validator` 直接判整份文档 INVALID。
/// schemars 对 `#[serde(default)]` 的 `serde_json::Value` 字段就会写 `default: null`
/// （`Value::default()` 是 `Null`）；走 `anyOf: [T, null]` 的字段已由
/// [`adapt_any_of_null`] 补过 `nullable`，这里兜住其余形态（`schema_with` 自定义、
/// 裸对象等）。反方向由 `web::openapi::tests::null_default_is_always_nullable` 钉住。
fn adapt_null_default(map: &mut Map<String, Value>) {
    if matches!(map.get("default"), Some(Value::Null)) && !map.contains_key("nullable") {
        map.insert("nullable".into(), Value::Bool(true));
    }
}

/// `{ "$ref": X, <其它键> }` → `{ "allOf": [{ "$ref": X }], <其它键> }`。
///
/// OAS 3.0（JSON Reference 语义）里 `$ref` 的兄弟键**一律被忽略**，而 schemars 会给
/// 「带 doc 注释的 `Option<结构体/枚举>` 字段」生成 `$ref` + `description`——不搬进
/// `allOf`，这些字段说明在 Swagger UI 与代码生成器里就静默消失。
///
/// 与 [`adapt_any_of_null`] 同一个套路：`$ref` 通过与它并列的键表达约束时必须包一层。
/// 反方向由 `web::openapi::tests::no_ref_has_sibling_keys` 钉住（漏了会红）。
fn adapt_ref_siblings(map: &mut Map<String, Value>) {
    if map.len() < 2 {
        return;
    }
    let Some(reference) = map.remove("$ref") else {
        return;
    };
    // 内层 `$ref` 仍会被 adapt_node 的递归走到，`#/$defs/` 前缀在那里统一改写
    // （有 `ref_siblings_become_all_of_and_keep_defs_rewrite` 钉住这个顺序依赖）。
    //
    // 用 entry 而不是 `insert`：直接 insert 会**静默覆盖**已有的 `allOf`，
    // 把原来的约束丢掉——宁可显式 `unreachable!` 也不做无声的减法。
    let entry = map
        .entry("allOf")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Value::Array(items) = entry else {
        unreachable!("allOf from schemars is always an array");
    };
    items.insert(0, json!({ "$ref": reference }));
}

/// `properties` 的**容器不是 schema**：只适配它的每个值。
///
/// 不把这一步分开会踩 [`adapt_bare_value_property`] 的启发式：它见到「有 `description` /
/// `default` 键、且无 type/$ref/anyOf/oneOf/allOf/properties/items 的 object」就当**裸值属性**
/// 补 `type: object` + `additionalProperties: true`。而 `properties` 容器只要含一个名为
/// `description`（或 `default`）的字段——几乎每个响应都有——就会被误判，凭空长出
/// `properties.type` / `properties.additionalProperties` 两个**假字段**，
/// `openapi-spec-validator` 会因此判整份文档 INVALID。
///
/// 抑制它的是 issue #1566：把 `tools` 响应改成派生 `JsonSchema` 后，第一次出现带
/// `description` 字段的派生 schema 就复现了同一个坑。
fn adapt_property_schemas(node: &mut Value) {
    match node {
        // 容器：逐个属性 schema 适配，容器自身不动。
        Value::Object(props) => {
            for schema in props.values_mut() {
                adapt_node(schema);
            }
        }
        // `properties` 不是 object（理论上不会出现）：按普通 schema 处理，别静默跳过。
        other => adapt_node(other),
    }
}

/// `type: [T, "null"]` → `type: T` + `nullable: true`；`items: true` → 开放 object。
fn adapt_node(node: &mut Value) {
    match node {
        Value::Object(map) => {
            adapt_const(map);
            adapt_items_true(map);
            adapt_type_null_array(map);
            adapt_any_of_null(map);
            adapt_bare_value_property(map);
            adapt_null_default(map);
            adapt_ref_siblings(map);
            for (k, v) in map.iter_mut() {
                if k == "$ref" {
                    if let Some(s) = v.as_str() {
                        *v = Value::String(rewrite_ref(s));
                    }
                } else if k == "properties" {
                    adapt_property_schemas(v);
                } else {
                    adapt_node(v);
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                adapt_node(v);
            }
        }
        _ => {}
    }
}

fn rewrite_ref(r: &str) -> String {
    if let Some(name) = r.strip_prefix("#/$defs/") {
        return format!("#/components/schemas/{name}");
    }
    if let Some(name) = r.strip_prefix("#/definitions/") {
        return format!("#/components/schemas/{name}");
    }
    r.to_string()
}

/// 把一个 `JsonSchema` 类型按 OAS 3.0 适配后写入 `out`（含 hoist 嵌套 `$defs`）。
///
/// `pub(crate)` 是给 web 层用的：`tools` 组的线契约类型住在
/// [`crate::cm_web_host::http_types::tools`]（`server + web` 门控），
/// 而本模块属 `protocol` 层、**不能**反向引用它（否则 `--no-default-features` 构建
/// 下模块不存在）。所以由 `web/openapi/openapi_components.rs` 在 web 层注册这些
/// component，但复用这里的同一套适配逻辑，避免两份 OpenAPI 3.0 适配实现。
pub(crate) fn insert_adapted_schema<T: JsonSchema>(out: &mut Map<String, Value>, name: &str) {
    let raw = schema_value_raw::<T>();
    let (mut body, nested_defs) = peel_defs(raw);
    adapt_node(&mut body);
    for (def_name, def_raw) in nested_defs {
        let (mut peeled, inner) = peel_defs(def_raw);
        for (ik, mut iv) in inner {
            adapt_node(&mut iv);
            out.entry(ik).or_insert(iv);
        }
        adapt_node(&mut peeled);
        out.entry(def_name).or_insert(peeled);
    }
    if out.insert(name.to_string(), body).is_some() {
        panic!("duplicate OpenAPI schema key while building contract schemas: {name}");
    }
}

/// 由契约类型生成的 OpenAPI 3.0 schema 对象（键为 schema 名称）。
pub fn openapi_component_schemas() -> Map<String, Value> {
    let mut map = Map::new();
    insert_adapted_schema::<ApiError>(&mut map, "ApiError");
    insert_adapted_schema::<ClientLlmBody>(&mut map, "ClientLlmBody");
    insert_adapted_schema::<ExecutorLlmBody>(&mut map, "ExecutorLlmBody");
    insert_adapted_schema::<StreamResumeBody>(&mut map, "StreamResumeBody");
    insert_adapted_schema::<ChatRequestBodyWire>(&mut map, "ChatRequestBody");
    insert_adapted_schema::<ChatAsyncRequestBodyOpenApi>(&mut map, "ChatAsyncRequestBody");
    insert_adapted_schema::<ChatResponseBody>(&mut map, "ChatResponseBody");
    insert_adapted_schema::<ChatAsyncSubmitResponseBody>(&mut map, "ChatAsyncSubmitResponseBody");
    insert_adapted_schema::<ChatJobStatusResponseBody>(&mut map, "ChatJobStatusResponseBody");
    insert_adapted_schema::<ChatApprovalRequestBody>(&mut map, "ChatApprovalRequestBody");
    insert_adapted_schema::<ChatApprovalResponseBody>(&mut map, "ChatApprovalResponseBody");
    insert_adapted_schema::<ChatBranchRequestBody>(&mut map, "ChatBranchRequestBody");
    insert_adapted_schema::<ChatBranchResponseBody>(&mut map, "ChatBranchResponseBody");
    insert_adapted_schema::<ConversationMessagesResponseBodyOpenApi>(
        &mut map,
        "ConversationMessagesResponseBody",
    );
    insert_adapted_schema::<ConfigReloadResponseBody>(&mut map, "ConfigReloadResponseBody");
    insert_adapted_schema::<UploadedFileInfo>(&mut map, "UploadedFileInfo");
    insert_adapted_schema::<UploadResponseBody>(&mut map, "UploadResponseBody");
    insert_adapted_schema::<DeleteUploadsBody>(&mut map, "DeleteUploadsBody");
    insert_adapted_schema::<DeleteUploadsResponseBody>(&mut map, "DeleteUploadsResponseBody");
    insert_adapted_schema::<SessionConversationStoreRequestBody>(
        &mut map,
        "SessionConversationStoreRequestBody",
    );
    insert_adapted_schema::<WebUiConfigResponse>(&mut map, "WebUiConfigResponse");
    insert_adapted_schema::<StatusShellView>(&mut map, "StatusShellView");
    insert_adapted_schema::<ToolJobStatusResponseBody>(&mut map, "ToolJobStatusResponseBody");
    insert_adapted_schema::<ToolJobCancelResponseBody>(&mut map, "ToolJobCancelResponseBody");
    // `ToolJobOutputItem` 先注册：`ToolJobOutputResponseBody.items` 的 `$defs` 提升会复用它。
    insert_adapted_schema::<ToolJobOutputItem>(&mut map, "ToolJobOutputItem");
    insert_adapted_schema::<ToolJobOutputResponseBody>(&mut map, "ToolJobOutputResponseBody");
    insert_adapted_schema::<PermissionView>(&mut map, "PermissionView");
    insert_adapted_schema::<ConversationStatePatch>(&mut map, "ConversationStatePatch");
    insert_adapted_schema::<ConversationStateView>(&mut map, "ConversationStateView");
    insert_adapted_schema::<ConversationTitlePatch>(&mut map, "ConversationTitlePatch");
    insert_adapted_schema::<ConversationTitleView>(&mut map, "ConversationTitleView");
    insert_adapted_schema::<HealthReportView>(&mut map, "HealthReportView");
    insert_adapted_schema::<WorkspaceResponse>(&mut map, "WorkspaceResponse");
    insert_adapted_schema::<WorkspaceSetBody>(&mut map, "WorkspaceSetBody");
    insert_adapted_schema::<WorkspaceSetResponse>(&mut map, "WorkspaceSetResponse");
    insert_adapted_schema::<WorkspacePickResponse>(&mut map, "WorkspacePickResponse");
    insert_adapted_schema::<WorkspaceProjectsListResponse>(
        &mut map,
        "WorkspaceProjectsListResponse",
    );
    insert_adapted_schema::<WorkspaceProjectPostBody>(&mut map, "WorkspaceProjectPostBody");
    insert_adapted_schema::<WorkspaceProjectPostResponse>(&mut map, "WorkspaceProjectPostResponse");
    insert_adapted_schema::<WorkspaceSearchBody>(&mut map, "WorkspaceSearchBody");
    insert_adapted_schema::<WorkspaceSearchResponse>(&mut map, "WorkspaceSearchResponse");
    insert_adapted_schema::<WorkspaceProfileResponse>(&mut map, "WorkspaceProfileResponse");
    insert_adapted_schema::<WorkspaceFileReadResponse>(&mut map, "WorkspaceFileReadResponse");
    insert_adapted_schema::<WorkspaceFileWriteBody>(&mut map, "WorkspaceFileWriteBody");
    insert_adapted_schema::<WorkspaceFileWriteResponse>(&mut map, "WorkspaceFileWriteResponse");
    insert_adapted_schema::<WorkspaceFileDeleteResponse>(&mut map, "WorkspaceFileDeleteResponse");
    insert_adapted_schema::<WorkspaceDirCreateBody>(&mut map, "WorkspaceDirCreateBody");
    insert_adapted_schema::<WorkspaceDirCreateResponse>(&mut map, "WorkspaceDirCreateResponse");
    insert_adapted_schema::<WorkspaceDirDeleteResponse>(&mut map, "WorkspaceDirDeleteResponse");
    insert_adapted_schema::<WorkspaceFileMoveBody>(&mut map, "WorkspaceFileMoveBody");
    insert_adapted_schema::<WorkspaceChangelogResponse>(&mut map, "WorkspaceChangelogResponse");
    insert_adapted_schema::<WorkspaceChangelogDiffResponse>(
        &mut map,
        "WorkspaceChangelogDiffResponse",
    );
    insert_adapted_schema::<WorkspaceChangelogRestoreBody>(
        &mut map,
        "WorkspaceChangelogRestoreBody",
    );
    insert_adapted_schema::<WorkspaceChangelogRestoreResponse>(
        &mut map,
        "WorkspaceChangelogRestoreResponse",
    );
    insert_adapted_schema::<WorkspaceGitStatusResponse>(&mut map, "WorkspaceGitStatusResponse");
    insert_adapted_schema::<WorkspaceGitStageBody>(&mut map, "WorkspaceGitStageBody");
    insert_adapted_schema::<WorkspaceGitStageResponse>(&mut map, "WorkspaceGitStageResponse");
    insert_adapted_schema::<WorkspaceGitCommitBody>(&mut map, "WorkspaceGitCommitBody");
    insert_adapted_schema::<WorkspaceGitCommitResponse>(&mut map, "WorkspaceGitCommitResponse");
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_api_contract::chat::{ConversationLayoutMeta, ConversationMessagesResponseBody};

    #[test]
    fn openapi_schemas_include_core_chat_and_status() {
        let schemas = openapi_component_schemas();
        for key in [
            "StatusShellView",
            "HealthReportView",
            "HealthCheckItemView",
            "ApiError",
            "ClientLlmBody",
            "ChatRequestBody",
            "ChatAsyncRequestBody",
            "ConversationMessagesResponseBody",
            "WebUiConfigResponse",
            "DeleteUploadsBody",
        ] {
            assert!(schemas.contains_key(key), "missing schema {key}");
        }
    }

    #[test]
    fn workspace_schemas_come_from_contract_types() {
        let schemas = openapi_component_schemas();
        for key in [
            "WorkspaceSetResponse",
            "WorkspaceGitStatusResponse",
            "WorkspaceGitHead",
            "WorkspaceGitFileEntry",
            "WorkspaceFileDeleteResponse",
        ] {
            assert!(schemas.contains_key(key), "missing schema {key}");
        }
        let head = &schemas["WorkspaceGitHead"];
        let one_of = head
            .get("oneOf")
            .and_then(|v| v.as_array())
            .expect("WorkspaceGitHead oneOf");
        let kinds: Vec<_> = one_of
            .iter()
            .filter_map(|branch| branch.pointer("/properties/kind/enum/0"))
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(kinds, vec!["branch", "detached"]);
        let set = &schemas["WorkspaceSetResponse"];
        assert_eq!(
            set.pointer("/required/0").and_then(|v| v.as_str()),
            Some("ok")
        );
    }

    #[test]
    fn chat_request_body_schema_requires_message() {
        let schemas = openapi_component_schemas();
        let chat = schemas
            .get("ChatRequestBody")
            .expect("ChatRequestBody schema");
        let required = chat
            .pointer("/required")
            .and_then(|v| v.as_array())
            .expect("required array");
        assert!(
            required.iter().any(|v| v.as_str() == Some("message")),
            "ChatRequestBody must require message"
        );
    }

    #[test]
    fn openapi_schemas_are_oas30_shaped() {
        let schemas = openapi_component_schemas();
        for (name, schema) in &schemas {
            assert!(
                schema.get("$schema").is_none(),
                "{name} must not contain $schema"
            );
            assert!(
                schema.get("$defs").is_none(),
                "{name} must not contain $defs (hoist to components)"
            );
            assert_no_json_schema_null_type(name, schema);
            assert_no_items_true(name, schema);
            assert_no_const(name, schema);
            assert_refs_point_to_components(name, schema);
        }

        let chat = &schemas["ChatRequestBody"];
        let session_mode = chat
            .pointer("/properties/session_mode")
            .expect("session_mode");
        let enum_vals = session_mode
            .get("enum")
            .and_then(|v| v.as_array())
            .expect("session_mode enum");
        assert!(enum_vals.iter().any(|v| v.as_str() == Some("ask")));
        assert!(enum_vals.iter().any(|v| v.as_str() == Some("plan")));
        assert!(enum_vals.iter().any(|v| v.as_str() == Some("act")));

        let answers = chat
            .pointer("/properties/clarify_questionnaire_answers/properties/answers")
            .or_else(|| {
                // answers 可能在提升后的 ClarifyQuestionnaireAnswersBody 内
                schemas
                    .get("ClarifyQuestionnaireAnswersBody")
                    .and_then(|s| s.pointer("/properties/answers"))
            })
            .expect("answers schema");
        assert_eq!(answers.get("type").and_then(|t| t.as_str()), Some("object"));

        let messages = schemas["ConversationMessagesResponseBody"]
            .pointer("/properties/messages/items")
            .expect("messages.items");
        assert!(
            messages.is_object(),
            "messages.items must be a schema object"
        );
        assert_ne!(messages, &Value::Bool(true));

        let conv = &schemas["ConversationMessagesResponseBody"];
        let required = conv
            .get("required")
            .and_then(|v| v.as_array())
            .expect("ConversationMessagesResponseBody required");
        assert!(
            required.iter().any(|v| v.as_str() == Some("layout")),
            "E4/S3 起 layout 必须在 required"
        );
        assert!(
            conv.pointer("/properties/layout").is_some(),
            "layout property must be documented"
        );
        assert!(
            !required
                .iter()
                .any(|v| v.as_str() == Some("context_artifacts")),
            "context_artifacts must stay optional"
        );
        assert!(
            conv.pointer("/properties/context_artifacts").is_some(),
            "context_artifacts property must be documented"
        );
        assert!(
            !required.iter().any(|v| v.as_str() == Some("archive")),
            "archive must stay optional (C2 expand)"
        );
        assert!(
            conv.pointer("/properties/archive").is_some(),
            "archive property must be documented"
        );
    }

    /// E4/S3：`layout` 必填——即使没有 segments 也照样序列化成对象，不再是 `null`；`archive` 仍按空省略。
    #[test]
    fn conversation_messages_json_always_serializes_layout() {
        let body = ConversationMessagesResponseBody {
            conversation_id: "c".into(),
            revision: 1,
            title: None,
            title_source: crate::cm_api_contract::conversation_title::ConversationTitleSource::None,
            active_agent_role: None,
            active_session_mode: None,
            active_permission_level: None,
            effective_permission_level: None,
            tiktoken_prompt_tokens: None,
            layout: ConversationLayoutMeta {
                layout_schema_version: 2,
                projection_hash: None,
                segments: Vec::new(),
            },
            context_artifacts: Vec::new(),
            archive: Vec::new(),
            messages: Vec::<Value>::new(),
            total_count: 0,
            window_start_index: 0,
            has_older: false,
        };
        let v = serde_json::to_value(&body).expect("serialize");
        let layout = v.get("layout").expect("layout 键必须存在");
        assert!(!layout.is_null(), "E4/S3 起 layout 不再是 null");
        assert_eq!(
            layout.get("layout_schema_version").and_then(Value::as_u64),
            Some(2)
        );
        assert!(v.get("archive").is_none(), "empty archive must be omitted");
    }

    /// `adapt_ref_siblings` 把 `$ref` 搬进 `allOf` 之后，内层 `$ref` 仍必须经
    /// [`rewrite_ref`] 改成 `#/components/schemas/…`。这一步只靠 [`adapt_node`] 的递归
    /// 顺序成立；顺序被改坏时 spec 里会留下无法解析的 `#/$defs/…`（`all_refs_in_spec_resolve`
    /// 兜得住，但报错点离这里很远，所以在此直接钉住）。
    #[test]
    fn ref_siblings_become_all_of_and_keep_defs_rewrite() {
        let mut node = json!({
            "$ref": "#/$defs/Foo",
            "description": "字段说明",
        });
        adapt_node(&mut node);
        assert_eq!(
            node,
            json!({
                "allOf": [{ "$ref": "#/components/schemas/Foo" }],
                "description": "字段说明",
            })
        );
    }

    /// 已有 `allOf` 时只能追加，不能覆盖（覆盖等于静默丢掉原有约束）。
    #[test]
    fn ref_siblings_append_to_existing_all_of() {
        let mut node = json!({
            "$ref": "#/$defs/Foo",
            "allOf": [{ "type": "object" }],
        });
        adapt_node(&mut node);
        let branches = node["allOf"].as_array().expect("allOf array");
        assert_eq!(branches.len(), 2, "原有 allOf 分支必须保留");
        assert_eq!(branches[0], json!({ "$ref": "#/components/schemas/Foo" }));
        assert_eq!(branches[1], json!({ "type": "object" }));
    }

    /// 单独的 `$ref`（没有兄弟键）不包 `allOf`：包了会让 schema 形状无谓变深。
    #[test]
    fn lone_ref_is_not_wrapped() {
        let mut node = json!({ "$ref": "#/$defs/Foo" });
        adapt_node(&mut node);
        assert_eq!(node, json!({ "$ref": "#/components/schemas/Foo" }));
    }

    /// `default: null` 必须补 `nullable: true`，否则 OAS 3.0 判非法（`default` 要符合同级 `type`）。
    ///
    /// 真实触发点：`ClarifyQuestionnaireAnswersBody.answers` 是
    /// `#[serde(default)] serde_json::Value`，schemars 写 `default: null`，
    /// 而 `schema_with` 给的是 `type: object`——`openapi-spec-validator` 因此判整份文档 INVALID。
    #[test]
    fn null_default_gains_nullable() {
        let mut node = json!({
            "type": "object",
            "additionalProperties": true,
            "default": null,
        });
        adapt_node(&mut node);
        assert_eq!(node["nullable"], json!(true));
    }

    /// 已有 `nullable` 时不重复加（也不能把非 null 的 default 动成 nullable）。
    #[test]
    fn non_null_default_is_left_alone() {
        let mut node = json!({ "type": "string", "default": "x" });
        adapt_node(&mut node);
        assert!(node.get("nullable").is_none());
    }

    fn assert_no_json_schema_null_type(path: &str, node: &Value) {
        match node {
            Value::Object(m) => {
                assert!(
                    m.get("type").and_then(Value::as_str) != Some("null"),
                    "{path}: OAS 3.0 has no `type: null`; use nullable:true"
                );
                if let Some(Value::Array(types)) = m.get("type") {
                    assert!(
                        !types.iter().any(|t| t.as_str() == Some("null")),
                        "{path}: use nullable:true instead of type array with null"
                    );
                }
                for (k, v) in m {
                    assert_no_json_schema_null_type(&format!("{path}.{k}"), v);
                }
            }
            Value::Array(a) => {
                for (i, v) in a.iter().enumerate() {
                    assert_no_json_schema_null_type(&format!("{path}[{i}]"), v);
                }
            }
            _ => {}
        }
    }

    fn assert_no_items_true(path: &str, node: &Value) {
        match node {
            Value::Object(m) => {
                assert!(
                    !matches!(m.get("items"), Some(Value::Bool(true))),
                    "{path}: items:true is not valid OAS 3.0"
                );
                for (k, v) in m {
                    assert_no_items_true(&format!("{path}.{k}"), v);
                }
            }
            Value::Array(a) => {
                for (i, v) in a.iter().enumerate() {
                    assert_no_items_true(&format!("{path}[{i}]"), v);
                }
            }
            _ => {}
        }
    }

    fn assert_no_const(path: &str, node: &Value) {
        match node {
            Value::Object(m) => {
                assert!(
                    !m.contains_key("const"),
                    "{path}: `const` is not valid OAS 3.0; use enum"
                );
                for (k, v) in m {
                    assert_no_const(&format!("{path}.{k}"), v);
                }
            }
            Value::Array(a) => {
                for (i, v) in a.iter().enumerate() {
                    assert_no_const(&format!("{path}[{i}]"), v);
                }
            }
            _ => {}
        }
    }

    fn assert_refs_point_to_components(path: &str, node: &Value) {
        match node {
            Value::Object(m) => {
                if let Some(Value::String(r)) = m.get("$ref") {
                    assert!(
                        r.starts_with("#/components/schemas/") || !r.starts_with("#/"),
                        "{path}: $ref {r} must use #/components/schemas/"
                    );
                    assert!(!r.contains("$defs"), "{path}: $ref must not point at $defs");
                }
                for (k, v) in m {
                    assert_refs_point_to_components(&format!("{path}.{k}"), v);
                }
            }
            Value::Array(a) => {
                for (i, v) in a.iter().enumerate() {
                    assert_refs_point_to_components(&format!("{path}[{i}]"), v);
                }
            }
            _ => {}
        }
    }
}
