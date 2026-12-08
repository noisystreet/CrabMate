//! `github` 组声明：仓库上下文、PR checks 与 Device Flow 端点。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述后需重新 BLESS 快照。

use serde_json::{Value, json};

use super::{
    HttpMethod, MediaDecl, Override, ParamDecl, ParamLocation, RequestBody, RespBody, RespDecl,
    RouteDecl, SchemaDecl,
};

fn device_start_request() -> Value {
    json!({
        "type": "object",
        "required": ["client_id"],
        "properties": {
            "client_id": { "type": "string" }
        }
    })
}

fn token_refresh_request() -> Value {
    json!({
        "type": "object",
        "properties": {
            "client_id": { "type": "string" },
            "refresh_token": { "type": "string" }
        }
    })
}

static GITHUB_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/github/repo-context",
        method: HttpMethod::Get,
        tag: "github",
        summary: "GitHub 仓库上下文（只读；优先 gh，失败时从 git remote 解析 URL）",
        description: Some(
            "只读返回当前工作区的仓库上下文摘要；优先调用 `gh`，失败再解析 `git remote`。查询失败不改变状态码，原因放在响应 `error` 字段。",
        ),
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "仓库与分支摘要",
            body: RespBody::Json(SchemaDecl::Ref("GithubRepoContextResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/github/pr/current/checks",
        method: HttpMethod::Get,
        tag: "github",
        summary: "当前分支关联 PR 的 CI checks（只读）",
        description: Some(
            "只读返回当前分支关联 PR 的 CI checks 摘要。工作区未配置或 `gh` 调用失败同样回 200，原因放在响应 `error` 字段。",
        ),
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "checks 摘要",
            body: RespBody::Json(SchemaDecl::Ref("GithubPrCurrentChecksResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/github/oauth/device/start",
        method: HttpMethod::Post,
        tag: "github",
        summary: "启动 GitHub Device Flow（body.client_id 必填；不返回 device_code）",
        description: Some(
            "启动 GitHub Device Flow：用请求体 `client_id` 向 GitHub 申请设备码，返回 `user_code` 与 `verification_uri_complete` 供用户授权，`device_code` 只留在服务端。缺 `client_id` 回 400 `GITHUB_OAUTH_CLIENT_ID_REQUIRED`。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonInline(device_start_request),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "user_code 与 verification_uri_complete 等",
                body: RespBody::Json(SchemaDecl::Ref("GithubDeviceStartResponse")),
            },
            RespDecl {
                status: "400",
                description: "GITHUB_OAUTH_CLIENT_ID_REQUIRED",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/github/oauth/device/status",
        method: HttpMethod::Get,
        tag: "github",
        summary: "Device Flow 状态；成功时 Set-Cookie crabmate_github_token 与 crabmate_github_refresh；头 X-CrabMate-GitHub-Token-Delivery: body 时 JSON 含一次性 access_token / refresh_token",
        description: Some(
            "轮询 Device Flow 授权进度，返回 `state` / `login` / `error`。成功时以 `Set-Cookie` 下发 `crabmate_github_token` 与 `crabmate_github_refresh`；请求头 `X-CrabMate-GitHub-Token-Delivery: body` 时令牌改为一次性放进 JSON 体。",
        ),
        protected: true,
        params: &[ParamDecl {
            name: "X-CrabMate-GitHub-Token-Delivery",
            location: ParamLocation::Header,
            required: false,
            description: Some(
                "置为 `body` 时把一次性 `access_token` / `refresh_token` 放进 JSON 体；省略则只 `Set-Cookie`（令牌不进 body）",
            ),
            schema: SchemaDecl::StrEnum(&["body"]),
        }],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "state / login / error；壳可选 access_token / refresh_token 与有效期秒数",
            body: RespBody::Json(SchemaDecl::Ref("GithubDeviceStatusResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/github/oauth/token/refresh",
        method: HttpMethod::Post,
        tag: "github",
        summary: "用 refresh_token 刷新 user access token（壳在 body 提供 refresh_token / client_id；浏览器走 HttpOnly Cookie crabmate_github_refresh，client_id 回退最近一次 Device Flow）",
        description: Some(
            "用 `refresh_token` 换取新 user access token 并更新 Cookie；body 缺字段时回退浏览器 `crabmate_github_refresh` Cookie 与最近一次 Device Flow 的 client_id。GitHub 拒绝回 401 `GITHUB_REFRESH_TOKEN_REJECTED`。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: false,
            media: MediaDecl::JsonInline(token_refresh_request),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "新 access_token（GitHub App 另含轮换 refresh_token 与有效期秒数）并 Set-Cookie 更新",
                body: RespBody::Json(SchemaDecl::Ref("GithubTokenRefreshResponse")),
            },
            RespDecl {
                status: "400",
                description: "GITHUB_REFRESH_TOKEN_REQUIRED / GITHUB_OAUTH_CLIENT_ID_REQUIRED",
                body: RespBody::None,
            },
            RespDecl {
                status: "401",
                description: "GITHUB_REFRESH_TOKEN_REJECTED",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/github/oauth/device/cancel",
        method: HttpMethod::Post,
        tag: "github",
        summary: "取消当前 Device 会话",
        description: Some(
            "请求结束当前进程内的 Device Flow 会话并停止后台轮询；无参数、幂等，成功回 204。",
        ),
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "204",
            description: "已取消",
            body: RespBody::None,
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/github/oauth/device/logout",
        method: HttpMethod::Post,
        tag: "github",
        summary: "清除浏览器 HttpOnly Cookie crabmate_github_token",
        description: Some(
            "清除浏览器上的 `crabmate_github_token` 与 `crabmate_github_refresh` HttpOnly Cookie；仅影响该浏览器，不吊销 GitHub 侧授权，成功回 204。",
        ),
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "204",
            description: "已清除 Cookie",
            body: RespBody::None,
        }],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    GITHUB_DECLS
}
