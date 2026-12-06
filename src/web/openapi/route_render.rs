//! 把 [`crate::web::routes::decl`] 的声明表渲染成 OpenAPI `paths` 片段（issue #1382）。
//!
//! 只负责**骨架**：`tags` / `security` / `parameters` / `headers` / `responses` 的嵌套外壳、
//! `content` 的 `application/json` 包裹、`$ref` 前缀。文案与 schema 语义全部来自声明表，
//! 本模块不加工。
//!
//! **两处渲染器级的统一不变量**（都不在声明表里逐条重复，因为它们与端点无关）：
//!
//! 1. 每个响应都带 `x-request-id`（`web/request_id.rs` 对全站响应注入）；
//!    429 里只有 `/chat`、`/chat/stream` 额外带 `Retry-After`——那是限流中间件的产物，
//!    `/workspace/clone/stream` 的 429 来自自己的并发槽位，没有该头。
//! 2. `protected: true` 的端点一定带 401 `ApiError`（鉴权中间件在 handler 之前拒绝）；
//!    端点若自己声明了 401 则以声明为准（`/github/oauth/token/refresh` 的 401 是
//!    GitHub 侧拒绝，语义不同）。
//!
//! 输出与改造前的手写 `json!` 逐字段相同：`serde_json` 的 `Map` 未启用 `preserve_order`，
//! object 键序由 `BTreeMap` 决定、与插入序无关；只有数组（`tags` / `parameters` /
//! `oneOf`）顺序要紧，声明表按原顺序书写。

use serde_json::{Map, Value, json};

use crate::web::routes::decl::{
    MediaDecl, Override, ParamDecl, RequestBody, RespBody, RespDecl, RouteDecl, SchemaDecl,
};

use super::openapi_helpers::{
    UNAUTHORIZED_DESCRIPTION, json_content, protected_security, retry_after_header,
    x_request_id_header,
};

/// 统一的未鉴权响应状态码：受保护端点由渲染器注入，端点不必各写一遍。
const UNAUTHORIZED_STATUS: &str = "401";

/// 限流响应状态码：目前只有 `/chat`、`/chat/stream` 会产出，且带 `Retry-After`。
const RATE_LIMITED_STATUS: &str = "429";

/// 挂限流中间件的 path。
///
/// 事实来源是 `web/server.rs::build_app` 的 `chat_rate_limited_router`——只有这两条路由
/// 挂了 `require_chat_rate_limit`，也只有它们的 429 带 `Retry-After`。
/// `/workspace/clone/stream` 同样可能回 429（`CLONE_BUSY`，克隆并发槽位），但那是
/// `clone_http_err` 直出的 JSON，**没有**该头，所以不能按「status == 429」一刀切。
const RATE_LIMITED_PATHS: &[&str] = &["/chat", "/chat/stream"];

/// 渲染器注入的 401 响应（描述见 [`UNAUTHORIZED_DESCRIPTION`]，体固定为 `ApiError`）。
const INJECTED_UNAUTHORIZED: RespDecl = RespDecl {
    status: UNAUTHORIZED_STATUS,
    description: UNAUTHORIZED_DESCRIPTION,
    body: RespBody::Json(SchemaDecl::Ref("ApiError")),
};

/// 渲染一组声明为 `paths` 片段（单个 object：path → 该 path 下的 method 表）。
pub(super) fn render_route_decls(decls: &[RouteDecl]) -> Value {
    let mut paths: Map<String, Value> = Map::new();
    for decl in decls {
        // `Conditional`：运行期条件注册、不进 OpenAPI 的端点，跳过不产出 path。
        if matches!(decl.override_kind, Override::Conditional) {
            continue;
        }
        let operation = render_operation(decl);
        let entry = paths
            .entry(decl.path.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(methods) = entry else {
            unreachable!("path entry is always created as an object");
        };
        let method = decl.method.as_str();
        assert!(
            methods.insert(method.to_string(), operation).is_none(),
            "duplicate OpenAPI path+method in route decl: {method} {}",
            decl.path
        );
    }
    Value::Object(paths)
}

fn render_operation(decl: &RouteDecl) -> Value {
    // 除 `Conditional`（调用方已跳过）外，其余 override 变体都还没接上消费逻辑。
    // 这里刻意用无条件 `assert!` 而非 `debug_assert!`：`build_openapi_spec()` 是运行时
    // 函数（`GET /openapi.json` 直接调它），release 下静默渲染出缺片段的契约比直接失败更危险。
    assert!(
        matches!(decl.override_kind, Override::None),
        "override_kind 尚未接入渲染路径，登记前先实现消费（{} {}）",
        decl.method.as_str(),
        decl.path
    );

    let mut operation = Map::new();
    operation.insert("operationId".to_string(), json!(decl.operation_id()));
    operation.insert("tags".to_string(), json!([decl.tag]));
    operation.insert("summary".to_string(), json!(decl.summary));
    if let Some(description) = decl.description {
        operation.insert("description".to_string(), json!(description));
    }
    if decl.protected {
        operation.insert("security".to_string(), protected_security());
    }
    if !decl.params.is_empty() {
        operation.insert(
            "parameters".to_string(),
            Value::Array(decl.params.iter().map(render_param).collect()),
        );
    }
    if let Some(request) = &decl.request {
        operation.insert("requestBody".to_string(), render_request_body(request));
    }
    operation.insert("responses".to_string(), render_responses(decl));
    Value::Object(operation)
}

/// 渲染 `requestBody`。`required` 为 false 时**不写该键**——原契约就是这么写的
/// （`POST /workspace` 没有 `required`），补上 `false` 会造成快照漂移。
fn render_request_body(request: &RequestBody) -> Value {
    let mut out = Map::new();
    if request.required {
        out.insert("required".to_string(), json!(true));
    }
    out.insert("content".to_string(), render_request_media(request.media));
    Value::Object(out)
}

fn render_request_media(media: MediaDecl) -> Value {
    match media {
        MediaDecl::JsonRef(name) => json_content(schema_ref(name)),
        MediaDecl::JsonInline(build) => json_content(build()),
        MediaDecl::ContentInline(build) => build(),
        MediaDecl::Binary(media_type) => {
            let mut content = Map::new();
            content.insert(
                media_type.to_string(),
                json!({ "schema": render_schema(SchemaDecl::Binary) }),
            );
            Value::Object(content)
        }
    }
}

/// 渲染 `parameters`：`"in"` 由 [`ParamDecl::location`] 决定，不再写死 query。
fn render_param(param: &ParamDecl) -> Value {
    let mut out = Map::new();
    out.insert("name".to_string(), json!(param.name));
    out.insert("in".to_string(), json!(param.location.as_str()));
    out.insert("required".to_string(), json!(param.required));
    out.insert("schema".to_string(), render_schema(param.schema));
    // 无描述就不写这个键：现存手写 OpenAPI 里有 9 个参数没有描述，
    // 补空串会变成 `"description": ""`，与原契约不同。
    if let Some(description) = param.description {
        out.insert("description".to_string(), json!(description));
    }
    Value::Object(out)
}

fn render_responses(decl: &RouteDecl) -> Value {
    let mut responses = Map::new();
    for resp in decl.responses {
        let body = render_response_body(decl.path, resp);
        assert!(
            responses.insert(resp.status.to_string(), body).is_none(),
            "duplicate response status {} on {} {}",
            resp.status,
            decl.method.as_str(),
            decl.path
        );
    }
    // 受保护端点统一注入 401：鉴权中间件在 handler 之前拒绝，与具体端点无关
    // （见 `openapi_helpers::UNAUTHORIZED_DESCRIPTION`）。端点自己声明的 401 优先。
    if decl.protected && !responses.contains_key(UNAUTHORIZED_STATUS) {
        responses.insert(
            UNAUTHORIZED_STATUS.to_string(),
            render_response_body(decl.path, &INJECTED_UNAUTHORIZED),
        );
    }
    Value::Object(responses)
}

fn render_response_body(path: &str, resp: &RespDecl) -> Value {
    let mut body = Map::new();
    body.insert("description".to_string(), json!(resp.description));
    match resp.body {
        // `RespBody::None` 表示**有意**无 `content`（`4XX` / `5XX` 的纯状态码说明），不是漏写；
        // 漏写会表现为「该有 schema 的 200 变成了纯说明」，由 `docs/openapi.json` 快照测试拦住。
        RespBody::None => {}
        RespBody::Json(schema) => {
            body.insert("content".to_string(), json_content(render_schema(schema)));
        }
        RespBody::Media(items) => {
            let mut content = Map::new();
            for item in items {
                content.insert(
                    item.media.to_string(),
                    json!({ "schema": render_schema(item.schema) }),
                );
            }
            body.insert("content".to_string(), Value::Object(content));
        }
    }
    body.insert("headers".to_string(), response_headers(path, resp.status));
    Value::Object(body)
}

/// 每个响应都带的响应头。
///
/// `x-request-id` 与状态码无关（`attach_request_id` 是最外层中间件）；`Retry-After`
/// 只在 [`RATE_LIMITED_PATHS`] 的 429 上——别处的 429（克隆并发上限）没有这个头。
fn response_headers(path: &str, status: &str) -> Value {
    let mut headers = Map::new();
    headers.insert("x-request-id".to_string(), x_request_id_header());
    if status == RATE_LIMITED_STATUS && RATE_LIMITED_PATHS.contains(&path) {
        headers.insert("Retry-After".to_string(), retry_after_header());
    }
    Value::Object(headers)
}

fn render_schema(schema: SchemaDecl) -> Value {
    // 拆出三个 helper 是为了把本函数的 CCN 压在 10 以内（`lizard-rust.sh` 的棘轮）。
    match schema {
        SchemaDecl::Ref(name) => schema_ref(name),
        SchemaDecl::Object => json!({ "type": "object" }),
        SchemaDecl::Str => json!({ "type": "string" }),
        SchemaDecl::Binary => json!({ "type": "string", "format": "binary" }),
        SchemaDecl::Bool => json!({ "type": "boolean" }),
        SchemaDecl::BoolDefault(default) => json!({ "type": "boolean", "default": default }),
        SchemaDecl::StrEnum(values) => string_enum_schema(values),
        SchemaDecl::StrEnumDefault { values, default } => str_enum_default_schema(values, default),
        SchemaDecl::Integer {
            format,
            minimum,
            maximum,
            default,
        } => integer_schema(format, minimum, maximum, default),
        SchemaDecl::OneOfRefs(names) => json!({
            "oneOf": names.iter().map(|name| schema_ref(name)).collect::<Vec<_>>()
        }),
        SchemaDecl::StrEnumArray(values) => json!({
            "type": "array",
            "items": string_enum_schema(values)
        }),
        SchemaDecl::ArrayRef(name) => json!({
            "type": "array",
            "items": schema_ref(name)
        }),
        SchemaDecl::Inline(build) => build(),
    }
}

/// `{ "type": "string" }`；有枚举值时才带 `enum`（空列表退化为纯 string）。
fn string_enum_schema(values: &'static [&'static str]) -> Value {
    if values.is_empty() {
        json!({ "type": "string" })
    } else {
        json!({ "type": "string", "enum": values })
    }
}

fn str_enum_default_schema(values: &'static [&'static str], default: &str) -> Value {
    let mut out = string_enum_schema(values);
    if let Value::Object(map) = &mut out {
        map.insert("default".to_string(), json!(default));
    }
    out
}

/// 只写实际存在的约束：`limit` 有 min/max/default，`id` 只有 format。
fn integer_schema(
    format: Option<&'static str>,
    minimum: Option<i64>,
    maximum: Option<i64>,
    default: Option<i64>,
) -> Value {
    let mut out = Map::new();
    out.insert("type".to_string(), json!("integer"));
    if let Some(format) = format {
        out.insert("format".to_string(), json!(format));
    }
    if let Some(minimum) = minimum {
        out.insert("minimum".to_string(), json!(minimum));
    }
    if let Some(maximum) = maximum {
        out.insert("maximum".to_string(), json!(maximum));
    }
    if let Some(default) = default {
        out.insert("default".to_string(), json!(default));
    }
    Value::Object(out)
}

fn schema_ref(name: &str) -> Value {
    json!({ "$ref": format!("#/components/schemas/{name}") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::routes::decl::{HttpMethod, MediaTypeDecl, ParamLocation};

    static QUERY_PARAM: ParamDecl = ParamDecl {
        name: "view",
        location: ParamLocation::Query,
        required: false,
        description: Some("视图"),
        schema: SchemaDecl::StrEnum(&["shell"]),
    };

    static MOCK_DECLS: [RouteDecl; 2] = [
        RouteDecl {
            path: "/mock",
            method: HttpMethod::Get,
            tag: "system",
            summary: "读",
            description: Some("读说明"),
            protected: true,
            params: &[QUERY_PARAM],
            request: None,
            responses: &[RespDecl {
                status: "200",
                description: "读取结果",
                body: RespBody::Json(SchemaDecl::Ref("MockView")),
            }],
            override_kind: Override::None,
        },
        RouteDecl {
            path: "/mock",
            method: HttpMethod::Post,
            tag: "system",
            summary: "写",
            description: None,
            protected: false,
            params: &[],
            request: None,
            responses: &[
                RespDecl {
                    status: "200",
                    description: "写入结果",
                    body: RespBody::Json(SchemaDecl::Object),
                },
                RespDecl {
                    status: "4XX",
                    description: "参数错误",
                    body: RespBody::None,
                },
            ],
            override_kind: Override::None,
        },
    ];

    #[test]
    fn groups_methods_under_one_path_and_renders_skeleton() {
        let rendered = render_route_decls(&MOCK_DECLS);
        let get = &rendered["/mock"]["get"];
        assert_eq!(get["operationId"], json!("getMock"));
        assert_eq!(get["tags"], json!(["system"]));
        assert_eq!(get["summary"], json!("读"));
        assert_eq!(get["description"], json!("读说明"));
        assert_eq!(
            get["security"],
            json!([{ "bearerAuth": [] }, { "apiKeyAuth": [] }])
        );
        assert_eq!(
            get["parameters"],
            json!([{
                "name": "view",
                "in": "query",
                "required": false,
                "schema": { "type": "string", "enum": ["shell"] },
                "description": "视图"
            }])
        );
        assert_eq!(
            get["responses"]["200"]["content"],
            json!({ "application/json": { "schema": { "$ref": "#/components/schemas/MockView" } } })
        );

        let post = &rendered["/mock"]["post"];
        assert!(
            post.get("security").is_none(),
            "未受保护的端点不渲染 security"
        );
        assert!(
            post.get("parameters").is_none(),
            "无参数时不渲染 parameters"
        );
        assert_eq!(
            post["responses"]["200"]["content"],
            json!({ "application/json": { "schema": { "type": "object" } } })
        );
        assert!(
            post["responses"]["4XX"].get("content").is_none(),
            "schema 为 None 时不渲染 content"
        );
    }

    #[test]
    fn one_of_refs_preserve_declaration_order() {
        static DECLS: [RouteDecl; 1] = [RouteDecl {
            path: "/union",
            method: HttpMethod::Get,
            tag: "system",
            summary: "双视图",
            description: None,
            protected: false,
            params: &[],
            request: None,
            responses: &[RespDecl {
                status: "200",
                description: "合一",
                body: RespBody::Json(SchemaDecl::OneOfRefs(&["BView", "AView"])),
            }],
            override_kind: Override::None,
        }];
        assert_eq!(
            render_route_decls(&DECLS)["/union"]["get"]["responses"]["200"]["content"],
            json!({
                "application/json": {
                    "schema": {
                        "oneOf": [
                            { "$ref": "#/components/schemas/BView" },
                            { "$ref": "#/components/schemas/AView" }
                        ]
                    }
                }
            })
        );
    }

    #[test]
    fn empty_string_enum_renders_plain_string() {
        static DECLS: [RouteDecl; 1] = [RouteDecl {
            path: "/plain",
            method: HttpMethod::Get,
            tag: "system",
            summary: "无枚举",
            description: None,
            protected: false,
            params: &[ParamDecl {
                name: "q",
                location: ParamLocation::Query,
                required: true,
                description: Some("任意字符串"),
                schema: SchemaDecl::StrEnum(&[]),
            }],
            request: None,
            responses: &[],
            override_kind: Override::None,
        }];
        assert_eq!(
            render_route_decls(&DECLS)["/plain"]["get"]["parameters"][0]["schema"],
            json!({ "type": "string" }),
            "空 enum 列表退化为纯 string，不要渲染成空 enum 数组"
        );
    }

    /// 多 media type 响应（图片 / zip / octet-stream）：`content` 下每个 media 各带一份 schema。
    #[test]
    fn renders_multi_media_type_response() {
        static DECLS: [RouteDecl; 1] = [RouteDecl {
            path: "/img",
            method: HttpMethod::Get,
            tag: "workspace",
            summary: "图片",
            description: None,
            protected: false,
            params: &[],
            request: None,
            responses: &[RespDecl {
                status: "200",
                description: "图片字节",
                body: RespBody::Media(&[
                    MediaTypeDecl {
                        media: "image/png",
                        schema: SchemaDecl::Binary,
                    },
                    MediaTypeDecl {
                        media: "application/zip",
                        schema: SchemaDecl::Binary,
                    },
                ]),
            }],
            override_kind: Override::None,
        }];
        let content = &render_route_decls(&DECLS)["/img"]["get"]["responses"]["200"]["content"];
        assert_eq!(
            content["image/png"]["schema"],
            json!({ "type": "string", "format": "binary" })
        );
        assert_eq!(
            content["application/zip"]["schema"],
            json!({ "type": "string", "format": "binary" })
        );
        assert_eq!(
            content.as_object().expect("content 是 object").len(),
            2,
            "每个 media type 一项，不要合并成单个 schema"
        );
    }

    fn inline_body() -> serde_json::Value {
        json!({ "type": "object", "required": ["url"] })
    }

    /// 受保护端点由渲染器注入 401（`ApiError`），未受保护端点不注入；
    /// 每个响应都带 `x-request-id`。
    #[test]
    fn protected_decls_get_injected_401_and_every_response_has_request_id() {
        let rendered = render_route_decls(&MOCK_DECLS);
        let get = &rendered["/mock"]["get"];
        let unauthorized = &get["responses"]["401"];
        assert_eq!(unauthorized["description"], json!(UNAUTHORIZED_DESCRIPTION));
        assert_eq!(
            unauthorized["content"]["application/json"]["schema"],
            json!({ "$ref": "#/components/schemas/ApiError" })
        );
        assert!(
            unauthorized["headers"]["x-request-id"].is_object(),
            "注入的 401 也要带全站响应头"
        );
        for status in ["200", "401"] {
            assert_eq!(
                get["responses"][status]["headers"]["x-request-id"]["schema"],
                json!({ "type": "string" })
            );
        }
        assert!(
            rendered["/mock"]["post"]["responses"].get("401").is_none(),
            "未受保护端点不注入 401"
        );
    }

    /// `Retry-After` 只出现在**挂了限流中间件**的 path 的 429 上。
    ///
    /// 反例是 `/workspace/clone/stream` 的 429（`CLONE_BUSY`，克隆并发槽位）——它走
    /// `clone_http_err`（= `web::json_error_response`），只设状态码与 JSON 体，
    /// **不设**该头。按「status == 429」一刀切会把这个谎话写进契约。
    #[test]
    fn retry_after_header_only_on_rate_limited_paths() {
        static DECLS: [RouteDecl; 2] = [
            RouteDecl {
                path: "/chat/stream",
                method: HttpMethod::Post,
                tag: "chat",
                summary: "限流",
                description: None,
                protected: true,
                params: &[],
                request: None,
                responses: &[
                    RespDecl {
                        status: "429",
                        description: "限流",
                        body: RespBody::Json(SchemaDecl::Ref("ApiError")),
                    },
                    RespDecl {
                        status: "400",
                        description: "参数错误",
                        body: RespBody::None,
                    },
                ],
                override_kind: Override::None,
            },
            RouteDecl {
                path: "/workspace/clone/stream",
                method: HttpMethod::Post,
                tag: "workspace",
                summary: "克隆并发上限",
                description: None,
                protected: true,
                params: &[],
                request: None,
                responses: &[RespDecl {
                    status: "429",
                    description: "CLONE_BUSY（并发上限）",
                    body: RespBody::None,
                }],
                override_kind: Override::None,
            },
        ];
        let rendered = render_route_decls(&DECLS);
        let limited = &rendered["/chat/stream"]["post"]["responses"];
        assert_eq!(
            limited["429"]["headers"]["Retry-After"]["schema"],
            json!({ "type": "integer", "format": "int32" })
        );
        assert!(
            limited["400"]["headers"].get("Retry-After").is_none(),
            "非 429 不得带 Retry-After"
        );
        let not_limited = &rendered["/workspace/clone/stream"]["post"]["responses"];
        assert!(
            not_limited["429"]["headers"].get("Retry-After").is_none(),
            "克隆并发上限的 429 没有该头（clone_http_err 不设）"
        );
        assert!(not_limited["429"]["headers"]["x-request-id"].is_object());
    }

    /// 请求体三种形态 + `required=false` 不写键（`POST /workspace` 原契约如此）。
    #[test]
    fn renders_binary_and_inline_request_bodies() {
        static DECLS: [RouteDecl; 2] = [
            RouteDecl {
                path: "/upload-raw",
                method: HttpMethod::Put,
                tag: "workspace",
                summary: "写原始字节",
                description: None,
                protected: false,
                params: &[],
                request: Some(RequestBody {
                    required: true,
                    media: MediaDecl::Binary("application/octet-stream"),
                }),
                responses: &[],
                override_kind: Override::None,
            },
            RouteDecl {
                path: "/set",
                method: HttpMethod::Post,
                tag: "workspace",
                summary: "内联请求体",
                description: None,
                protected: false,
                params: &[],
                request: Some(RequestBody {
                    required: false,
                    media: MediaDecl::JsonInline(inline_body),
                }),
                responses: &[],
                override_kind: Override::None,
            },
        ];
        let rendered = render_route_decls(&DECLS);

        let put = &rendered["/upload-raw"]["put"]["requestBody"];
        assert_eq!(put["required"], json!(true));
        assert_eq!(
            put["content"]["application/octet-stream"]["schema"],
            json!({ "type": "string", "format": "binary" })
        );

        let post = &rendered["/set"]["post"]["requestBody"];
        assert!(
            post.get("required").is_none(),
            "required=false 时不写该键，否则与 POST /workspace 的原契约不同"
        );
        assert_eq!(
            post["content"]["application/json"]["schema"],
            json!({ "type": "object", "required": ["url"] })
        );
    }

    #[test]
    fn renders_path_parameter_and_omits_absent_description() {
        static DECLS: [RouteDecl; 1] = [RouteDecl {
            path: "/memory/{id}",
            method: HttpMethod::Get,
            tag: "memory",
            summary: "按 id 读",
            description: None,
            protected: true,
            params: &[ParamDecl {
                name: "id",
                location: ParamLocation::Path,
                required: true,
                description: None,
                schema: SchemaDecl::StrEnum(&[]),
            }],
            request: None,
            responses: &[],
            override_kind: Override::None,
        }];
        let rendered = render_route_decls(&DECLS);
        assert_eq!(
            rendered["/memory/{id}"]["get"]["operationId"],
            json!("getMemoryById"),
            "路径参数段以 By 前缀并入 operationId"
        );
        let param = &rendered["/memory/{id}"]["get"]["parameters"][0];
        assert_eq!(
            param["in"],
            json!("path"),
            "in 必须由 location 决定，不能写死 query"
        );
        assert_eq!(param["required"], json!(true));
        assert!(
            param.get("description").is_none(),
            "description 为 None 时不写该键（现存手写 OpenAPI 里有 9 个参数无描述）"
        );
    }

    #[test]
    fn conditional_override_is_not_rendered() {
        static DECLS: [RouteDecl; 2] = [
            RouteDecl {
                path: "/e2e/only",
                method: HttpMethod::Get,
                tag: "system",
                summary: "仅 e2e",
                description: None,
                protected: false,
                params: &[],
                request: None,
                responses: &[],
                override_kind: Override::Conditional,
            },
            RouteDecl {
                path: "/visible",
                method: HttpMethod::Get,
                tag: "system",
                summary: "常规",
                description: None,
                protected: false,
                params: &[],
                request: None,
                responses: &[],
                override_kind: Override::None,
            },
        ];
        let rendered = render_route_decls(&DECLS);
        assert!(
            rendered.get("/e2e/only").is_none(),
            "Conditional 不进 OpenAPI，必须跳过而不是照旧渲染"
        );
        assert!(rendered.get("/visible").is_some());
    }

    #[test]
    #[should_panic(expected = "duplicate OpenAPI path+method")]
    fn panics_on_duplicate_path_and_method() {
        static DUP: [RouteDecl; 2] = [
            RouteDecl {
                path: "/dup",
                method: HttpMethod::Get,
                tag: "system",
                summary: "a",
                description: None,
                protected: false,
                params: &[],
                request: None,
                responses: &[],
                override_kind: Override::None,
            },
            RouteDecl {
                path: "/dup",
                method: HttpMethod::Get,
                tag: "system",
                summary: "b",
                description: None,
                protected: false,
                params: &[],
                request: None,
                responses: &[],
                override_kind: Override::None,
            },
        ];
        let _ = render_route_decls(&DUP);
    }
}
