//! `/workspace*` JSON 契约（请求体 + 响应体）。
//!
//! 自 `cm_web_host/http_types/workspace.rs` 整体迁入（issue #939 B.1，protocol 面
//! 公开）；原路径保留 `pub use` 转发，`cm_web_host` / `web` 引用处零改动。
//! 全部类型 `Serialize` + `Deserialize` 双向（Client 构造请求体、解析响应体共用）；
//! 各请求体使用 `deny_unknown_fields` 拒绝拼写错误的额外键。

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

/// `required` 的 `Option<String>`：`schemars` 会丢掉可空性，故显式声明 `string | null`。
fn schema_nullable_string(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": ["string", "null"] })
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspacePickResponse {
    pub path: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceEntry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceQuery {
    pub path: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceResponse {
    pub path: String,
    pub entries: Vec<WorkspaceEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSetBody {
    pub path: Option<String>,
    /// 项目池模式：按项目名切换（与 `path` 二选一，优先 `project`）。
    pub project: Option<String>,
}

/// `POST /workspace` 响应：成功时 `ok=true` 且带规范化 `path`（显式复位为空串）；
/// 失败时 `ok=false` 且带 `code` / `error`。
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceSetResponse {
    pub ok: bool,
    /// 成功时为规范化的绝对路径；显式复位为空串。失败时省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 失败时的机器可读错误码（如 `WORKSPACE_ALREADY_SET`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// 失败时的用户可读错误信息。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceProjectsListResponse {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceProjectPostBody {
    pub name: String,
    /// 为 true 且目录不存在时创建；默认 false（仅切换到已存在项目）。
    #[serde(default)]
    pub create: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceProjectPostResponse {
    pub ok: bool,
    pub name: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `POST /workspace/clone/stream` 请求体。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceCloneStreamBody {
    pub url: String,
    pub name: String,
    /// 可选浅克隆深度（`>=1` 时传 `git clone --depth`）。
    #[serde(default)]
    pub depth: Option<u32>,
    /// 可选分支（非空时 `--branch` + `--single-branch`）。
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSearchBody {
    pub pattern: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub max_results: Option<usize>,
    #[serde(default)]
    pub case_insensitive: Option<bool>,
    #[serde(default)]
    pub ignore_hidden: Option<bool>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceSearchResponse {
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `GET /workspace/profile`：只读生成的项目画像 Markdown（供 Web 侧栏按需拉取；不进首轮注入）。
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceProfileResponse {
    pub markdown: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `POST /workspace/file/move`：工作区内移动/重命名**文件**（非目录）。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileMoveBody {
    pub from: String,
    pub to: String,
    /// 目标已存在为文件时须为 true 才覆盖（默认 false）。
    #[serde(default)]
    pub overwrite: bool,
    /// 可选；与 `GET /workspace/changelog` 相同作用域，供写入会话变更集。
    #[serde(default)]
    pub conversation_id: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileQuery {
    /// 目标相对路径（读/下载/单路径删除用；批量删除时可省略）。
    #[serde(default)]
    pub path: String,
    /// 批量删除：逗号分隔的相对路径列表（与 `path` 二选一，优先）；任一非法则整批拒绝、不产生部分删除。含逗号的文件名请用单路径 `path` 删除。
    #[serde(default)]
    pub paths: String,
    /// 可选：`utf-8`（默认）、`utf-8-sig`、`gb18030`、`gbk`、`big5`、`utf-16le`、`utf-16be`、`auto`（与 `read_file` 一致）。
    #[serde(default)]
    pub encoding: Option<String>,
}

/// `PUT /workspace/file/raw` 查询参数（正文为原始字节，非 JSON）。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileRawPutQuery {
    pub path: String,
    /// 仅创建：若文件已存在则 **409** `WORKSPACE_FILE_EXISTS`
    #[serde(default)]
    pub create_only: bool,
    /// 仅修改：若文件不存在则 **404** `WORKSPACE_FILE_MISSING`
    #[serde(default)]
    pub update_only: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileWriteBody {
    pub path: String,
    pub content: String,
    /// 仅创建：若文件已存在则报错
    #[serde(default)]
    pub create_only: bool,
    /// 仅修改：若文件不存在则报错
    #[serde(default)]
    pub update_only: bool,
    /// 为 true 时在 `path` 创建目录（忽略 `content`；与 `POST /workspace/dir` 等价）。
    #[serde(default)]
    pub create_directory: bool,
    /// `create_directory` 为 true 时：为 true 则递归创建父目录（`mkdir -p`）。
    #[serde(default)]
    pub parents: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceFileWriteResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Default, JsonSchema)]
pub struct WorkspaceFileDeleteResponse {
    /// 单路径删除或整批校验失败时的错误信息；批量部分失败时为空（看 `failed`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 批量删除：成功删除的相对路径（单路径删除时为空数组）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<String>,
    /// 批量删除：失败项（相对路径 + 原因）；非空时 `error` 为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<WorkspaceFileDeleteFailure>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceFileDeleteFailure {
    pub path: String,
    pub error: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceDirCreateBody {
    pub path: String,
    /// 为 true 时等价 `create_dir_all`（中间缺失的父目录一并创建）。
    #[serde(default)]
    pub parents: bool,
    /// 为 true 时删除目录（须 `confirm=true`；非空目录须 `recursive=true`；与 `DELETE /workspace/dir` 等价）。
    #[serde(default)]
    pub delete: bool,
    /// 删除时须为 true（与 `DELETE` 查询参数一致）。
    #[serde(default)]
    pub confirm: bool,
    /// 删除非空目录时须为 true。
    #[serde(default)]
    pub recursive: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceDirCreateResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `GET /workspace/dir/archive`：打包目录为 zip。空/`None` 表示工作区根。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceDirArchiveQuery {
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceDirDeleteQuery {
    pub path: String,
    /// 必须为 true 才会执行删除（与工具 `delete_dir` 一致）。
    #[serde(default)]
    pub confirm: bool,
    /// 为 true 时递归删除非空目录。
    #[serde(default)]
    pub recursive: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceDirDeleteResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceFileReadResponse {
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `GET /workspace/changelog`：本会话工作区变更集 Markdown（与 **`session_workspace_changelist`** 注入正文同源）。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceChangelogQuery {
    #[serde(default)]
    pub conversation_id: Option<String>,
}

/// `GET /workspace/changelog` 的 `files` 条数上限（**不是** markdown 的字符预算）。
///
/// 与 `git_projection::MAX_LISTED_FILES` **同值但各自命名**：两者口径不同（那边是 porcelain
/// 记录的未提交改动、这边是会话变更集），共用一个常量会让「改一个顺手改了另一个」。
pub const CHANGELOG_FILES_LIMIT: u32 = 500;

/// `GET /workspace/changelog` 响应。
///
/// `files` 与 `markdown` **同源、同一次加锁读取**（同一份「会话内首次触碰基线」的变更集），
/// 但**各自被不同的预算裁剪**：`markdown` 受 `session_workspace_changelist_max_chars`（字符数），
/// `files` 受 `files_limit`（**条数**）。两者互不影响——`markdown` 被裁到几乎为空时 `files`
/// 仍是完整的，反之 `files` 被截断时 `markdown` 照旧。
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceChangelogResponse {
    pub revision: u64,
    pub markdown: String,
    /// **结构化**投影：逐路径 + 状态，顺序 = 首次触碰顺序（与 `markdown` 同源、同一次读取）。
    ///
    /// 这是让 Client 不再解析 Markdown 的那一套；单文件 `diff` 走 `GET /workspace/changelog/diff`。
    #[serde(default)]
    pub files: Vec<WorkspaceChangelistFile>,
    /// **全量**条数（`files` 只是它的前 `files_limit` 条）。
    ///
    /// 截断判据是 `files_truncated`；`files_total` 只用来写「N / 总数」，**不**承诺「哪 N 条」
    /// 跨次稳定（变更集本身会前进）。
    #[serde(default)]
    pub files_total: u32,
    /// 本次生效的条数上限（回显给 UI 写「仅显示前 N 条」，不必写死数字）。
    #[serde(default)]
    pub files_limit: u32,
    /// `files` 是否被 `files_limit` 截断（= `files.len() < files_total`）。
    #[serde(default)]
    pub files_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `GET /workspace/changelog/diff` 查询参数：`conversation_id`（可选）+ `path`（必填）。
///
/// `path` 就是 `GET /workspace/changelog` 的 `files[].path` 那个字符串：**不做 trim / 规范化**
/// （变更集的 key 是写工具给的路径，`" a.txt"` 与 `"a.txt"` 是两个文件），查不到即 404。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceChangelogDiffQuery {
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// 变更集里的路径。
    ///
    /// `#[serde(default)]` 与 `/workspace/file/raw` 同一写法：**缺省**这个参数时不落进 axum 的
    /// 纯文本 400，而是让 handler 回自己的 `WORKSPACE_PATH_EMPTY`（`ApiError` 形状，Client 能解析）。
    #[serde(default)]
    pub path: String,
}

/// `GET /workspace/changelog/diff` 响应（**200**）：单路径 unified diff。
///
/// `diff` 与 `markdown` 里的那块**同源同一个生成器**（`unified_diff_for`：`context_radius(3)` +
/// `a/<path>` / `b/<path>` 头），所以 `@@` 段数与 `hunk_count` 在**未截断时严格相等**。
/// 长度上限 6000 **字符**：超了截断并置 `diff_truncated`（给的是前缀，不是空串——**不**用文案
/// 暗示截断）。**截断时 `@@` 段数可能少于 `hunk_count`**（后者按**全文**算）：别拿截断后的
/// 段数去对齐 `hunks` 还原的下标。`revision` 与 `GET /workspace/changelog` 同一口径。
/// `unchanged`（净差异为零）的路径没有 hunk：`diff` 只剩头、`@@` 段数 0。
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceChangelogDiffResponse {
    pub revision: u64,
    pub path: String,
    /// 与列表里那条 `status` 同值（`deleted` 的路径磁盘上已不存在）。
    pub status: WorkspaceChangelistFileStatus,
    /// 与列表里那条 `hunk_count` 同值（`@@` 段数，按**全文**算，不因 `diff` 截断而变）。
    pub hunk_count: u32,
    pub diff: String,
    /// `diff` 是否被单文件上限（`UNIFIED_DIFF_MAX_CHARS` = 6000 字符）截断。
    pub diff_truncated: bool,
}

/// 变更集里的一个路径（`GET /workspace/changelog` 的 `files` 每项）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct WorkspaceChangelistFile {
    /// 工作区相对路径（与写工具参数同一个字符串）。
    pub path: String,
    pub status: WorkspaceChangelistFileStatus,
    /// 当前 diff 的 **hunk 块数**（`@@` 段数）：`0..hunk_count` 就是 `hunks` 还原可用的下标。
    ///
    /// 与 `markdown` 里每个路径的 diff 块**同分组**（context 3）——Client 数 `@@` 段拿到的编号
    /// 与这里一致。非 `modified` 恒为 `0`（hunk 级还原只支持会话改过的文件）。
    #[serde(default)]
    pub hunk_count: u32,
}

/// 相对「会话内首次触碰」基线的状态。`unchanged` = 净差异为零（含已还原回基线）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceChangelistFileStatus {
    /// 会话内新建（基线不存在）。
    Added,
    /// 相对基线有改动。
    Modified,
    /// 会话内删除（当前不存在）。
    Deleted,
    /// 与基线相同。
    Unchanged,
}

/// `POST /workspace/changelog/restore` 请求体。
///
/// 语义是**把 `baseline` 写回磁盘**（不碰 git）：`baseline` 不存在的路径 → 删除该文件。
///
/// 两种还原粒度**二选一**（同时给 → **400** `INVALID_RESTORE_PATHS`）：
/// - `paths`：整文件还原（缺省 = 变更集里全部路径）；
/// - `hunks`：只还原选中的 hunk（下标取自 `files[i].hunk_count`，只支持 `modified` 的文件）。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceChangelogRestoreBody {
    /// 会话语义与 `GET /workspace/changelog` 相同；缺省 = 默认作用域。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    /// 防过期：`GET /workspace/changelog` 回的那份 `revision`。对不上 → 409。
    pub expected_revision: u64,
    /// 只还原这些路径（工作区相对）；缺省 = 变更集里的全部路径。与 `hunks` 二选一。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// 只还原这些 **hunk**（与 `paths` 二选一）。下标 = `files[i].hunk_count` 里的 `0..hunk_count`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunks: Option<Vec<WorkspaceChangelogRestoreHunk>>,
}

/// `hunks` 还原的一组：某路径 + 要打回的 hunk 下标。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceChangelogRestoreHunk {
    /// 工作区相对路径（必须在变更集里，且 `status == modified`）。
    pub path: String,
    /// 要还原的 hunk 下标（0-based，升序不要求；重复忽略）。越界 → 400。
    pub indices: Vec<u32>,
}

/// `POST /workspace/changelog/restore` 响应（**200**）。
///
/// 三个列表互斥且覆盖本次选中的路径：`restored`（写回基线）/ `deleted`（基线不存在，删掉）/
/// `skipped`（已经就是基线，幂等）。`hunks_restored` 列的是**按 hunk 还原**的（不进上面三个列表）。
/// **冲突时整个请求 409、一个文件都不写**（`RESTORE_CONFLICT` / `CHANGELIST_REVISION_MISMATCH`）。
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceChangelogRestoreResponse {
    /// 还原后的变更集 `revision`（有实际改动时 +1；什么都没做则原样）。
    pub revision: u64,
    #[serde(default)]
    pub restored: Vec<String>,
    #[serde(default)]
    pub deleted: Vec<String>,
    #[serde(default)]
    pub skipped: Vec<String>,
    /// 按 hunk 还原的路径与已应用的下标（`paths` 模式的响应里恒为空）。
    #[serde(default)]
    pub hunks_restored: Vec<WorkspaceChangelogRestoreHunk>,
    /// 还原后工作区里仍 dirty、且**不在**变更集里的路径（best-effort：非 git 工作区省略）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual: Option<Vec<String>>,
}

/// `GET /workspace/git` 查询参数：`refresh=true` 只跳过缓存读（仍回写缓存）。
///
/// `files=true` 才返回文件清单：侧栏高频轮询用不到列表，默认不在响应体里搬它。
/// 两条参数互不影响（`refresh` 管时效，`files` 管体积）。
#[derive(Serialize, Deserialize, Default, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceGitQuery {
    #[serde(default)]
    pub refresh: Option<bool>,
    #[serde(default)]
    pub files: Option<bool>,
}

/// `GET /workspace/git` 的可用性状态。
///
/// 四值互不相同 —— 非 git 工作区 / git 不可用 / 读取失败必须能被 UI 分别展示，
/// 不能退化成同一个「空值 + error」形态（否则客户端分不清该写哪句文案）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceGitState {
    /// 探测成功：`head` / `counts` 有效。
    Ok,
    /// 工作区根不是 git 工作树。
    NotARepo,
    /// 找不到 / 起不来 `git`（未安装或不在 `PATH`）。
    GitUnavailable,
    /// 其余失败，具体看 `reason_code`。
    Failed,
}

/// `head` 的判别标签。
///
/// detached 时**没有** `name` 字段：用「字段缺失」而不是空串来区分，避免客户端把
/// 空分支名当成合法值渲染。`oid` 两种情形都存在（首提交仓库为 `null`），
/// 让客户端只需处理「有值 / null」，不必再区分「字段缺失」。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceGitHead {
    Branch {
        name: String,
        #[schemars(required, schema_with = "schema_nullable_string")]
        oid: Option<String>,
    },
    Detached {
        #[schemars(required, schema_with = "schema_nullable_string")]
        oid: Option<String>,
    },
}

/// 脏摘要：**分类计数**而非文件数去重（同一文件可同时 staged 与 unstaged）。
///
/// 口径：只统计工作区根子树内的记录（仓库根可能在工作区根之上，见 `git_projection` 的裁剪规则）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, JsonSchema)]
pub struct WorkspaceGitCounts {
    pub staged: u32,
    pub unstaged: u32,
    pub untracked: u32,
    pub conflicted: u32,
    /// 计入的记录行总数（rename 的 `2` 行只算一行）。
    pub total: u32,
}

/// 清单条目的节点类型。
///
/// git 会把整个未跟踪目录折叠成**一条**带尾斜杠的记录（`? newdir/`、`? ./`），
/// 与普通文件记录混在一张列表里；不给类型判别，客户端只能靠尾斜杠猜，
/// 而 `path` 已按契约去掉尾斜杠（见 [`WorkspaceGitFileEntry::path`]）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceGitFileKind {
    File,
    /// git 折叠的未跟踪目录（**不是**目录下每个文件各一条）。
    Dir,
}

/// 未跟踪口径（本条投影的取数模式）。
///
/// 当前服务端恒为 [`WorkspaceGitUntrackedMode::Folded`]（= `--untracked-files=normal`，
/// 与 `counts.untracked` 同口径）。回显它是为了让客户端明确「这轮数字是按哪种口径数的」，
/// 将来若新增 `all`（目录展开成文件，`counts` 语义会变）也不会被误当成同一种。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceGitUntrackedMode {
    /// 未跟踪目录折叠成一条 `kind=dir` 记录。
    #[default]
    Folded,
}

/// 单条未提交改动 = **一条** `--porcelain=v2` 记录。
///
/// 四个布尔与 [`WorkspaceGitCounts`] 的四个桶**一一对应**：同一文件可同时
/// staged 与 unstaged（`XY = MM`），此时两条布尔同时为 `true` 而仍只占一条记录。
/// 未截断时「各桶求和 == `items.len()` == `counts.total`」是一条被单测锁住的不变式。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct WorkspaceGitFileEntry {
    /// 工作区根**相对**路径，**从不**带引号 / 转义（服务端取数时已钉死 `core.quotePath=false` + `-z`）。
    ///
    /// 归一规则（进契约，勿随意改）：`newdir/` → `newdir`（`kind=dir`）、`./` → `.`（`kind=dir`）。
    pub path: String,
    pub kind: WorkspaceGitFileKind,
    /// index（暂存区）相对 HEAD 有改动：`XY` 的 `X != '.'`。
    pub staged: bool,
    /// 工作树相对 index 有改动：`Y != '.'`。
    pub unstaged: bool,
    /// `?` 记录。
    pub untracked: bool,
    /// `u` 记录（未解决的合并冲突）。
    pub conflicted: bool,
}

/// `GET /workspace/git?files=true` 的文件清单。
///
/// **`truncated` 必须与 `limit` 一起读**：为真时 `items` 只是前 `limit` 条，
/// `counts.total` 才是全量；此时不承诺「哪 N 条」跨次稳定。未截断时 `items` 按
/// `path` 字节序升序，完全确定。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct WorkspaceGitFileList {
    pub items: Vec<WorkspaceGitFileEntry>,
    /// 是否因 `limit` 截断（`counts.total > items.len()`）。
    pub truncated: bool,
    /// 本次生效的条数上限，回显给客户端写「仅显示前 N 条」，不必写死数字。
    pub limit: u32,
}

/// 响应值的来源，替代 `cached` + `stale` 两个布尔（后者存在 `stale=true` 而 `cached=false` 的非法组合）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceGitSource {
    /// 本次真探。
    Probe,
    /// TTL 内复用缓存。
    Cache,
    /// 重探失败，沿用旧值兜底。
    StaleCache,
}

/// `GET /workspace/git`：当前工作区的只读 git 状态投影。
///
/// 一律 HTTP 200，用 [`WorkspaceGitState`] 表达可用性；`reason_code` 用
/// `cm_api_contract::error_codes` 的 SCREAMING_SNAKE 常量。
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct WorkspaceGitStatusResponse {
    pub state: WorkspaceGitState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<WorkspaceGitHead>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
    /// 「当前工作区根下」是否有未提交改动；**不**代表整个仓库干净（见裁剪规则）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dirty: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<WorkspaceGitCounts>,
    /// 未提交改动的文件清单；**仅** `?files=true` 且 `state=ok` 时出现。
    ///
    /// 字段缺失即「本次没要列表 / 没有列表可给」（不可用态），客户端不要据此推断工作区干净。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<WorkspaceGitFileList>,
    /// 本轮取数用的未跟踪口径（当前恒为 `folded`）。与 `state` 无关，恒存在。
    pub untracked_mode: WorkspaceGitUntrackedMode,
    /// 上次**真实探测**完成的服务端 unix 秒；命中缓存时不推进。
    pub computed_at_unix: u64,
    pub source: WorkspaceGitSource,
}

/// `ApiError.details[].code`：git / 钩子输出的**截断片段**放在这条 detail 的 `message` 里
/// （`ApiError.message` 保持面向用户的笼统文案，不塞 argv 与 stderr 原文）。
///
/// **客户端按这个字符串识别**「这里有一段可以展示的 git 输出」——改它等于改契约。
/// 用到它的路由：`POST /workspace/git/stage` 与 `POST /workspace/git/commit`。
pub const GIT_OUTPUT_DETAIL_CODE: &str = "GIT_OUTPUT";

/// `POST /workspace/git/stage` 请求体：**显式二选一** —— 逐路径 `paths`，或 `all: true`（工作区根下全部）。
///
/// 两个都给 / 都不给都是 **400** `GIT_STAGE_REQUEST_INVALID`：服务端**不**猜「没说就是全部」，
/// 那等于替调用方决定提交范围（issue #1658 的硬要求）。`paths` 里的字符串与
/// `GET /workspace/git?files=true` 的 `files[].path` **同一口径**（工作区根相对、不带引号或转义）；
/// 含 U+FFFD 的一律 **400** `GIT_PATH_UNSUPPORTED`（非 UTF-8 文件名只做过 lossy 解码，回写会落错路径）。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceGitStageBody {
    /// 要暂存的路径（工作区根相对）。与 `all` 二选一。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// `true` = 暂存当前**工作区根子树**内的全部改动（`git add -A -- .`，cwd = 工作区根）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<bool>,
}

/// `POST /workspace/git/stage` 响应（**200**）。
///
/// `staged` 是本次真正送进 `git add` 的 pathspec（`all` 模式恒为 `["."]`）——回显是为了让
/// 「我点的是哪一个」能在响应里被核对；`status` 是**暂存后**重新探测的投影，与
/// `GET /workspace/git` 完全同形状（**恒带** `files`），客户端直接复用同一套渲染。
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceGitStageResponse {
    pub staged: Vec<String>,
    pub status: WorkspaceGitStatusResponse,
}

/// `POST /workspace/git/commit` 请求体。
///
/// `message` **必填**（缺字段由 axum 的 Json 提取器拒），空白 / 纯空白 → **400**
/// `GIT_COMMIT_MESSAGE_EMPTY`（不做空提交），超 10000 字符 → **400** `GIT_COMMIT_MESSAGE_TOO_LONG`。
/// **没有** `all` / `add` 之类的字段：要提交什么由「已经暂存了什么」决定，服务端不替调用方 `add -A`。
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceGitCommitBody {
    /// commit message（服务端只 trim 首尾空白，其余原样写入）。
    pub message: String,
}

/// `POST /workspace/git/commit` 响应（**200**）。
///
/// `oid` / `short_oid` 是本次新提交（`rev-parse HEAD` / `--short`）——客户端拿它做
/// 「刚提交的是哪一条」的核对；`status` 是**提交后**重新探测的投影，与 `GET /workspace/git`
/// 完全同形状且**恒带** `files`（工作区通常因此变干净）。
///
/// 失败四种**互不相同**（issue #1658 验收）：`GIT_COMMIT_MESSAGE_EMPTY`（400）/
/// `GIT_COMMIT_NOTHING_STAGED`（409）/ `GIT_IDENTITY_UNCONFIGURED`（409）/ `GIT_HEAD_DETACHED`（409）；
/// 另有 `GIT_INDEX_CONFLICTED` / `GIT_OPERATION_IN_PROGRESS` / `GIT_COMMIT_FAILED`（钩子失败等，
/// 确定没提交）/ `GIT_COMMIT_UNKNOWN` / `GIT_COMMIT_TIMEOUT`（**结果未知**，重读 `GET /workspace/git`）。
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceGitCommitResponse {
    pub oid: String,
    pub short_oid: String,
    pub status: WorkspaceGitStatusResponse,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// issue #939 B.1 验收：protocol 面可解析 set/dir/projects 响应样例、
    /// 构造请求体（出站 Serialize），入站请求体保持 `deny_unknown_fields` 严检。
    #[test]
    fn workspace_roundtrips_set_dir_projects_samples() {
        // set 请求体：`path` / `project` 二选一；Client 可出站序列化。
        let set: WorkspaceSetBody =
            serde_json::from_value(serde_json::json!({ "project": "crabmate" }))
                .expect("set body parses");
        assert_eq!(set.project.as_deref(), Some("crabmate"));
        assert!(set.path.is_none());
        let set_out = serde_json::to_value(&set).expect("set body serializes");
        assert_eq!(
            set_out,
            serde_json::json!({ "path": null, "project": "crabmate" })
        );
        // deny_unknown_fields：拼写错误的额外键拒绝。
        assert!(
            serde_json::from_value::<WorkspaceSetBody>(serde_json::json!({
                "path": "/tmp", "proj": "x"
            }))
            .is_err(),
            "unknown key must be rejected"
        );

        // dir 列表响应样例。
        let dir: WorkspaceResponse = serde_json::from_value(serde_json::json!({
            "path": "/tmp/ws",
            "entries": [{ "name": "src", "is_dir": true }],
        }))
        .expect("dir response parses");
        assert_eq!(dir.path, "/tmp/ws");
        assert_eq!(dir.entries.len(), 1);
        assert!(dir.error.is_none());

        // projects 列表响应样例（`projects` / `pool_path` 缺省为空）。
        let projects: WorkspaceProjectsListResponse =
            serde_json::from_value(serde_json::json!({ "enabled": true }))
                .expect("projects response parses");
        assert!(projects.enabled);
        assert!(projects.pool_path.is_none());
        assert!(projects.projects.is_empty());

        // 批量删除响应：`deleted` / `failed` 缺省为空（serde(default)）。
        let deleted: WorkspaceFileDeleteResponse =
            serde_json::from_value(serde_json::json!({})).expect("delete response parses");
        assert!(deleted.deleted.is_empty() && deleted.failed.is_empty());
    }
}
