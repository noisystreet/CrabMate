//! `GET /openapi.json`：OpenAPI 3.0 机器可读契约（与 `server.rs` 路由对齐；**不**替代 `docs/SSE协议.md` 对 SSE 行级语义的说明）。

mod fragment_merge;
mod openapi_components;
mod openapi_components_user_data;
mod openapi_helpers;
mod openapi_paths;
mod route_render;
#[cfg(test)]
mod route_table;

use serde_json::{Value, json};

use openapi_components::openapi_components_value;
use openapi_paths::openapi_paths_value;

/// 构建与当前 `serve` 路由表一致的 OpenAPI 文档（不含静态 `/` SPA）。
pub fn build_openapi_spec() -> Value {
    let version = env!("CARGO_PKG_VERSION");
    json!({
        "openapi": "3.0.3",
        "info": {
            "title": "CrabMate Web API",
            "version": version,
            "description": concat!(
                "CrabMate `serve` 模式的 HTTP 契约摘要。\n\n",
                "- **鉴权**：嵌入默认 **`web_api_require_bearer=false`**：允许无共享密钥启动 **`serve`**；若将 **`web_api_require_bearer=true`**，则启动前须配置非空 **`CM_WEB_API_BEARER_TOKEN`**（或 TOML **`web_api_bearer_token`**）。进程启动且密钥**非空**时，下列需鉴权路径须在请求头携带 **`Authorization: Bearer <token>`** 或 **`X-API-Key: <token>`**（与配置值为**同一密钥**，二选一）。密钥为空时中间件不校验，路径可对能访问监听地址的客户端匿名访问（仅限可信环境）。\n",
                "- **SSE**：`POST /chat/stream` 返回 `text/event-stream`；控制面 JSON 与错误码见仓库 `docs/SSE协议.md`，本 OpenAPI 仅作入口说明。\n",
                "- **上传**：`POST /upload` 使用 `multipart/form-data`。\n",
                "- **错误体**：多数端点用 `ApiError`（`code` / `message` / 可选 `details` / `reason_code` / `request_id`）。三种**不是** `ApiError` 的形态按端点区分：① 工作区族用 HTTP 200 + `ok=false` 软信封（如 `WorkspaceResponse`）；② `/github/oauth/*` 与 `/workspace/clone/stream` 用 `web::json_error_response` 的 `ok` / `code` / `error` 三元组；③ `/memory/*` 在 `ApiError` 形态上多一个可选 `enabled`。参数或请求体被提取器拒收时为纯文本 4XX。\n",
                "- **响应头**：所有响应都带 `x-request-id`；`/chat`、`/chat/stream` 的 429 另带 `Retry-After`（秒）。受保护端点统一声明 401（`ApiError`）。"
            )
        },
        "tags": [
            { "name": "chat", "description": "对话与流式 SSE" },
            { "name": "workspace", "description": "工作区浏览与文件" },
            { "name": "system", "description": "健康检查与状态" },
            { "name": "tasks", "description": "进程内任务清单" },
            { "name": "skills", "description": "工作区技能（元工具 skill_manage）" },
            { "name": "tools", "description": "工具清单、详情与进程级启停" },
            { "name": "tool_jobs", "description": "后台工具任务轮询与取消" },
            { "name": "config", "description": "配置热重载" },
            { "name": "github", "description": "GitHub 只读在线模式与 Device Flow 授权" },
            { "name": "memory", "description": "长期记忆只读列表与按 id 删除" },
            { "name": "user_data", "description": "本机用户数据（~/.local/share/crabmate）" },
            { "name": "uploads", "description": "上传与删除" }
        ],
        "paths": openapi_paths_value(),
        "components": openapi_components_value(),
    })
}

/// Axum handler：`application/json` OpenAPI 文档。
pub(crate) async fn openapi_json_handler() -> axum::Json<Value> {
    axum::Json(build_openapi_spec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    const HTTP_METHOD_KEYS: &[&str] = &["get", "put", "post", "delete", "patch", "head", "options"];

    /// 遍历 `paths` 下的全部 operation。
    fn operations(spec: &Value) -> Vec<(&str, &str, &Value)> {
        let mut out = Vec::new();
        let Some(paths) = spec["paths"].as_object() else {
            return out;
        };
        for (path, item) in paths {
            let Some(methods) = item.as_object() else {
                continue;
            };
            for (method, operation) in methods {
                if HTTP_METHOD_KEYS.contains(&method.as_str()) {
                    out.push((path.as_str(), method.as_str(), operation));
                }
            }
        }
        out
    }

    fn collect_refs(node: &Value, out: &mut Vec<String>) {
        match node {
            Value::Object(map) => {
                if let Some(Value::String(reference)) = map.get("$ref") {
                    out.push(reference.clone());
                }
                for value in map.values() {
                    collect_refs(value, out);
                }
            }
            Value::Array(items) => {
                for item in items {
                    collect_refs(item, out);
                }
            }
            _ => {}
        }
    }

    fn schema_name(reference: &str) -> Option<String> {
        reference
            .strip_prefix("#/components/schemas/")
            .map(str::to_string)
    }

    /// 每个 operation 都必须带 `operationId`，且全局唯一、只含标识符安全字符。
    ///
    /// 客户端生成器（OpenAPI Generator / orval 等）用 `operationId` 命名方法；
    /// 缺失会退化成按 path 拼接的实现相关名字，重名则直接生成失败。
    #[test]
    fn every_operation_has_unique_operation_id() {
        let spec = build_openapi_spec();
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        let mut missing = Vec::new();
        for (path, method, operation) in operations(&spec) {
            let Some(id) = operation.get("operationId").and_then(Value::as_str) else {
                missing.push(format!("{method} {path}"));
                continue;
            };
            assert!(
                !id.is_empty() && id.chars().all(|ch| ch.is_ascii_alphanumeric()),
                "operationId 必须是标识符安全字符（{method} {path}）：{id:?}"
            );
            if let Some(previous) = seen.insert(id.to_string(), format!("{method} {path}")) {
                panic!("operationId `{id}` 同时用于 {previous} 与 {method} {path}");
            }
        }
        assert!(
            missing.is_empty(),
            "这些 operation 缺少 operationId：{missing:?}"
        );
        assert_eq!(
            seen.len(),
            operations(&spec).len(),
            "operationId 数量必须与 operation 数量一致"
        );
    }

    /// `properties` 里不许出现 `additionalProperties` 这一**关键字同名的假字段**。
    ///
    /// 来源：`adapt_bare_value_property` 的启发式曾把 `properties` **容器**误当裸值属性，
    /// 给容器补上 `type` / `additionalProperties`，于是 schema 里凭空多出两个字段。
    /// 该 bug 只在「派生出的 schema 含有名为 `description` 的字段」时触发（issue #1566
    /// 把 `tools` 响应改成 `JsonSchema` 派生后首次暴露），`openapi-spec-validator` 判 INVALID。
    ///
    /// 只查 `additionalProperties`：`items` / `required` / `type` 都**可以**是合法字段名
    /// （`TasksData.items` 就是），拿它们做断言会误报——第一版护栏正是这么踩的。
    #[test]
    fn properties_never_contain_bogus_keyword_fields() {
        fn collect(node: &Value, path: &str, out: &mut Vec<String>) {
            match node {
                Value::Object(map) => {
                    if let Some(Value::Object(props)) = map.get("properties")
                        && props.contains_key("additionalProperties")
                    {
                        out.push(format!("{path}/properties/additionalProperties"));
                    }
                    for (key, value) in map {
                        collect(value, &format!("{path}/{key}"), out);
                    }
                }
                Value::Array(items) => {
                    for (index, item) in items.iter().enumerate() {
                        collect(item, &format!("{path}[{index}]"), out);
                    }
                }
                _ => {}
            }
        }
        let spec = build_openapi_spec();
        let mut offenders = Vec::new();
        collect(&spec, "", &mut offenders);
        assert!(
            offenders.is_empty(),
            "`properties` 里出现了关键字同名的假字段（适配器把容器当成了 schema）：{offenders:?}"
        );
    }

    /// 每个参数都必须有非空 `description`。
    ///
    /// 参数没有说明时，客户端生成器只能产出 `param1` 这类名字，第三方集成方得去读 handler
    /// 源码才敢调用。声明表里 `ParamDecl::description` 是 `Option`（历史遗留），这条测试把
    /// 「可以省略」变成「必须写」——补文案时别退回 `None`。
    #[test]
    fn every_parameter_documents_a_description() {
        let spec = build_openapi_spec();
        let mut missing = Vec::new();
        for (path, method, operation) in operations(&spec) {
            for param in operation["parameters"].as_array().into_iter().flatten() {
                let described = param["description"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty());
                if !described {
                    missing.push(format!(
                        "{method} {path} {} ({})",
                        param["name"], param["in"]
                    ));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "参数缺少 description（method path name (in)）：{missing:?}"
        );
    }

    /// operation 用到的 tag 必须在顶层 `tags` 声明，否则 Swagger UI 分组成空。
    #[test]
    fn operation_tags_are_declared_at_top_level() {
        let spec = build_openapi_spec();
        let declared: BTreeSet<&str> = spec["tags"]
            .as_array()
            .expect("top-level tags array")
            .iter()
            .filter_map(|tag| tag["name"].as_str())
            .collect();
        let mut missing = Vec::new();
        for (path, method, operation) in operations(&spec) {
            for tag in operation["tags"].as_array().into_iter().flatten() {
                if let Some(name) = tag.as_str()
                    && !declared.contains(name)
                {
                    missing.push((format!("{method} {path}"), name.to_string()));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "operation 用了未在顶层 tags 声明的 tag（operation, tag）：{missing:?}"
        );
    }

    /// 受保护端点必须声明 401：鉴权中间件在 handler **之前** 拒绝，漏了它客户端会把
    /// 「令牌失效」当成未定义状态。带 `content` 的 401 必须是 `ApiError`
    /// （渲染器注入的那条即如此；端点自声明且无 `content` 的不在本条断言范围内，
    /// 例如 `/github/oauth/token/refresh` 的 401 是 GitHub 侧拒绝，走
    /// `web::json_error_response` 的形态）。
    #[test]
    fn protected_operations_document_401_with_api_error() {
        let spec = build_openapi_spec();
        let protected: BTreeSet<(String, String)> = crate::web::routes::decl::all()
            .into_iter()
            .filter(|decl| decl.protected)
            .map(|decl| (decl.path.to_string(), decl.method.as_str().to_string()))
            .collect();
        let mut missing = Vec::new();
        let mut untyped = Vec::new();
        for (path, method, operation) in operations(&spec) {
            if !protected.contains(&(path.to_string(), method.to_string())) {
                continue;
            }
            let Some(response) = operation.pointer("/responses/401") else {
                missing.push(format!("{method} {path}"));
                continue;
            };
            let has_content = response.get("content").is_some();
            if has_content && !response.to_string().contains("ApiError") {
                untyped.push(format!("{method} {path}"));
            }
        }
        assert!(
            missing.is_empty(),
            "受保护端点缺少 401 声明（method path）：{missing:?}"
        );
        assert!(
            untyped.is_empty(),
            "带 content 的 401 必须 $ref ApiError（method path）：{untyped:?}"
        );
    }

    /// `default: null` 必须配 `nullable: true`。
    ///
    /// OAS 3.0 要求 `default` **符合同级 `type`**：`{"type":"object","default":null}` 会被
    /// `openapi-spec-validator` 判整份文档 INVALID（这条规则由 CI 的
    /// `scripts/check-openapi-spec.sh` 兜底，但该门禁需要装 python 依赖；这里用 Rust 侧
    /// 的同义断言让本地 `cargo test` 也能立刻发现）。
    #[test]
    fn null_default_is_always_nullable() {
        fn collect(node: &Value, path: &str, out: &mut Vec<String>) {
            match node {
                Value::Object(map) => {
                    if matches!(map.get("default"), Some(Value::Null))
                        && map.get("nullable").and_then(Value::as_bool) != Some(true)
                    {
                        out.push(path.to_string());
                    }
                    for (key, value) in map {
                        collect(value, &format!("{path}/{key}"), out);
                    }
                }
                Value::Array(items) => {
                    for (index, item) in items.iter().enumerate() {
                        collect(item, &format!("{path}[{index}]"), out);
                    }
                }
                _ => {}
            }
        }
        let spec = build_openapi_spec();
        let mut offenders = Vec::new();
        collect(&spec, "", &mut offenders);
        assert!(
            offenders.is_empty(),
            "`default: null` 却缺 `nullable: true`（OAS 3.0 判非法）：{offenders:?}"
        );
    }

    /// 每个响应都声明 `x-request-id`（全站中间件注入）。
    ///
    /// `Retry-After` 只出现在**挂了限流中间件**的端点的 429 上：`/chat`、`/chat/stream`。
    /// 反例是 `/workspace/clone/stream` 的 429（`CLONE_BUSY`，克隆并发槽位，走
    /// `clone_http_err`，只设状态码与 JSON 体）——按「status == 429」一刀切会把它写进契约。
    #[test]
    fn every_response_documents_request_id_and_retry_after_only_on_rate_limited_ops() {
        const RETRY_AFTER_OPS: &[(&str, &str)] = &[("/chat", "post"), ("/chat/stream", "post")];
        let spec = build_openapi_spec();
        let mut missing = Vec::new();
        let mut wrong = Vec::new();
        let mut with_retry_after = BTreeSet::new();
        let mut checked = 0usize;
        for (path, method, operation) in operations(&spec) {
            for (status, response) in operation["responses"].as_object().into_iter().flatten() {
                checked += 1;
                if response.pointer("/headers/x-request-id").is_none() {
                    missing.push(format!("{method} {path} {status}"));
                }
                let has_retry_after = response.pointer("/headers/Retry-After").is_some();
                if has_retry_after {
                    with_retry_after.insert(format!("{method} {path} {status}"));
                }
                let rate_limited = RETRY_AFTER_OPS.contains(&(path, method));
                let want_retry_after = rate_limited && status.as_str() == "429";
                if has_retry_after != want_retry_after {
                    wrong.push(format!("{method} {path} {status}"));
                }
            }
        }
        let expected: BTreeSet<String> = RETRY_AFTER_OPS
            .iter()
            .map(|(path, method)| format!("{method} {path} 429"))
            .collect();
        assert!(checked > 0, "应至少检查到一条响应");
        assert!(
            missing.is_empty(),
            "响应缺少 x-request-id 声明（method path status）：{missing:?}"
        );
        assert!(
            wrong.is_empty(),
            "Retry-After 只应出现在限流端点的 429（method path status）：{wrong:?}"
        );
        assert_eq!(
            with_retry_after, expected,
            "带 Retry-After 的响应集合必须正好是限流端点的 429"
        );
    }

    /// 成功响应（200/201）必须有 `content`：只写 description 的 200 会让客户端生成器
    /// 产出无返回值的空方法。
    #[test]
    fn success_responses_have_content() {
        let spec = build_openapi_spec();
        let mut missing = Vec::new();
        for (path, method, operation) in operations(&spec) {
            let Some(responses) = operation["responses"].as_object() else {
                continue;
            };
            for status in ["200", "201"] {
                if responses
                    .get(status)
                    .is_some_and(|response| response.get("content").is_none())
                {
                    missing.push(format!("{method} {path} {status}"));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "200/201 响应缺少 content（method path status）：{missing:?}"
        );
    }

    /// 最终 spec 里的每个 `$ref` 都必须能在文档内解析。
    #[test]
    fn all_refs_in_spec_resolve() {
        let spec = build_openapi_spec();
        let mut refs = Vec::new();
        collect_refs(&spec, &mut refs);
        assert!(!refs.is_empty(), "spec 里至少应有一处 schema 引用");
        let unresolved: Vec<&String> = refs
            .iter()
            .filter(|reference| {
                reference
                    .strip_prefix('#')
                    .is_none_or(|pointer| spec.pointer(pointer).is_none())
            })
            .collect();
        assert!(
            unresolved.is_empty(),
            "这些 $ref 无法在文档内解析：{unresolved:?}"
        );
    }

    /// `$ref` 不得带兄弟键。
    ///
    /// OAS 3.0（JSON Reference 语义）里 `$ref` 的兄弟键**一律被忽略**，表现为「字段说明
    /// 在 Swagger UI 与代码生成器里静默消失」。schemars 会给带 doc 注释的
    /// `Option<结构体/枚举>` 字段生成 `$ref` + `description`，由
    /// `cm_api_contract::openapi::adapt_ref_siblings` 搬进 `allOf` 包一层。
    #[test]
    fn no_ref_has_sibling_keys() {
        fn collect(node: &Value, path: &str, out: &mut Vec<String>) {
            match node {
                Value::Object(map) => {
                    if map.contains_key("$ref") && map.len() > 1 {
                        let siblings: Vec<&str> = map
                            .keys()
                            .map(String::as_str)
                            .filter(|key| *key != "$ref")
                            .collect();
                        out.push(format!("{path}（兄弟键 {siblings:?}）"));
                    }
                    for (key, value) in map {
                        collect(value, &format!("{path}/{key}"), out);
                    }
                }
                Value::Array(items) => {
                    for (index, item) in items.iter().enumerate() {
                        collect(item, &format!("{path}[{index}]"), out);
                    }
                }
                _ => {}
            }
        }
        let spec = build_openapi_spec();
        let mut offenders = Vec::new();
        collect(&spec, "", &mut offenders);
        assert!(
            offenders.is_empty(),
            "$ref 带兄弟键（OAS 3.0 下会被忽略，应包进 allOf）：{offenders:?}"
        );
    }

    /// `components.schemas` 里不允许有从任何 operation 都不可达的 orphan。
    ///
    /// 可达 = 从 `paths` 的 `$ref` 出发，沿 schema 内的 `$ref` 传递闭包。只被别的
    /// schema 嵌套引用（schemars 提升的 `$defs`）不算 orphan，因此要算闭包而不是只看顶层。
    #[test]
    fn component_schemas_are_all_reachable() {
        let spec = build_openapi_spec();
        let schemas = spec["components"]["schemas"]
            .as_object()
            .expect("components.schemas object");
        let mut roots = Vec::new();
        collect_refs(&spec["paths"], &mut roots);
        let mut reached: BTreeSet<String> = BTreeSet::new();
        let mut stack: Vec<String> = roots.iter().filter_map(|r| schema_name(r)).collect();
        while let Some(name) = stack.pop() {
            if !reached.insert(name.clone()) {
                continue;
            }
            let Some(schema) = schemas.get(&name) else {
                continue;
            };
            let mut nested = Vec::new();
            collect_refs(schema, &mut nested);
            stack.extend(nested.iter().filter_map(|r| schema_name(r)));
        }
        let orphans: Vec<&String> = schemas
            .keys()
            .filter(|name| !reached.contains(*name))
            .collect();
        assert!(
            orphans.is_empty(),
            "components.schemas 存在从任何 operation 都不可达的 orphan：{orphans:?}"
        );
    }

    /// `components.schemas` 的每个键都必须来自 serde 派生注册，或在「有意宽松」白名单里。
    ///
    /// #1587：手写 `json!` schema 与真实响应类型之间没有编译期绑定，改字段/可空性/枚举
    /// 只能靠快照或联调发现漂移。这条把「新增手写 schema 未登记」变成红灯。
    #[test]
    fn component_schemas_are_derived_or_intentionally_loose() {
        let spec = build_openapi_spec();
        let actual: BTreeSet<String> = spec["components"]["schemas"]
            .as_object()
            .expect("components.schemas object")
            .keys()
            .cloned()
            .collect();
        let derived = super::openapi_components::derived_component_schema_names();
        let handwritten = super::openapi_components::handwritten_component_schema_names();
        let loose: BTreeSet<String> = super::openapi_components::INTENTIONALLY_LOOSE_SCHEMAS
            .iter()
            .map(|name| (*name).to_string())
            .collect();

        assert!(
            derived.is_disjoint(&handwritten),
            "同一 component 不能既派生又手写：{:?}",
            derived.intersection(&handwritten).collect::<Vec<_>>()
        );
        let union: BTreeSet<String> = derived.union(&handwritten).cloned().collect();
        assert_eq!(union, actual, "component 来源分类必须覆盖全部实际键");

        let unregistered: Vec<&String> = handwritten.difference(&loose).collect();
        assert!(
            unregistered.is_empty(),
            "手写 component 必须迁为 serde 派生，或在 INTENTIONALLY_LOOSE_SCHEMAS 登记：{unregistered:?}"
        );
        let stale: Vec<&String> = loose.difference(&handwritten).collect();
        assert!(
            stale.is_empty(),
            "INTENTIONALLY_LOOSE_SCHEMAS 里的项已不再手写，请删除：{stale:?}"
        );
    }

    #[test]
    fn openapi_ops_match_axum_route_source() {
        let spec = build_openapi_spec();
        let documented = super::route_table::openapi_path_ops(&spec);
        let mounted =
            super::route_table::axum_route_ops_from_source(Path::new(env!("CARGO_MANIFEST_DIR")));
        let missing: Vec<_> = mounted.difference(&documented).cloned().collect();
        let extra: Vec<_> = documented.difference(&mounted).cloned().collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "OpenAPI path+method must match axum `.route(` in src/web/routes, src/web/server.rs, cm_web_host web_ui (not e2e/static)\nmissing from OpenAPI: {missing:?}\nextra in OpenAPI: {extra:?}"
        );
        assert!(
            documented
                .iter()
                .all(|(path, _)| !path.starts_with("/e2e/")),
            "E2E fixture routes must not appear in OpenAPI"
        );
    }

    /// 声明表里的每个 `(path, method)` 都必须真的挂在 axum `.route(` 上。
    ///
    /// 表与注册之间只有字符串关联（Rust 无编译期绑定），这条是「表不能凭空多出端点」的护栏；
    /// 反方向（注册了但没进表）由 [`openapi_ops_match_axum_route_source`] 兜住，
    /// 分批迁移完成后两者合起来即为双向一致。
    #[test]
    fn declared_ops_are_mounted_in_axum_routes() {
        let mounted =
            super::route_table::axum_route_ops_from_source(Path::new(env!("CARGO_MANIFEST_DIR")));
        let missing: Vec<_> = crate::web::routes::decl::all()
            .into_iter()
            .map(|decl| (decl.method.as_str(), decl.path))
            .filter(|(method, path)| !mounted.contains(&(path.to_string(), method.to_string())))
            .collect();
        assert!(
            missing.is_empty(),
            "声明表里的端点没在源码 `.route(` 找到（method, path）：{missing:?}"
        );
    }

    /// 声明表登记的 component 名必须在 `components.schemas` 里存在。
    ///
    /// 表里写的是字符串而不是 `JsonSchema` 类型，拼错只会表现为「OpenAPI 里有个悬空 `$ref`」，
    /// 所以这里在渲染之外单独断言一次。
    #[test]
    fn declared_schema_refs_exist_in_components() {
        let spec = build_openapi_spec();
        let schemas = spec["components"]["schemas"]
            .as_object()
            .expect("components.schemas object");
        let mut missing = Vec::new();
        for decl in crate::web::routes::decl::all() {
            // `Conditional` 不进 OpenAPI（渲染器跳过该行），其引用的 schema 不必存在。
            if matches!(
                decl.override_kind,
                crate::web::routes::decl::Override::Conditional
            ) {
                continue;
            }
            let mut refs = Vec::new();
            decl.collect_refs(&mut refs);
            for name in refs {
                if !schemas.contains_key(name) {
                    missing.push((decl.path, name));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "声明表引用了不存在的 components schema（path, schema）：{missing:?}"
        );
    }

    /// `docs/openapi.json` 快照必须与 [`build_openapi_spec`] 一致（路由/契约变更时同步）。
    ///
    /// 再生成：`CRABMATE_BLESS=1 cargo test --lib web::openapi::tests::openapi_docs_snapshot_matches_spec`
    /// （版本号 bump 发布时同样需要；与 `man/crabmate.1` 同一维护模式。）
    /// 快照可导入 Swagger Editor / VS Code OpenAPI 扩展 / Postman 查阅或生成 client。
    #[test]
    fn openapi_docs_snapshot_matches_spec() {
        let spec = build_openapi_spec();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/openapi.json");
        if std::env::var_os("CRABMATE_BLESS").is_some() {
            let pretty = serde_json::to_string_pretty(&spec).expect("serialize OpenAPI spec");
            std::fs::write(&path, pretty + "\n").expect("write docs/openapi.json");
            eprintln!("Wrote {}", path.display());
            return;
        }
        let raw = std::fs::read_to_string(&path).expect(
            "docs/openapi.json missing; regenerate with `CRABMATE_BLESS=1 cargo test --lib web::openapi::tests::openapi_docs_snapshot_matches_spec`",
        );
        let on_disk: Value = serde_json::from_str(&raw).expect("docs/openapi.json is valid JSON");
        if on_disk != spec {
            let drift: Vec<&str> = ["openapi", "info", "tags", "paths", "components"]
                .into_iter()
                .filter(|key| on_disk.get(*key) != spec.get(*key))
                .collect();
            panic!(
                "docs/openapi.json drifted from build_openapi_spec() (fields: {drift:?}); regenerate with `CRABMATE_BLESS=1 cargo test --lib web::openapi::tests::openapi_docs_snapshot_matches_spec`"
            );
        }
    }

    #[test]
    fn openapi_spec_has_core_paths_and_version() {
        let v = build_openapi_spec();
        assert_eq!(v["openapi"], "3.0.3");
        let paths = v["paths"].as_object().expect("paths object");
        assert!(paths.contains_key("/health"));
        assert!(paths.contains_key("/web-ui"));
        assert!(paths.contains_key("/chat/stream"));
        assert!(paths.contains_key("/chat/stream/{job_id}/cancel"));
        assert!(paths.contains_key("/chat/async"));
        assert!(paths.contains_key("/chat/jobs/{job_id}"));
        assert!(paths.contains_key("/tools/jobs/{tool_job_id}"));
        assert!(paths.contains_key("/tools/jobs/{tool_job_id}/output"));
        assert!(paths.contains_key("/tools/jobs/{tool_job_id}/cancel"));
        assert!(paths.contains_key("/conversation/messages"));
        assert!(paths.contains_key("/openapi.json"));
        assert!(paths.contains_key("/user-data/prefs"));
        assert!(paths.contains_key("/user-data/workspaces/current/sessions"));
        assert!(v["components"]["securitySchemes"]["bearerAuth"].is_object());
        assert!(v["components"]["securitySchemes"]["apiKeyAuth"].is_object());
        let schemas = v["components"]["schemas"]
            .as_object()
            .expect("schemas object");
        assert!(
            schemas.contains_key("ChatRequestBody"),
            "ChatRequestBody from contract"
        );
        assert!(
            schemas.contains_key("WebUiConfigResponse"),
            "WebUiConfigResponse from contract"
        );
    }

    /// 分页参数的 `maximum` 必须等于实现里的上限常量。
    ///
    /// `slice_messages_for_client_window` 的 `clamp(1, MAX_CONVERSATION_MESSAGES_PAGE_LIMIT)` 与
    /// OpenAPI 的 `limit.maximum` 一旦各写一遍就会漂移——这种偏差不报错，只会让「按 OpenAPI 做
    /// 请求校验的客户端」与「静默 clamp 的服务端」互相不认。这里从常量取值比对，改上限就会红。
    #[test]
    fn conversation_messages_limit_maximum_matches_impl_constant() {
        let spec = build_openapi_spec();
        let params = spec["paths"]["/conversation/messages"]["get"]["parameters"]
            .as_array()
            .expect("parameters array");
        let limit = params
            .iter()
            .find(|p| p["name"] == "limit")
            .expect("limit parameter");
        assert_eq!(
            limit["schema"]["maximum"].as_u64(),
            Some(u64::from(
                crate::web::conversation_messages_window::MAX_CONVERSATION_MESSAGES_PAGE_LIMIT
            )),
            "OpenAPI 的 limit.maximum 必须等于实现的上限常量"
        );
        // `before_index` 的说明必须点明它只在带 `limit` 时生效——否则「省略 = 尾部一页」
        // 会被读成「单独给 before_index 也能翻页」（实现里那种情况走全量分支、参数被忽略）。
        // 断言钉具体短语而不是「含 limit 字样」：后者对任何提到 limit 的文案都成立，等于没守。
        let before = params
            .iter()
            .find(|p| p["name"] == "before_index")
            .expect("before_index parameter");
        let desc = before["description"]
            .as_str()
            .expect("before_index description");
        assert!(
            desc.contains("仅当 `limit` > 0 时生效"),
            "before_index 的说明必须点明它依赖 limit，实际：{desc}"
        );
        assert!(
            !desc.contains("省略表示尾部一页"),
            "不得回退到被否决的旧表述（单独给 before_index 并不能翻页），实际：{desc}"
        );
    }
}
