//! `workspace` 组声明：14 个 `/workspace*` path、20 个 `(path, method)` 操作。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述后需重新 BLESS 快照。
//!
//! 本组第一次用到：`Str` / `Bool` 基础 schema、`RespBody::Media` 多 media type 响应
//! （图片、zip、octet-stream）、`MediaDecl::Binary` 请求体、`MediaDecl::JsonInline` 请求体。

use serde_json::json;

use super::{
    HttpMethod, MediaDecl, MediaTypeDecl, Override, ParamDecl, ParamLocation, RequestBody,
    RespBody, RespDecl, RouteDecl, SchemaDecl,
};

/// `path` query 参数：必填，相对当前工作区根（`GET /workspace/file`、`DELETE /workspace/dir`）。
const PATH_REQUIRED: ParamDecl = ParamDecl {
    name: "path",
    location: ParamLocation::Query,
    required: true,
    description: Some("相对当前工作区根的路径（绝对路径与越界路径被拒绝）"),
    schema: SchemaDecl::Str,
};

/// `path` query 参数：必填 + 「禁止 `..`」（raw PUT、download）。
const PATH_REQUIRED_STRICT: ParamDecl = ParamDecl {
    name: "path",
    location: ParamLocation::Query,
    required: true,
    description: Some("工作区相对路径；禁止 `..`"),
    schema: SchemaDecl::Str,
};

const OCTET_STREAM_BIN: MediaTypeDecl = MediaTypeDecl {
    media: "application/octet-stream",
    schema: SchemaDecl::Binary,
};

/// `/workspace/clone/stream` 的请求体：尚未具名化为 component，故内联。
fn clone_stream_body() -> serde_json::Value {
    json!({
        "type": "object",
        "required": ["url", "name"],
        "properties": {
            "url": { "type": "string" },
            "name": { "type": "string" },
            "depth": { "type": "integer", "minimum": 1 },
            "branch": { "type": "string" }
        }
    })
}

static WORKSPACE_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/workspace",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "列出工作区目录项",
        description: Some("列出当前工作区（或 `path` 子目录）的直接子项；只读。"),
        protected: true,
        params: &[ParamDecl {
            name: "path",
            location: ParamLocation::Query,
            required: false,
            description: Some("相对子路径，可选"),
            schema: SchemaDecl::Str,
        }],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "目录列表",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "设置当前 Web 工作区根",
        description: Some(
            "设置当前 Web 实例的工作区根；发送 `{}` 或空 `path` 表示恢复默认工作区。响应回带规范化路径，实例已绑定其它工作区时 409 `WORKSPACE_ALREADY_SET`。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceSetBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "设置结果（含规范化路径；显式复位时 path 为空串）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceSetResponse")),
            },
            RespDecl {
                status: "4XX",
                description: "路径非法或策略拒绝（JSON，含 ok=false 与 error）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceSetResponse")),
            },
            RespDecl {
                status: "409",
                description: "实例已绑定其他工作区（WORKSPACE_ALREADY_SET）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceSetResponse")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/pick",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "工作区选目录占位（始终 path=null；请在侧栏手动填写路径）",
        description: Some(
            "目录选择占位端点，恒返回 `path: null`，不弹系统对话框；请在侧栏手动填写路径。",
        ),
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "所选路径或 null",
            body: RespBody::Json(SchemaDecl::Ref("WorkspacePickResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/projects",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "列出 Web 项目池状态与项目名",
        description: Some(
            "列出项目池是否启用及已有项目名；项目池未配置时 `enabled:false`，读取目录失败回 5XX JSON `{ok,error}`。",
        ),
        protected: true,
        params: &[],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "项目池状态与项目名列表",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceProjectsListResponse")),
            },
            RespDecl {
                status: "5XX",
                description: "读取项目池目录失败（JSON `{ok,error}`）",
                body: RespBody::Json(SchemaDecl::Object),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/projects",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "按名称打开或新建项目池工作区",
        description: Some(
            "按名称在项目池中打开或新建项目并切换当前工作区；名称非法、项目不存在或策略拒绝回 4XX，创建目录失败回 5XX（均 JSON 带 `ok=false` 与 `error`）。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceProjectPostBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "切换结果（含规范化 path）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceProjectPostResponse")),
            },
            RespDecl {
                status: "4XX",
                description: "名称非法、项目不存在或策略拒绝（JSON，含 ok=false 与 error）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceProjectPostResponse")),
            },
            RespDecl {
                status: "5XX",
                description: "创建项目目录失败（JSON，含 ok=false 与 error）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceProjectPostResponse")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/clone/stream",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "在项目池内 git clone（SSE 进度；成功后切换当前工作区）",
        description: Some(
            "仅当已配置 web_workspace_pool。请求 JSON：url、name，可选 depth、branch。成功路径：phase → log/progress → phase=activate → done(name,path)。墙钟超时 20 分钟。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonInline(clone_stream_body),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "text/event-stream（phase/log/progress/done/error）",
                body: RespBody::Media(&[MediaTypeDecl {
                    media: "text/event-stream",
                    schema: SchemaDecl::Binary,
                }]),
            },
            RespDecl {
                status: "400",
                description: "CLONE_BAD_URL / CLONE_BAD_NAME / CLONE_BAD_DEPTH 等",
                body: RespBody::None,
            },
            RespDecl {
                status: "404",
                description: "CLONE_NO_POOL",
                body: RespBody::None,
            },
            RespDecl {
                status: "409",
                description: "CLONE_DIR_EXISTS",
                body: RespBody::None,
            },
            RespDecl {
                status: "429",
                description: "CLONE_BUSY（并发上限）",
                body: RespBody::None,
            },
            RespDecl {
                status: "503",
                description: "CLONE_NO_GIT",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/search",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "工作区内搜索",
        description: Some(
            "在工作区内按 `WorkspaceSearchBody` 执行搜索，返回 `output` 结果文本；参数或工作区错误不报 4XX，改在 `error` 字段说明。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceSearchBody"),
        }),
        responses: &[RespDecl {
            status: "200",
            description: "搜索结果文本",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceSearchResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/dir",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "在工作区内创建目录，或通过 JSON delete=true 删除目录（与 DELETE 等价）",
        description: Some(
            "在工作区内创建目录；请求体 `delete=true` 时等价于删除目录（与 DELETE 同语义）。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceDirCreateBody"),
        }),
        responses: &[RespDecl {
            status: "200",
            description: "创建结果",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceDirCreateResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/dir",
        method: HttpMethod::Delete,
        tag: "workspace",
        summary: "删除工作区目录（须 confirm=true；非空目录须 recursive=true）",
        description: Some(
            "删除工作区目录；`confirm` 必须为 true，否则拒绝并在响应 `error` 说明（HTTP 仍 200），非空目录需 `recursive=true`。",
        ),
        protected: true,
        params: &[
            PATH_REQUIRED,
            ParamDecl {
                name: "confirm",
                location: ParamLocation::Query,
                required: true,
                description: Some(
                    "必须为 `true`；否则拒绝执行并在响应 `error` 里说明（防误删，HTTP 仍为 200）",
                ),
                schema: SchemaDecl::Bool,
            },
            ParamDecl {
                name: "recursive",
                location: ParamLocation::Query,
                required: false,
                description: Some("为 `true` 时允许删除非空目录；默认只删空目录"),
                schema: SchemaDecl::Bool,
            },
        ],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "删除结果",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceDirDeleteResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/dir/archive",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "将工作区目录打包为 zip（未压缩合计与条目有上限；不跟随符号链接）",
        description: Some(
            "把工作区（或 `path` 子目录）打包为 zip 流返回；未压缩合计与条目数有上限，且不跟随符号链接；路径、非目录或过大回 4XX。",
        ),
        protected: true,
        params: &[ParamDecl {
            name: "path",
            location: ParamLocation::Query,
            required: false,
            description: Some("相对目录；省略或空表示工作区根；禁止 `..`"),
            schema: SchemaDecl::Str,
        }],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "zip 字节",
                body: RespBody::Media(&[MediaTypeDecl {
                    media: "application/zip",
                    schema: SchemaDecl::Binary,
                }]),
            },
            RespDecl {
                status: "4XX",
                description: "路径、非目录或过大（JSON ApiError）",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/file",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "读取工作区内文本文件（有大小上限）",
        description: Some(
            "读取工作区文本文件并按 `encoding` 解码（与 `read_file` 工具一致）；有大小上限，路径或编码错误回 4XX（JSON 带 `error`）。",
        ),
        protected: true,
        params: &[
            PATH_REQUIRED,
            ParamDecl {
                name: "encoding",
                location: ParamLocation::Query,
                required: false,
                description: Some("如 utf-8、gb18030、auto 等，与 `read_file` 工具一致"),
                schema: SchemaDecl::Str,
            },
        ],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "文件文本内容（按 encoding 解码，JSON 包装）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceFileReadResponse")),
            },
            RespDecl {
                status: "4XX",
                description: "路径或编码错误（JSON，含 content 为空与 error）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceFileReadResponse")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/file",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "写入工作区文件",
        description: Some(
            "写入工作区文件（JSON 中的 `content`），成功时响应 `error` 为 null；校验或写盘失败在 `error` 字段说明，HTTP 仍 200。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceFileWriteBody"),
        }),
        responses: &[RespDecl {
            status: "200",
            description: "写入结果",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceFileWriteResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/file",
        method: HttpMethod::Delete,
        tag: "workspace",
        summary: "删除工作区文件（path 单文件；或 paths 批量删除，任一非法则整批拒绝）",
        description: Some(
            "删除单个文件（`path`）或批量删除（`paths`，最多 32 个）；任一非法则整批拒绝、不产生部分删除。",
        ),
        protected: true,
        params: &[
            ParamDecl {
                name: "path",
                location: ParamLocation::Query,
                required: false,
                description: Some("单路径删除的目标相对路径（批量删除时省略）"),
                schema: SchemaDecl::Str,
            },
            ParamDecl {
                name: "paths",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "批量删除：逗号分隔的相对路径列表（最多 32 个；任一非法则整批拒绝、不产生部分删除）",
                ),
                schema: SchemaDecl::Str,
            },
        ],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "删除结果",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceFileDeleteResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/file/raw",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "读取工作区内常见图片原始字节（png/jpg/jpeg/webp/gif；上限 8 MiB）",
        description: Some(
            "读取工作区内 png/jpg/jpeg/webp/gif 图片原始字节（上限 8 MiB，不含 svg）；路径、类型或大小错误回 4XX。",
        ),
        protected: true,
        params: &[ParamDecl {
            name: "path",
            location: ParamLocation::Query,
            required: true,
            description: Some("工作区相对路径；禁止 `..`；不含 svg"),
            schema: SchemaDecl::Str,
        }],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "图片字节",
                body: RespBody::Media(&[
                    MediaTypeDecl {
                        media: "image/png",
                        schema: SchemaDecl::Binary,
                    },
                    MediaTypeDecl {
                        media: "image/jpeg",
                        schema: SchemaDecl::Binary,
                    },
                    MediaTypeDecl {
                        media: "image/webp",
                        schema: SchemaDecl::Binary,
                    },
                    MediaTypeDecl {
                        media: "image/gif",
                        schema: SchemaDecl::Binary,
                    },
                ]),
            },
            RespDecl {
                status: "4XX",
                description: "路径、类型或大小错误（JSON ApiError）",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/file/raw",
        method: HttpMethod::Put,
        tag: "workspace",
        summary: "写入工作区文件原始字节（任意类型；上限 16 MiB；与 POST /workspace/file 的 JSON content 上限一致）",
        description: Some(
            "以 `application/octet-stream` 原始字节写入工作区文件（上限 16 MiB）；`create_only` 目标已存在回 409，`update_only` 目标不存在回 404。",
        ),
        protected: true,
        params: &[
            PATH_REQUIRED_STRICT,
            ParamDecl {
                name: "create_only",
                location: ParamLocation::Query,
                required: false,
                description: Some("为 true 时若目标已存在则 409 WORKSPACE_FILE_EXISTS"),
                schema: SchemaDecl::Bool,
            },
            ParamDecl {
                name: "update_only",
                location: ParamLocation::Query,
                required: false,
                description: Some("为 true 时若目标不存在则 404 WORKSPACE_FILE_MISSING"),
                schema: SchemaDecl::Bool,
            },
        ],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::Binary("application/octet-stream"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已写入",
                body: RespBody::None,
            },
            RespDecl {
                status: "4XX",
                description: "路径、标志冲突或过大（JSON ApiError）",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/file/download",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "读取工作区文件原始字节（任意类型；上限 16 MiB；供 Client 保存到本机）",
        description: Some(
            "以 `application/octet-stream` 返回工作区任意文件字节（上限 16 MiB），供 Client 保存到本机；路径或大小错误回 4XX。",
        ),
        protected: true,
        params: &[PATH_REQUIRED_STRICT],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "文件字节",
                body: RespBody::Media(&[OCTET_STREAM_BIN]),
            },
            RespDecl {
                status: "4XX",
                description: "路径或大小错误（JSON ApiError）",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/file/move",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "移动或重命名工作区常规文件（非目录；可选写入会话变更集）",
        description: Some(
            "移动或重命名工作区内的常规文件（源须是文件而非目录），可选写入会话变更集；路径、冲突或源非文件回 4XX。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceFileMoveBody"),
        }),
        responses: &[
            RespDecl {
                status: "204",
                description: "已移动",
                body: RespBody::None,
            },
            RespDecl {
                status: "4XX",
                description: "路径、冲突或源不是文件（JSON ApiError）",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/git",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "当前工作区 git 状态只读投影（分支 + 脏摘要 + 可选文件清单）",
        description: Some(
            "一律 200，用 `state` 表达可用性：`ok` / `not_a_repo` / `git_unavailable` / `failed`（后者看 `reason_code`）。\
             `dirty` 只代表「当前工作区根下」有未提交改动，**不**代表仓库干净。\
             `source` 为 `probe` / `cache` / `stale_cache`；`refresh=true` 只跳过缓存读，仍回写缓存。\
             `files=true` 才带 `files`（`items` / `truncated` / `limit`），与 `counts` 同一次探测同口径；\
             `path` 为工作区根相对、不带引号或转义，未跟踪目录折叠成一条 `kind=dir`。",
        ),
        protected: true,
        params: &[
            ParamDecl {
                name: "refresh",
                location: ParamLocation::Query,
                required: false,
                description: Some("跳过缓存读，强制重新探测（仍回写缓存）"),
                schema: SchemaDecl::Bool,
            },
            ParamDecl {
                name: "files",
                location: ParamLocation::Query,
                required: false,
                description: Some("返回未提交改动的文件清单（默认不返回，避免高频轮询搬整份列表）"),
                schema: SchemaDecl::Bool,
            },
        ],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "git 状态投影（四态）",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceGitStatusResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/git/stage",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "暂存（`git add`）：按路径，或工作区根下全部",
        description: Some(
            "请求体**显式二选一**：`paths`（工作区根相对，与 `GET /workspace/git?files=true` 的 `files[].path` 同口径）\
             或 `all: true`（`git add -A -- .`，cwd = 工作区根，因此**只**暂存根子树）。都给了 / 都没给 / `paths` 空数组 → \
             **400** `GIT_STAGE_REQUEST_INVALID`（服务端不猜「没说就是全部」）。路径先过工作区既有规则\
             （`WORKSPACE_PATH_INVALID` / `WORKSPACE_PATH_EMPTY`），含 U+FFFD 或**首尾空白**的路径 → **400** \
             `GIT_PATH_UNSUPPORTED`（非 UTF-8 文件名只做过 lossy 解码、带空白的路径 trim 后会命中另一个文件——\
             两种都**不**回写，请到终端暂存）。非 git 工作区 → **400** `GIT_NOT_A_REPO`；\
             git 不可用 → **400** `GIT_UNAVAILABLE`；`git add` 非零退出 → **400** `GIT_STAGE_FAILED`，git / 钩子输出的\
             截断片段（≤800 字符）放在 `details[]` 里 `code = GIT_OUTPUT` 那一条的 `message`；超时 → **504** \
             `GIT_STAGE_TIMEOUT`（**结果未知**，请重读 `GET /workspace/git` 确认）。未设置工作区 → **400** \
             `WORKSPACE_NOT_SET`，工作区根越界/不可用 → **400** `WORKSPACE_OUT_OF_ROOTS`（与 `GET /workspace/git` 的 \
             `reason_code` 同码，文案**不含**绝对路径）。响应 **200** `{staged, status}`：\
             `staged` 是本次真正送进 `git add` 的 pathspec（`all` 模式恒为 `[\".\"]`），`status` 是**暂存后**重新探测的\
             投影，与 `GET /workspace/git` 完全同形状且**恒带** `files`（结论同时回写投影缓存，客户端紧接着的 GET \
             因此不会拿到 TTL 内的旧值）。权限与既有工作区写路由同档（受保护 API 的 Bearer + 路径沙箱），\
             **不**看 `permission_level`——那是 agent 回合的工具面。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceGitStageBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "暂存结果（staged pathspec + 暂存后的状态投影）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceGitStageResponse")),
            },
            RespDecl {
                status: "400",
                description: "GIT_STAGE_REQUEST_INVALID / GIT_PATH_UNSUPPORTED / WORKSPACE_PATH_INVALID / WORKSPACE_PATH_EMPTY / GIT_NOT_A_REPO / GIT_UNAVAILABLE / GIT_STAGE_FAILED / WORKSPACE_NOT_SET / WORKSPACE_OUT_OF_ROOTS",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "504",
                description: "GIT_STAGE_TIMEOUT（结果未知：请重读 GET /workspace/git）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/git/commit",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "提交（`git commit`）：给定 message，提交已暂存的内容",
        description: Some(
            "请求体 `{message}`（必填、`deny_unknown_fields`；服务端只 trim 首尾空白，其余原样经 **stdin** 交给 \
             `git commit --file=- --cleanup=whitespace`）。**不做**空提交、**不**替你 `add -A`、**不**代填身份、\
             **不**在 detached HEAD 上提交；`--no-verify` 永不使用（钩子必须跑，失败要能被看见）。\
             请求层四类**互不相同**：空白 / 纯空白 → **400** `GIT_COMMIT_MESSAGE_EMPTY`（超 10000 字符 → **400** \
             `GIT_COMMIT_MESSAGE_TOO_LONG`）；没有任何已暂存内容 → **409** `GIT_COMMIT_NOTHING_STAGED`（判据取自 \
             `GET /workspace/git` 的**同一份**投影 `counts.staged == 0`）；git 身份不可用（`user.name` / `user.email` \
             未配置或为空，判据 = `git var GIT_AUTHOR_IDENT`）→ **409** `GIT_IDENTITY_UNCONFIGURED`；`head.kind == detached` \
             → **409** `GIT_HEAD_DETACHED`。另有两类会出事故的状态：索引有未解决冲突 → **409** `GIT_INDEX_CONFLICTED`；\
             仓库正处于 merge / rebase / cherry-pick 等操作中 → **409** `GIT_OPERATION_IN_PROGRESS`（消息里点名标记文件）。\
             `git commit` 非零退出时看 HEAD 动没动：**没动** → **409** `GIT_COMMIT_FAILED`（钩子失败等，**确定**未产生\
             新提交）；**动了** → **409** `GIT_COMMIT_UNKNOWN`（提交可能已产生）；两种都把 git / 钩子输出的截断片段\
             （≤800 字符）放在 `details[]` 里 `code = GIT_OUTPUT` 那一条的 `message`。超时（服务端上限 300 秒，钩子可能\
             仍在跑）→ **504** `GIT_COMMIT_TIMEOUT`，**结果未知**：请重读 `GET /workspace/git` 自证（服务端不会把超时\
             写成「已提交」）。非 git 工作区 → **400** `GIT_NOT_A_REPO`；git 不可用 → **400** `GIT_UNAVAILABLE`；未设置\
             工作区 → **400** `WORKSPACE_NOT_SET`；工作区根越界/不可用 → **400** `WORKSPACE_OUT_OF_ROOTS`（与 \
             `GET /workspace/git` 的 `reason_code` 同码，文案**不含**绝对路径）；探测失败时用 `GIT_PROBE_*`。\
             响应 **200** `{oid, short_oid, status}`：`oid` / `short_oid` 是本次新提交，`status` 是\
             **提交后**重新探测的投影（与 `GET /workspace/git` 同形状、**恒带** `files`，并回写投影缓存）。\
             权限与既有工作区写路由同档（Bearer + 路径沙箱），**不**看 `permission_level`。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceGitCommitBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "提交结果（oid / short_oid + 提交后的状态投影）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceGitCommitResponse")),
            },
            RespDecl {
                status: "400",
                description: "GIT_COMMIT_MESSAGE_EMPTY / GIT_COMMIT_MESSAGE_TOO_LONG / GIT_NOT_A_REPO / GIT_UNAVAILABLE / WORKSPACE_NOT_SET / WORKSPACE_OUT_OF_ROOTS / GIT_PROBE_TIMEOUT / GIT_PROBE_FAILED / GIT_PROBE_UNPARSABLE",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "409",
                description: "GIT_COMMIT_NOTHING_STAGED / GIT_IDENTITY_UNCONFIGURED / GIT_HEAD_DETACHED / GIT_INDEX_CONFLICTED / GIT_OPERATION_IN_PROGRESS / GIT_COMMIT_FAILED / GIT_COMMIT_UNKNOWN",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "504",
                description: "GIT_COMMIT_TIMEOUT（结果未知：请重读 GET /workspace/git）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/profile",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "项目画像 Markdown",
        description: Some(
            "返回当前工作区的项目画像 Markdown；受 `project_profile_inject_enabled` 与 `project_profile_inject_max_chars` 控制，关闭或上限为 0 时返回空正文。错误放在响应 `error` 字段。",
        ),
        protected: true,
        params: &[],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "画像",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceProfileResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/changelog",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "本会话工作区变更集 Markdown + 结构化文件表",
        description: Some(
            "返回本会话累计的工作区变更集：`markdown`（与注入模型的正文同源）与 `files`（结构化：逐路径 + `status` = `added` / `modified` / `deleted` / `unchanged` + `hunk_count`（当前 diff 的 `@@` 段数，= `hunks` 还原可用的下标范围，非 `modified` 恒 0），顺序 = 首次触碰顺序）。`files` 与 `markdown` 出自同一次读取（`snapshot_markdown_with_entries`，一次加锁）；`markdown` 的 diff 段落受 `session_workspace_changelist_max_chars`（字符）预算裁剪，`files` 只受**条数**上限 `files_limit`（= 500）约束——两个预算互不裁剪。**超限不静默截断**：`files_total` 是全量条数、`files_limit` 回显生效上限、`files_truncated` = `files.len() < files_total`（被截掉的条目连 `hunk_count` 都不算）。单文件 unified diff 走 `GET /workspace/changelog/diff`（按需，省得把全部 diff 塞进列表）。变更集**随会话库落盘**（`crabmate_changelist` 表，SQLite 后端才持久化；内存后端仅进程内）。`conversation_id` 非法时不报 4XX，改在响应 `error` 里说明。",
        ),
        protected: true,
        params: &[ParamDecl {
            name: "conversation_id",
            location: ParamLocation::Query,
            required: false,
            description: Some(
                "可选会话 id（与 `x-conversation-id` 同一命名空间，仅字母、数字与 `- _ . :`，长度上限 128）；非法时在响应 `error` 里说明，不报 4XX",
            ),
            schema: SchemaDecl::Str,
        }],
        request: None,
        responses: &[RespDecl {
            status: "200",
            description: "变更集",
            body: RespBody::Json(SchemaDecl::Ref("WorkspaceChangelogResponse")),
        }],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/changelog/diff",
        method: HttpMethod::Get,
        tag: "workspace",
        summary: "单路径 unified diff（按需，只读）",
        description: Some(
            "按需取**一个**变更集路径的 unified diff（列表 `GET /workspace/changelog` 默认不带 diff——\
             那会把「点开一个文件才需要」的东西摊到每次列表请求上，而 markdown 的默认预算只有 12000 字符）。\
             查询参数 `path`（必填，就是 `files[].path` 那个字符串）与 `conversation_id`（可选）。\
             **`path` 不做 trim / 规范化**：变更集的 key 是写工具给的路径，`\" a.txt\"` 与 `\"a.txt\"` 是两个文件，\
             查不到即 **404** `CHANGELOG_PATH_NOT_FOUND`；缺省或空串 → **400** `WORKSPACE_PATH_EMPTY`。\
             这个端点只做一次 map 查表，**不做路径解析**，所以没有越界面（被 `files_limit` 截掉的条目仍可单独取）。\
             `diff` 与 markdown 里那块**同一个生成器**（`unified_diff_for`：`context_radius(3)` + `a/<path>` / `b/<path>` 头），\
             所以 `@@` 段数与 `hunk_count` 在**未截断时严格相等**；长度上限 6000 **字符**，超了截断并置\
             `diff_truncated`（给前缀，不是空串）——**截断时 `@@` 可能少于 `hunk_count`**（后者按全文算），\
             别拿截断后的段数去对齐 `hunks` 还原的下标。`revision` 与\
             `GET /workspace/changelog` 同一口径（可用来判断「这份 diff 是不是我刚拉的列表那一版」）。\
             其它错误：**400** `INVALID_CONVERSATION_ID` / `WORKSPACE_CHANGELIST_DISABLED`。\
             权限与既有工作区读路由同档（Bearer + 路径沙箱），**不**看 `permission_level`。",
        ),
        protected: true,
        params: &[
            ParamDecl {
                name: "conversation_id",
                location: ParamLocation::Query,
                required: false,
                description: Some(
                    "可选会话 id（与 `x-conversation-id` 同一命名空间，仅字母、数字与 `- _ . :`，长度上限 128）；非法时 400 `INVALID_CONVERSATION_ID`",
                ),
                schema: SchemaDecl::Str,
            },
            ParamDecl {
                name: "path",
                location: ParamLocation::Query,
                required: true,
                description: Some(
                    "变更集里的路径（= `files[].path`，**原样**查表、不 trim 不规范化）；不在变更集里 → 404 `CHANGELOG_PATH_NOT_FOUND`",
                ),
                schema: SchemaDecl::Str,
            },
        ],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "单路径 diff（revision / path / status / hunk_count / diff / diff_truncated）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceChangelogDiffResponse")),
            },
            RespDecl {
                status: "400",
                description: "INVALID_CONVERSATION_ID / WORKSPACE_PATH_EMPTY / WORKSPACE_CHANGELIST_DISABLED",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "404",
                description: "CHANGELOG_PATH_NOT_FOUND（该路径不在本会话的变更集里）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/workspace/changelog/restore",
        method: HttpMethod::Post,
        tag: "workspace",
        summary: "把会话变更集里的路径还原到「会话内首次触碰」基线",
        description: Some(
            "语义 = 把变更集记的 `baseline` **写回磁盘**（不碰 git，非 git 工作区同样可用）：`baseline` 不存在的路径（会话内新建）→ 删除；`current` 不存在的路径（会话内删除）→ 写回基线；磁盘已等于基线 → `skipped`（幂等）。**只还原变更集里的路径**——`run_command` 等没走 `record_mutation` 的改动不在范围内，响应的 `residual` 用来说明「工作区里还有别的 dirty」（非 git 工作区省略该字段），别把它当「已回到会话开始前」。两种粒度**二选一**：`paths`（整文件，缺省 = 全部，给了必须都在变更集里，否则 **400** `INVALID_RESTORE_PATHS`）或 `hunks`（按 hunk：`[{path, indices}]`，下标取自 `files[i].hunk_count`、与 markdown 的 `@@` 段同分组；**只支持 `modified`** 的文件，越界 / 非 modified / 空 `hunks` / 空 `indices` → 400；同一路径多次出现 → 下标取并集；结果写的是**混合**文件、`current` 随之更新、`hunks_restored` 里回报）。请求体 `{conversation_id?, expected_revision, paths? | hunks?}`：`expected_revision` 必须是 `GET /workspace/changelog` 回的那份 `revision`，对不上 **409** `CHANGELIST_REVISION_MISMATCH`（校验期间又前进也按这条）。**要么全做要么不做**：先逐路径校验磁盘现状（须等于记录的 `current`，或已等于 `baseline`），任一不符 → **409** `RESTORE_CONFLICT`（消息里列冲突路径）且一个文件都不写。变更集**随会话库落盘**（`crabmate_changelist` 表）：重启 `serve` 后仍可还原；内存后端不落盘。权限与既有工作区写路由同档（受保护 API 的 Bearer + 路径沙箱），**不**看 `permission_level`——那是 agent 回合的工具面。",
        ),
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("WorkspaceChangelogRestoreBody"),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "还原结果（restored / deleted / skipped / revision / residual）",
                body: RespBody::Json(SchemaDecl::Ref("WorkspaceChangelogRestoreResponse")),
            },
            RespDecl {
                status: "400",
                description: "参数错误：INVALID_CONVERSATION_ID / INVALID_RESTORE_PATHS / WORKSPACE_CHANGELIST_DISABLED / WORKSPACE_UNAVAILABLE",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "409",
                description: "CHANGELIST_REVISION_MISMATCH（变更集已前进）或 RESTORE_CONFLICT（磁盘被改过，未做任何还原）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
            RespDecl {
                status: "500",
                description: "落盘失败：RESTORE_WRITE_FAILED / RESTORE_DELETE_FAILED（已做的写入不回滚）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    WORKSPACE_DECLS
}
