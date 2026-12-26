//! Cargo/Rust、GitHub CLI、前端/Python 工具参数。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

// ── Cargo / Rust ─────────────────────────────────────────────────

// 注意：`release` / `package` / `bin` / `features` 在这三个 Args 里各写一份，字段 doc 也因此
// 各重复一遍 —— schemars 的 `description` 只接受字面量，没法引用共享常量（见 `AGENTS.md` §4.7、
// #1534 原则二的降级处理）。改这些字段的语义时三处要一起改。

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct CargoCommonCliArgs {
    /// 追加 `--release`：用 release profile 构建并检查（不传则用 dev profile）。
    pub release: Option<bool>,
    /// 追加 `--all-targets`：把 lib / bin / test / bench / example 全部纳入检查范围。
    /// 不传则只检查默认目标。
    pub all_targets: Option<bool>,
    /// 追加 `--package <名字>`：workspace 里只检查指定的 crate。
    pub package: Option<String>,
    /// 追加 `--bin <名字>`：只检查指定的二进制目标。
    pub bin: Option<String>,
    /// 追加 `--features <列表>`：**单个字符串**，多个特性用逗号分隔（如 `"archive-tools,project_metrics"`），不是数组。
    pub features: Option<String>,
    /// `true` 时后台执行（默认 `false`）：创建后台任务并立即返回启动 `tool_result`
    /// （含 `tool_job_id` / `tool_job_poll_url` / `tool_job_status`），轮询/取消走后台任务端点。
    /// 需 `[tool_registry] background_jobs_enabled` 且该工具（`cargo_check` / `cargo_clippy`）
    /// 在 `background_job_async_tools` 白名单内。
    #[serde(rename = "async")]
    pub async_: Option<bool>,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct CargoTestArgs {
    /// 追加 `--release`：用 release profile 构建并测试（不传则用 dev profile）。
    pub release: Option<bool>,
    /// 追加 `--package <名字>`：workspace 里只测指定的 crate。
    pub package: Option<String>,
    /// 追加 `--bin <名字>`：只测该二进制目标里的用例。
    pub bin: Option<String>,
    /// 追加 `--features <列表>`：**单个字符串**，多个特性用逗号分隔（如 `"archive-tools,project_metrics"`），不是数组。
    pub features: Option<String>,
    /// 测试名过滤器，作为**位置参数**传给 `cargo test`：只跑名字匹配的用例（等价 `cargo test <filter>`）。
    pub test_filter: Option<String>,
    /// `true` 时追加 `-- --nocapture`：连**通过**的用例也把 stdout/stderr 直接打出来
    /// （默认只显示失败用例的输出）。与 `test_filter` 互相独立，可单独使用。
    pub nocapture: Option<bool>,
    /// `true` 时后台执行（默认 `false`）：创建后台任务并立即返回启动 `tool_result`
    /// （含 `tool_job_id` / `tool_job_poll_url` / `tool_job_status`），轮询/取消走后台任务端点。
    /// 需 `[tool_registry] background_jobs_enabled` 且 `cargo_test` 在 `background_job_async_tools` 白名单内。
    #[serde(rename = "async")]
    pub async_: Option<bool>,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct CargoRunArgs {
    /// 追加 `--release`：用 release profile 构建并运行（不传则用 dev profile）。
    pub release: Option<bool>,
    /// 追加 `--package <名字>`：workspace 里只针对指定的 crate。
    pub package: Option<String>,
    /// 追加 `--bin <名字>`：指定要运行的二进制目标。
    pub bin: Option<String>,
    /// 追加 `--features <列表>`：**单个字符串**，多个特性用逗号分隔（如 `"archive-tools,project_metrics"`），不是数组。
    pub features: Option<String>,
    /// 透传给程序自身的参数：以 `--` 分隔追加到 `cargo run` 之后（如 `["--port","9000"]`）。
    pub args: Option<Vec<String>>,
    /// `true` 时后台执行（默认 `false`）：创建后台任务并立即返回启动 `tool_result`
    /// （含 `tool_job_id` / `tool_job_poll_url` / `tool_job_status`），轮询/取消走后台任务端点。
    /// 需 `[tool_registry] background_jobs_enabled` 且 `cargo_run` 在 `background_job_async_tools` 白名单内。
    /// `cargo run` 常是长期运行的程序：后台发起后请用 `background_job_wait` 等到终态或命中日志，
    /// 不要反复 `background_job status` 轮询。
    #[serde(rename = "async")]
    pub async_: Option<bool>,
}

/// `rust_analyzer` 入参：`action` 选择器 + 各动作字段的并集（按 action 取用，多余字段被忽略）。
///
/// 合并自原 8 个 `rust_analyzer_*` 工具——它们的 parameters 只是同一组字段的不同子集，
/// 合并后 schema 不再把 `path` / `line` / `character` / `server_path` 重复发 8 遍。
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RustAnalyzerArgs {
    /// 要执行的 LSP 请求。
    pub action: RustAnalyzerAction,
    /// 工作区内相对路径。**全部 action 必填**（`workspace_symbol` 也用它做 `didOpen` 的锚点）。
    pub path: String,
    /// **0-based**；`document_symbol` / `workspace_symbol` 不需要。
    #[schemars(range(min = 0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[schemars(range(min = 0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_path: Option<String>,
    #[schemars(range(min = 0, max = 5000))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_after_open_ms: Option<u32>,
    /// 仅 `find_references`（默认 true）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_declaration: Option<bool>,
    /// 仅 `document_symbol`（默认 500，上限 5000）。
    #[schemars(range(min = 1, max = 5000))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_symbols: Option<u32>,
    /// 仅 `workspace_symbol`（**必填**，符号名/模糊串）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// 仅 `workspace_symbol`（默认 64，上限 500）。
    #[schemars(range(min = 1, max = 500))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_results: Option<u32>,
}

/// `rust_analyzer` 的 action 取值；与 `rust_ide::RaLspOp` 一一对应。
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RustAnalyzerAction {
    /// `textDocument/definition`
    GotoDefinition,
    /// `textDocument/references`
    FindReferences,
    /// `textDocument/hover`
    Hover,
    /// `textDocument/documentSymbol`
    DocumentSymbol,
    /// `textDocument/implementation`
    GotoImplementation,
    /// `textDocument/typeDefinition`
    GotoTypeDefinition,
    /// `textDocument/documentHighlight`
    DocumentHighlight,
    /// `workspace/symbol`
    WorkspaceSymbol,
}

// ── GitHub CLI ───────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum GhPrMergeMethod {
    Merge,
    Squash,
    Rebase,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum GhPrReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

// 校验不对称（有意）：`gh_issue_create.labels` 只 trim + 跳过空串，不拦 `..` / 前导 `/`；
// `gh_pr.add_label` 等 6 个字段走 `is_safe_token_item`，这两类值会被拒。改任一侧时留意另一侧。
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct GhIssueCreateArgs {
    /// Issue 标题：**单行文本**，不得含换行（`\n` / `\r`）；正文请放 `body`。
    pub title: String,
    /// Issue 正文（Markdown）。经临时文件传 `--body-file`，可放任意长文本与换行，不必自己转义。
    pub body: Option<String>,
    /// 目标仓库（`owner/name`，走 `-R`）；省略时用当前工作区的仓库。
    pub repo: Option<String>,
    /// 要添加的标签名，逐个转成 `--label`（可给多个）。
    pub labels: Option<Vec<String>>,
    /// 指派给某个 GitHub 用户名（`--assignee`）。
    pub assignee: Option<String>,
    /// `true` 时用浏览器打开、不打印正文（`--web`）。
    pub web: Option<bool>,
    /// 追加给 `gh issue create` 的原始参数（如 `["--milestone", "v1"]`）。不得含 `..` 或以 `/` 开头，
    /// 也不得含已由本工具字段实现的 flag（`-t`/`--title`、`-b`/`--body`、`-F`/`--body-file`、`-l`/`--label`、
    /// `-a`/`--assignee`、`-R`/`--repo`、`-w`/`--web`、`-e`/`--editor`）——那是用未校验值覆盖已校验字段，会被拒。
    pub extra_args: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct GhReleaseCreateArgs {
    /// Release 的 tag 名（如 `v0.9.1`）；tag 尚未存在时由 `target` 决定创建点。
    /// 不得含 `..` 或以 `/` 开头（与 `extra_args` 同一套安全约束）。
    pub tag: String,
    /// Release 标题（`--title`）；省略时用 tag 名。
    pub title: Option<String>,
    /// 发布说明（Markdown）。经临时文件传 `--notes-file`，可放任意长文本与换行。
    pub notes: Option<String>,
    /// 目标仓库（`owner/name`，走 `-R`）；省略时用当前工作区的仓库。
    pub repo: Option<String>,
    /// `--target <分支或 commit>`：tag 尚不存在时从该点创建。
    pub target: Option<String>,
    /// `true` 时存为草稿、不立即发布（`--draft`）。
    pub draft: Option<bool>,
    /// `true` 时标记为预发布（`--prerelease`），不会被选为 latest。
    pub prerelease: Option<bool>,
    /// `true` 时用浏览器打开、不打印正文（`--web`）。
    pub web: Option<bool>,
    /// 当 `notes` 为空时，自最近 tag 至 HEAD 的 commit 列表生成 notes 草稿。
    pub auto_notes: Option<bool>,
    /// `auto_notes` 生成草稿时最多取多少个 commit（1～500）。
    #[schemars(range(min = 1, max = 500))]
    pub max_commits: Option<u32>,
    /// 追加给 `gh release create` 的原始参数（如 `["--generate-notes"]`）。不得含 `..` 或以 `/` 开头，
    /// 也不得含已由本工具字段实现的 flag（`-t`/`--title`、`-n`/`--notes`、`-F`/`--notes-file`、
    /// `-R`/`--repo`、`--target`、`-d`/`--draft`、`-p`/`--prerelease`、`-w`/`--web`）——会被当成覆盖已校验字段而拒。
    pub extra_args: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
#[allow(clippy::upper_case_acronyms)] // JSON Schema 与 `gh api` 使用全大写 HTTP 方法名
pub enum GhApiMethod {
    GET,
    HEAD,
    POST,
    PATCH,
    PUT,
    DELETE,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GhApiArgs {
    /// `gh api` 相对端点路径（无前导 `/`，如 `repos/owner/repo/pulls`）。字符集受限：仅字母数字与 `/ _ . @ - :`，且不得含查询串 `?`；查询参数请改用 `query`。
    pub path: String,
    /// HTTP 方法，默认 `GET`。工具**总是显式**传 `--method`——`gh` 见到 `-f` 会默认改用 POST，
    /// 只有显式指定才能保证 `GET` 不被翻转。
    pub method: Option<GhApiMethod>,
    /// 请求体，**必须是合法 JSON 字符串**（否则直接拒绝）；`GET` 请求带非空 body 同样被拒。
    /// 经 stdin 交给 `gh api`，不必自己拼 `--input`。
    pub body: Option<String>,
    /// URL 查询参数（对象，如 `{"state":"open","per_page":50}`）。值须为字符串/数字/布尔，键仅字母数字与 `- _ .`。
    /// 工具会把它们 percent-encode 后拼进 endpoint URL 的 query string——**所有方法上落点一致**（不会变成请求体字段），
    /// 无需手动拼接查询串；`path` 里写 `?` 仍会被拒。
    pub query: Option<JsonValue>,
    /// 追加给 `gh api` 的原始参数（如 `["--paginate"]`），用于 `query` 覆盖不到的少量 flag。不得含 `..` 或以 `/` 开头；
    /// `-f` / `-F` / `-X` / `--field` / `--raw-field` / `--input` / `--method` 一律拒（query 走 `query`、body 走 `body`、方法走 `method`）。
    pub extra_args: Option<Vec<String>>,
}

// ── Python ────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct PytestRunArgs {
    pub test_path: Option<String>,
    pub keyword: Option<String>,
    pub markers: Option<String>,
    pub quiet: Option<bool>,
    #[schemars(range(min = 1))]
    pub maxfail: Option<u32>,
    pub nocapture: Option<bool>,
    /// `true` 时后台执行（默认 `false`）：创建后台任务并立即返回启动 `tool_result`
    /// （含 `tool_job_id` / `tool_job_poll_url` / `tool_job_status`），轮询/取消走后台任务端点。
    /// 需 `[tool_registry] background_jobs_enabled` 且 `pytest_run` 在 `background_job_async_tools` 白名单内。
    #[serde(rename = "async")]
    pub async_: Option<bool>,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default)]
pub struct PythonSnippetRunArgs {
    pub code: String,
    pub use_uv: Option<bool>,
    #[schemars(range(min = 1, max = 600))]
    pub timeout_secs: Option<u32>,
}

// ── 合并后的动作分发工具（`gh_pr` / `gh_run`）─────────────────────

/// `github_cli::gh_pr` 的动作选择器。
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GhPrAction {
    Checks,
    Create,
    Merge,
    Review,
    Comment,
    Edit,
    BodyDraft,
}

/// `github_cli::gh_pr` 入参：动作 + 各动作字段的并集。
///
/// 只取用 `action` 对应动作的字段，其余字段被忽略；`deny_unknown_fields` 仍拦住拼错的键。
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GhPrArgs {
    /// 要执行的 PR 子命令：`checks` / `create` / `merge` / `review` / `comment` / `edit` / `body_draft`。
    pub action: GhPrAction,
    /// 目标仓库（`owner/name`，走 `-R`）；省略时用当前工作区的仓库。
    pub repo: Option<String>,
    /// PR 编号（1～999999）；省略时取当前分支对应的 PR。
    pub number: Option<u32>,
    /// 仅 `checks`：附加 `--json` 并在末尾汇总失败/进行中检查项。
    pub structured: Option<bool>,
    /// `create` 必填、`edit` 用于改标题（`--title`）：**单行文本**，不得含换行（`\n` / `\r`）。
    pub title: Option<String>,
    /// 正文（Markdown）：`create` / `edit` 经 `--body-file` 传；`comment` / `review` 经 `--body` 直传。
    pub body: Option<String>,
    /// `create` 的目标分支 / `edit` 改目标分支（`--base`），如 `main`。
    pub base: Option<String>,
    /// 仅 `create`：源分支（`--head`）。
    pub head: Option<String>,
    /// `create` 建为草稿；`edit` 也可用（`--draft`）。
    pub draft: Option<bool>,
    /// 仅 `edit`：取消草稿（`--undraft`）。
    pub undraft: Option<bool>,
    /// 仅 `create`：用浏览器打开、不打印正文（`--web`）。
    pub web: Option<bool>,
    /// 仅 `create`：`body` 为空时从 PR 模板 + `git log` 生成正文。
    pub auto_body: Option<bool>,
    /// 仅 `merge`：合并方式（`--merge` / `--squash` / `--rebase`），默认 `rebase`。
    pub merge_method: Option<GhPrMergeMethod>,
    /// 仅 `merge`：`--auto`，等检查通过后自动合并。
    pub auto: Option<bool>,
    /// 仅 `merge`：`--delete-branch`，合并后删除源分支。
    pub delete_branch: Option<bool>,
    /// 仅 `merge`：`--admin`，以管理员权限合并（绕过分支保护，属仓库治理动作）。
    pub admin: Option<bool>,
    /// 仅 `review`：必填事件类型（`approve` / `request-changes` / `comment`）。
    pub event: Option<GhPrReviewEvent>,
    /// 仅 `edit`：要添加的标签（`--add-label`）；值不得含 `..` 或以 `/` 开头。
    pub add_label: Option<Vec<String>>,
    /// 仅 `edit`：要移除的标签（`--remove-label`）；值不得含 `..` 或以 `/` 开头。
    pub remove_label: Option<Vec<String>>,
    /// 仅 `edit`：要请求评审的用户（`--add-reviewer`）；值不得含 `..` 或以 `/` 开头。
    pub add_reviewer: Option<Vec<String>>,
    /// 仅 `edit`：要移除的评审人（`--remove-reviewer`）；值不得含 `..` 或以 `/` 开头。
    pub remove_reviewer: Option<Vec<String>>,
    /// 仅 `edit`：要指派的用户（`--add-assignee`）；值不得含 `..` 或以 `/` 开头。
    pub add_assignee: Option<Vec<String>>,
    /// 仅 `edit`：要取消指派的用户（`--remove-assignee`）；值不得含 `..` 或以 `/` 开头。
    pub remove_assignee: Option<Vec<String>>,
    /// 仅 `body_draft`：`git log` 摘要的最大 commit 数。
    #[schemars(range(min = 1, max = 200))]
    pub max_commits: Option<u32>,
    /// 仅 `body_draft`。
    pub include_template: Option<bool>,
    /// 仅 `body_draft`。
    pub include_commit_log: Option<bool>,
    /// 追加给 `gh pr <子命令>` 的原始参数（如 `["--fill"]`）。不得含 `..` 或以 `/` 开头，
    /// 也不得含已由对应动作字段实现的 flag（`-t`/`--title`、`-b`/`--body`、`-F`/`--body-file`、`-B`/`--base`、
    /// `-R`/`--repo`、`--approve`、`--merge`、`--add-label` 等）——会被当成覆盖已校验字段而拒。
    pub extra_args: Option<Vec<String>>,
}

/// `github_cli::gh_run` 的动作选择器。
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GhRunAction {
    Rerun,
    FailureSummary,
}

/// `github_cli::gh_run` 入参。
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GhRunArgs {
    /// 要执行的动作：`rerun`（重跑）/ `failure_summary`（摘要失败 job 的日志尾部）。
    pub action: GhRunAction,
    /// Workflow run 的数据库 id，**纯数字**（与 `gh run list --json databaseId` 一致），≤ 24 位。
    pub run_id: String,
    /// 目标仓库（`owner/name`，走 `-R`）；省略时用当前工作区的仓库。
    pub repo: Option<String>,
    /// 仅 `rerun`：只重跑失败的 job。
    pub failed: Option<bool>,
    /// 仅 `failure_summary`：日志尾部行数（默认 60）。
    #[schemars(range(min = 10, max = 500))]
    pub tail_lines: Option<u32>,
    /// 仅 `failure_summary`：最多摘要几个失败 job（默认 5）。
    #[schemars(range(min = 1, max = 20))]
    pub max_failed_jobs: Option<u32>,
    /// 追加给 `gh run <子命令>` 的原始参数（如 `["--debug"]`）。不得含 `..` 或以 `/` 开头，
    /// 也不得含已由本工具字段实现的 flag（`-R`/`--repo`、`--failed`）——会被当成覆盖已校验字段而拒。
    pub extra_args: Option<Vec<String>>,
}
