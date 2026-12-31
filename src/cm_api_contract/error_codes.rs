//! 机器可读 HTTP / SSE 错误码常量（与 `docs/命令行契约.md`、`docs/SSE协议.md` 对齐）。

/// 未授权或 Bearer / X-API-Key 无效。
pub const UNAUTHORIZED: &str = "UNAUTHORIZED";
/// 队列已满。
pub const QUEUE_FULL: &str = "QUEUE_FULL";
/// `/chat`、`/chat/stream` 进程内限流（区别于上游模型配额 `LLM_RATE_LIMIT`）。
pub const RATE_LIMITED: &str = "RATE_LIMITED";
/// 流式任务已结束或不可恢复。
pub const STREAM_JOB_GONE: &str = "STREAM_JOB_GONE";
/// 客户端声明的 SSE 协议版本低于服务端（非 0）。
pub const SSE_PROTOCOL_MISMATCH: &str = "SSE_PROTOCOL_MISMATCH";
/// 客户端声明的 SSE 协议版本高于服务端。
pub const SSE_CLIENT_TOO_NEW: &str = "SSE_CLIENT_TOO_NEW";
/// 客户端声明的 SSE 协议版本为 0（非法）。
pub const INVALID_SSE_CLIENT_PROTOCOL: &str = "INVALID_SSE_CLIENT_PROTOCOL";
/// 调用 LLM 前缺少 API 密钥。
pub const LLM_API_KEY_REQUIRED: &str = "LLM_API_KEY_REQUIRED";
/// 工作区未设置。
pub const WORKSPACE_NOT_SET: &str = "WORKSPACE_NOT_SET";
/// 配置热重载失败。
pub const CONFIG_RELOAD_FAILED: &str = "CONFIG_RELOAD_FAILED";
/// 会话存储后端切换失败。
pub const SESSION_STORE_SWITCH_FAILED: &str = "SESSION_STORE_SWITCH_FAILED";
/// 审批会话 id 无效。
pub const INVALID_APPROVAL_SESSION_ID: &str = "INVALID_APPROVAL_SESSION_ID";
/// 审批决策无效。
pub const INVALID_APPROVAL_DECISION: &str = "INVALID_APPROVAL_DECISION";
/// 找不到审批会话。
pub const APPROVAL_SESSION_NOT_FOUND: &str = "APPROVAL_SESSION_NOT_FOUND";
/// 审批会话已关闭。
pub const APPROVAL_SESSION_CLOSED: &str = "APPROVAL_SESSION_CLOSED";
/// 会话 id 无效。
pub const INVALID_CONVERSATION_ID: &str = "INVALID_CONVERSATION_ID";
/// `permission_level` 取值非法（`POST /chat*`、`POST /conversation/state`）。
pub const INVALID_PERMISSION_LEVEL: &str = "INVALID_PERMISSION_LEVEL";
/// `session_mode` 取值非法。
pub const INVALID_SESSION_MODE: &str = "INVALID_SESSION_MODE";
/// `agent_role` 未知或格式非法。
pub const INVALID_AGENT_ROLE: &str = "INVALID_AGENT_ROLE";
/// `POST /conversation/state` 没给任何字段（空 patch）。
pub const EMPTY_CONVERSATION_STATE_PATCH: &str = "EMPTY_CONVERSATION_STATE_PATCH";
/// `PATCH /conversation/{conversation_id}` 的 `title` 非法：空 / 纯空白 / 含控制字符 / 超长。
///
/// 刻意不静默回落：空标题不是「清除」（那是 JSON `null` 的语义），把两者混起来会让
/// 客户端拼错一个字段就悄悄抹掉用户的标题。
pub const INVALID_CONVERSATION_TITLE: &str = "INVALID_CONVERSATION_TITLE";
/// `PATCH /conversation/{conversation_id}` 没给 `title` 字段（空 patch）。
pub const EMPTY_CONVERSATION_TITLE_PATCH: &str = "EMPTY_CONVERSATION_TITLE_PATCH";
/// 会话存储写入失败（锁中毒 / SQLite 报错 / 阻塞任务崩溃）。
///
/// 与 [`CONVERSATION_NOT_FOUND`] 分开：库故障不能伪装成「会话不存在」，
/// 否则磁盘满、库锁住会被误判成客户端传错了 id。
pub const CONVERSATION_STORE_ERROR: &str = "CONVERSATION_STORE_ERROR";
/// 会话不存在。
pub const CONVERSATION_NOT_FOUND: &str = "CONVERSATION_NOT_FOUND";
/// 会话 revision 未知。
pub const CONVERSATION_REVISION_UNKNOWN: &str = "CONVERSATION_REVISION_UNKNOWN";
/// 乐观锁冲突。
pub const CONVERSATION_CONFLICT: &str = "CONVERSATION_CONFLICT";
/// 用户数据（`prefs.json` / `web_sessions.json`）乐观锁冲突：`If-Match` 与盘上 `revision` 不符（`#1621`）。
pub const USER_DATA_CONFLICT: &str = "USER_DATA_CONFLICT";
/// `If-Match` 形状非法：须是单个强 ETag `"<revision>"`，或 `*` / 缺省（`#1621`）。
pub const INVALID_IF_MATCH: &str = "INVALID_IF_MATCH";
/// 用户消息过大。
pub const MESSAGE_TOO_LARGE: &str = "MESSAGE_TOO_LARGE";
/// SSE 编码失败兜底。
pub const SSE_ENCODE: &str = "SSE_ENCODE";
/// 内部错误。
pub const INTERNAL_ERROR: &str = "INTERNAL_ERROR";
/// 后台任务 id 不存在 / 从未创建（`GET /tools/jobs/{id}`、`POST .../cancel`）。
pub const JOB_NOT_FOUND: &str = "JOB_NOT_FOUND";
/// 后台任务已过 TTL+宽限被清理。
pub const JOB_EXPIRED: &str = "JOB_EXPIRED";
/// 请求头 `X-Workspace-Root` 与任务归属 workspace 不符。
pub const JOB_OWNERSHIP_MISMATCH: &str = "JOB_OWNERSHIP_MISMATCH";
/// `DELETE /memory/{id}` 路径参数不是十进制整数（`i64`）。
pub const INVALID_MEMORY_ID: &str = "INVALID_MEMORY_ID";
/// `GET /memory/list` 的 `kind` 不是受支持的枚举值。
pub const INVALID_MEMORY_KIND: &str = "INVALID_MEMORY_KIND";
/// 长期记忆（LTM）未启用（配置关闭或运行时未装配）。
pub const LONG_TERM_MEMORY_DISABLED: &str = "LONG_TERM_MEMORY_DISABLED";
/// 工具名路径参数格式非法（长度 > 128 或含 `[A-Za-z0-9_.:-]` 之外字符）。
pub const INVALID_TOOL_NAME: &str = "INVALID_TOOL_NAME";
/// 工具名未在任一来源注册（`GET/PUT /tools/{tool_name}*`）。
pub const TOOL_NOT_FOUND: &str = "TOOL_NOT_FOUND";
/// 工作区动态工具定义文件校验失败（`plugins/*.json`）。
pub const INVALID_PLUGIN_DEFINITION: &str = "INVALID_PLUGIN_DEFINITION";
/// 工作区动态工具文件不存在（`GET /tools/plugins/{file}`）。
pub const PLUGIN_NOT_FOUND: &str = "PLUGIN_NOT_FOUND";
/// skills 元工具调用失败。
pub const SKILL_INVOKE_FAILED: &str = "SKILL_INVOKE_FAILED";
/// `GET /tools` 的 `source` / `category` 查询参数不是受支持的枚举值（或 `limit`/`offset` 非法）。
pub const INVALID_TOOL_FILTER: &str = "INVALID_TOOL_FILTER";

/// `/workspace/git`：git 探测超出超时预算。
pub const GIT_PROBE_TIMEOUT: &str = "GIT_PROBE_TIMEOUT";
/// `/workspace/git`：git 子命令非零退出。
pub const GIT_PROBE_FAILED: &str = "GIT_PROBE_FAILED";
/// `/workspace/git`：`--porcelain=v2` 输出不符合约定形状（不猜，直接失败）。
pub const GIT_PROBE_UNPARSABLE: &str = "GIT_PROBE_UNPARSABLE";
/// 工作区根无法解析或不在 `workspace_allowed_roots` 内。
pub const WORKSPACE_OUT_OF_ROOTS: &str = "WORKSPACE_OUT_OF_ROOTS";

/// `POST /workspace/git/stage`：`paths` 与 `all` 二选一被破坏（都给了 / 都没给 / `paths` 空数组）。
pub const GIT_STAGE_REQUEST_INVALID: &str = "GIT_STAGE_REQUEST_INVALID";
/// `POST /workspace/git/*`：路径含 U+FFFD —— 那是非 UTF-8 文件名的 lossy 结果（#1498 遗留），
/// 回写可能落到**另一个**路径上，故一律拒绝。
pub const GIT_PATH_UNSUPPORTED: &str = "GIT_PATH_UNSUPPORTED";
/// `POST /workspace/git/*`：工作区根不是 git 工作树。
pub const GIT_NOT_A_REPO: &str = "GIT_NOT_A_REPO";
/// `POST /workspace/git/*`：找不到 / 起不来 `git` 可执行文件。
pub const GIT_UNAVAILABLE: &str = "GIT_UNAVAILABLE";
/// `POST /workspace/git/stage`：`git add` 非零退出（路径不在改动集里、仓库状态不允许…）。
pub const GIT_STAGE_FAILED: &str = "GIT_STAGE_FAILED";
/// `POST /workspace/git/stage`：`git add` 超时（不确定是否已暂存了部分路径）。
pub const GIT_STAGE_TIMEOUT: &str = "GIT_STAGE_TIMEOUT";
/// `POST /workspace/git/*`：起不来子进程 / 读不到结果等**服务端侧**失败（不是 git 的判定）。
pub const GIT_WRITE_FAILED: &str = "GIT_WRITE_FAILED";
/// `POST /workspace/git/commit`：commit message 为空或纯空白（**不**做空提交）。
pub const GIT_COMMIT_MESSAGE_EMPTY: &str = "GIT_COMMIT_MESSAGE_EMPTY";
/// `POST /workspace/git/commit`：commit message 超过上限（不是上传通道）。
pub const GIT_COMMIT_MESSAGE_TOO_LONG: &str = "GIT_COMMIT_MESSAGE_TOO_LONG";
/// `POST /workspace/git/commit`：索引里没有任何已暂存内容（**不**替你 `add -A` 后提交）。
pub const GIT_COMMIT_NOTHING_STAGED: &str = "GIT_COMMIT_NOTHING_STAGED";
/// `POST /workspace/git/commit`：HEAD 是 detached（提交落不到任何分支上）。
pub const GIT_HEAD_DETACHED: &str = "GIT_HEAD_DETACHED";
/// `POST /workspace/git/commit`：索引里还有未解决的合并冲突。
pub const GIT_INDEX_CONFLICTED: &str = "GIT_INDEX_CONFLICTED";
/// `POST /workspace/git/commit`：仓库正处于进行中的 git 操作（merge / rebase / cherry-pick …）。
pub const GIT_OPERATION_IN_PROGRESS: &str = "GIT_OPERATION_IN_PROGRESS";
/// `POST /workspace/git/commit`：git 身份（`user.name` / `user.email`）不可用。
pub const GIT_IDENTITY_UNCONFIGURED: &str = "GIT_IDENTITY_UNCONFIGURED";
/// `POST /workspace/git/commit`：`git commit` 非零退出且 HEAD **未**前进（钩子失败等）——
/// 确定没有产生新提交，git / 钩子输出片段在 `details[]` 里。
pub const GIT_COMMIT_FAILED: &str = "GIT_COMMIT_FAILED";
/// `POST /workspace/git/commit`：`git commit` 非零退出但 HEAD **已**前进（如 post-commit
/// 类钩子报错）——提交可能已产生，请重读 `GET /workspace/git` 确认。
pub const GIT_COMMIT_UNKNOWN: &str = "GIT_COMMIT_UNKNOWN";
/// `POST /workspace/git/commit`：`git commit` 超时（钩子未回）——结果未知，重读 `GET /workspace/git` 自证。
pub const GIT_COMMIT_TIMEOUT: &str = "GIT_COMMIT_TIMEOUT";

/// `POST /chat*` 的 `plan_confirmation.plan_id` 在当前会话（或当前构建）里**找不到**对应计划
/// （`#1660` 切片 C）。与 [`CONVERSATION_CONFLICT`] 分开：这是「计划失效」，不是写冲突。
pub const PLAN_NOT_FOUND: &str = "PLAN_NOT_FOUND";
/// `plan_confirmation.expected_revision` 落后于会话当前 `revision`（被 `/chat/branch` 截断或又有新回合）。
pub const PLAN_STALE: &str = "PLAN_STALE";
/// `plan_confirmation` 的形状 / 取值非法（`plan_id` 形状、`steps` 空 / 超 12 步 / id 语法 / 重复 …）。
pub const PLAN_INVALID: &str = "PLAN_INVALID";
/// 带 `plan_confirmation` 的请求没有同时声明 `session_mode: "act"` —— 服务端**不**替你切模式或抬权限。
pub const PLAN_CONFIRMATION_REQUIRES_ACT: &str = "PLAN_CONFIRMATION_REQUIRES_ACT";
