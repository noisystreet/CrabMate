//! 本机用户数据读写 API（供 HTTP handler 与 CLI 共用）。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use super::io::{ensure_tree, read_json_file, read_json_file_or_default, write_json_atomic};
use super::mcp_slug::assign_slugs_from_names;
use super::path::{
    global_sessions_path, normalize_workspace_partition_path, user_data_root,
    workspace_manifest_path, workspace_partition_hash, workspace_sessions_path,
};
use super::types::{
    LlmOverridesFile, McpServerEntry, McpServersFile, McpServersFilePublic,
    McpServersImportResponse, SCHEMA_VERSION, SecretSlotStatus, SecretsStatusResponse,
    ToolOverridesFile, UserDataMeta, UserPrefs, WebSessionsFile, WorkspaceListEntry,
    WorkspaceManifest,
};

fn root() -> PathBuf {
    user_data_root()
}

fn meta_path(root: &Path) -> PathBuf {
    root.join("meta.json")
}

fn prefs_path(root: &Path) -> PathBuf {
    root.join("prefs.json")
}

fn llm_path(root: &Path) -> PathBuf {
    root.join("llm_overrides.json")
}

fn mcp_servers_path(root: &Path) -> PathBuf {
    root.join("mcp_servers.json")
}

fn tool_overrides_path(root: &Path) -> PathBuf {
    root.join("tool_overrides.json")
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 新建 MCP 服务器条目的稳定 id（`mcp_<毫秒>`）。
pub fn new_mcp_server_id() -> String {
    format!("mcp_{}", now_ms())
}

fn sessions_path_for_workspace(root: &Path, effective_workspace: &str) -> PathBuf {
    match workspace_partition_hash(effective_workspace) {
        Some(h) => workspace_sessions_path(root, &h),
        None => global_sessions_path(root),
    }
}

/// 确保目录树存在（幂等）。
pub fn ensure_user_data_tree() -> Result<(), String> {
    ensure_tree(&root())
}

pub fn load_meta() -> UserDataMeta {
    let r = root();
    read_json_file_or_default(&meta_path(&r))
}

/// `prefs.json` 缓存槽的载荷：`(绝对路径, 值)`。
type PrefsCacheSlot = Option<(PathBuf, UserPrefs)>;

/// 进程内 `prefs.json` 缓存（**稳定快照**）：只按路径失效（`CM_CRABMATE_USER_DATA_DIR` 变更）。
///
/// 为什么要「稳定」：`system prompt` 的语言等按 [`load_prefs`] 取，若它随**别的进程**的写入
/// 中途改变，同一回合里串行/并行两次算出来的 token 基线会不一致（`#1621` 试过按文件指纹
/// 失效，实测把 `tiktoken_baseline` 的对照用例打成了偶发失败）。
///
/// 所以「跨进程写后要看到新值」的读法单独放在 [`load_prefs_fresh`]，**且它不写这把缓存** ——
/// 否则一次 `GET /user-data/prefs` 就会把快照悄悄换掉，等于白拆。
fn prefs_cache() -> &'static Mutex<PrefsCacheSlot> {
    static SLOT: OnceLock<Mutex<PrefsCacheSlot>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// 读取本机偏好（**进程内稳定快照**；只有路径变化才失效）。
///
/// 盘上改动须经本进程的 [`save_prefs_if_revision`] 才会反映；要「看到别的进程刚写的值」请用
/// [`load_prefs_fresh`]（HTTP `GET` 用那条）。
pub fn load_prefs() -> UserPrefs {
    let path = prefs_path(&root());
    let mut guard = prefs_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached_path, prefs)) = guard.as_ref()
        && cached_path == &path
    {
        return prefs.clone();
    }
    let prefs: UserPrefs = read_json_file_or_default(&path);
    *guard = Some((path, prefs.clone()));
    prefs
}

/// 读取本机偏好，**直接读盘（不走缓存）**（`#1621`）：另一个 serve / 桌面实例落盘后立刻可见。
///
/// `GET /user-data/prefs` 用这条 —— 否则 `If-Match` 冲突后的「重读 → 重试」会一直拿着旧
/// `revision` 打同一堵墙。**不写 [`prefs_cache`]**：见那里的注释。
pub fn load_prefs_fresh() -> UserPrefs {
    read_json_file_or_default(&prefs_path(&root()))
}

/// 用户数据文件**条件写**的失败原因（`#1621`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserDataWriteError {
    /// `expected_revision` 与盘上当前 `revision` 不符：**没写盘**，`actual` 是盘上值。
    Conflict { expected: u64, actual: u64 },
    /// IO / 序列化失败（沿用原 `String` 文案）。
    Other(String),
}

impl std::fmt::Display for UserDataWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict { expected, actual } => write!(
                f,
                "用户数据已被其他请求更新（期望 revision {expected}，当前 {actual}）"
            ),
            Self::Other(msg) => f.write_str(msg),
        }
    }
}

/// 写 `prefs.json` 的**条件写**（`#1621`）：`expected_revision` 给了就必须与盘上当前 `revision`
/// 相等，否则 [`UserDataWriteError::Conflict`] 且**不写盘**。成功返回写入后的新 `revision`。
///
/// 读-比较-写在**跨进程排他锁**（[`lock_user_data_file`]）里完成：否则两个并发写者会同时读到
/// 同一个旧 `revision`、双双写成功，CAS 形同虚设。
pub fn save_prefs_if_revision(
    prefs: &UserPrefs,
    expected_revision: Option<u64>,
) -> Result<u64, UserDataWriteError> {
    let r = root();
    ensure_tree(&r).map_err(UserDataWriteError::Other)?;
    let path = prefs_path(&r);
    let _lock = lock_user_data_file(&path).map_err(UserDataWriteError::Other)?;
    // 盘上真值：**不**走缓存（跨进程写之后本进程缓存可能是旧的）
    let actual = read_json_file_or_default::<UserPrefs>(&path).revision;
    if let Some(expected) = expected_revision
        && expected != actual
    {
        return Err(UserDataWriteError::Conflict { expected, actual });
    }
    let next = actual.saturating_add(1);
    let mut to_write = prefs.clone();
    to_write.revision = next;
    write_json_atomic(&path, &to_write).map_err(UserDataWriteError::Other)?;
    // 本进程写的 ⇒ 刷新「稳定快照」缓存（与 `load_prefs` 的失效条件对齐）
    *prefs_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((path, to_write));
    Ok(next)
}

/// 给用户数据文件加**跨进程排他锁**（`flock`；锁文件 `<path>.lock`），返回即持锁。
///
/// **阻塞式**（与 `serve` 实例锁的非阻塞闸门语义不同）：这里只是把 read-modify-write 串起来，
/// 等几十毫秒比直接写失败更可接受。`Flock` 在 `Drop` 时解锁（进程退出亦由内核释放）。
fn lock_user_data_file(path: &Path) -> Result<nix::fcntl::Flock<std::fs::File>, String> {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(".lock");
    let lock_path = PathBuf::from(raw);
    if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 {}: {e}", parent.display()))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("打开锁文件 {}: {e}", lock_path.display()))?;
    nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusive)
        .map_err(|(_f, err)| format!("对 {} 加锁失败: {err}", path.display()))
}

/// 读取 `llm_overrides.json`（非机密 LLM 覆盖；**没有**进程内缓存，每次读盘）。
///
/// 命中遗留的 `saved_models[*].api_key` 时会在**跨进程锁**里清洗并写回（内容变了就连
/// `revision` 一起 +1），返回的是那次锁内重读的**最新**内容 —— 调用方（尤其 `GET` 的 `ETag`）
/// 不能用最初读到的旧快照（`#1689`）。写回失败只记 warn，读本身不受影响。
pub fn load_llm_overrides() -> LlmOverridesFile {
    let path = llm_path(&root());
    let mut file: LlmOverridesFile = read_json_file_or_default(&path);
    let before = file.saved_models.clone();
    let _ = super::saved_model_secrets::prepare_saved_model_secrets(&mut file.saved_models);
    if before == file.saved_models {
        return file;
    }
    match scrub_saved_model_keys_on_disk(&path) {
        Ok(fresh) => fresh,
        Err(error) => {
            tracing::warn!(
                target: "crabmate",
                error = %error,
                "清理 llm_overrides 中的旧 API 密钥字段失败"
            );
            file
        }
    }
}

/// 锁里重读 `llm_overrides.json` 并剥离遗留 `saved_models[*].api_key`；**内容变了才** +1 `revision`
/// 写回。返回锁里那份（已清洗）—— 它的 `revision` 才是盘上真值。
///
/// 为什么要进锁且 `revision` 必须跟着走（`#1689`）：这是**读路径→写盘**，写的是「读到那一刻」的
/// 快照。不进锁 + 不抬 `revision`，它自己就是「持旧视图的写者」——会把别人刚写进去的字段抹掉、
/// 还把 `revision` 拽回去，`If-Match` 就白加了。
fn scrub_saved_model_keys_on_disk(path: &Path) -> Result<LlmOverridesFile, String> {
    let _lock = lock_user_data_file(path)?;
    let mut fresh: LlmOverridesFile = read_json_file_or_default(path);
    let before = fresh.saved_models.clone();
    super::saved_model_secrets::prepare_saved_model_secrets(&mut fresh.saved_models)?;
    if before != fresh.saved_models {
        fresh.revision = fresh.revision.saturating_add(1);
        write_json_atomic(path, &fresh)?;
    }
    Ok(fresh)
}

/// 写 `llm_overrides.json` 的**条件写**（`#1689`；语义与 [`save_prefs_if_revision`] 一致）。
///
/// `saved_models[*].api_key` 落盘前剥离（与读路径同一条清洗）。读-比较-写同样在
/// [`lock_user_data_file`] 的跨进程排他锁里完成。成功返回写入后的新 `revision`。
pub fn save_llm_overrides_if_revision(
    file: &LlmOverridesFile,
    expected_revision: Option<u64>,
) -> Result<u64, UserDataWriteError> {
    let r = root();
    ensure_tree(&r).map_err(UserDataWriteError::Other)?;
    let path = llm_path(&r);
    let _lock = lock_user_data_file(&path).map_err(UserDataWriteError::Other)?;
    // 盘上真值：这个文件没有进程内缓存，每次都读盘
    let actual = read_json_file_or_default::<LlmOverridesFile>(&path).revision;
    if let Some(expected) = expected_revision
        && expected != actual
    {
        return Err(UserDataWriteError::Conflict { expected, actual });
    }
    let next = actual.saturating_add(1);
    let mut to_write = file.clone();
    to_write.revision = next;
    super::saved_model_secrets::prepare_saved_model_secrets(&mut to_write.saved_models)
        .map_err(UserDataWriteError::Other)?;
    write_json_atomic(&path, &to_write).map_err(UserDataWriteError::Other)?;
    Ok(next)
}

pub fn load_mcp_servers() -> McpServersFile {
    read_json_file_or_default(&mcp_servers_path(&root()))
}

/// 读取进程级工具启停覆写（`tool_overrides.json`；缺失时返回默认空表）。
pub fn load_tool_overrides() -> ToolOverridesFile {
    read_json_file_or_default(&tool_overrides_path(&root()))
}

pub fn save_tool_overrides(file: &ToolOverridesFile) -> Result<(), String> {
    let r = root();
    ensure_tree(&r)?;
    write_json_atomic(&tool_overrides_path(&r), file)
}

pub fn save_mcp_servers(file: &McpServersFile) -> Result<(), String> {
    let r = root();
    ensure_tree(&r)?;
    let old_ids: std::collections::HashSet<String> = load_mcp_servers()
        .servers
        .into_iter()
        .map(|server| server.id)
        .collect();
    let ids: Vec<String> = file.servers.iter().map(|s| s.id.clone()).collect();
    write_json_atomic(&mcp_servers_path(&r), file)?;
    let keep: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    for removed_id in old_ids.iter().filter(|id| !keep.contains(id.as_str())) {
        write_secret_mcp_bearer(removed_id, "")?;
    }
    Ok(())
}

/// PUT 时保留磁盘上已有启动规格（Web 不往返 `command`/`args`/`env`/`cwd`/`url`/`headers`）。
pub fn merge_mcp_commands_from_stored(mut incoming: McpServersFile) -> McpServersFile {
    let existing = load_mcp_servers();
    let by_id: std::collections::HashMap<&str, &McpServerEntry> = existing
        .servers
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    for srv in &mut incoming.servers {
        let Some(old) = by_id.get(srv.id.as_str()) else {
            continue;
        };
        if srv.command.trim().is_empty() {
            srv.command = old.command.clone();
        }
        if srv.args.is_empty() {
            srv.args = old.args.clone();
        }
        if srv.env.is_empty() {
            srv.env = old.env.clone();
        }
        if srv
            .cwd
            .as_ref()
            .map(|c| c.trim().is_empty())
            .unwrap_or(true)
        {
            srv.cwd = old.cwd.clone();
        }
        if srv
            .url
            .as_ref()
            .map(|u| u.trim().is_empty())
            .unwrap_or(true)
        {
            srv.url = old.url.clone();
        }
        if srv.headers.is_empty() {
            srv.headers = old.headers.clone();
        }
    }
    incoming
}

/// 解析 MCP JSON 并追加到已存配置（含 `command`），落盘后返回完整文件。
pub fn append_mcp_json_import(value: &Value) -> Result<McpServersImportResponse, String> {
    let imported = super::mcp_json_import::import_mcp_json_value(value)?;
    let imported_count = imported.entries.len();
    let warnings = imported.warnings;
    let skipped_remote = imported.skipped_remote;
    let mut file = load_mcp_servers();
    file.servers.extend(imported.entries);
    let file = normalize_mcp_servers_file(file)?;
    save_mcp_servers(&file)?;
    Ok(McpServersImportResponse {
        file: mcp_servers_file_public(&file),
        imported_count,
        warnings,
        skipped_remote,
    })
}

/// 校验并规范化 PUT 体：补 id/时间戳、从 `name` 重算 `slug`。
pub fn normalize_mcp_servers_file(mut file: McpServersFile) -> Result<McpServersFile, String> {
    file.schema_version = SCHEMA_VERSION;
    if file.tool_timeout_secs == 0 {
        file.tool_timeout_secs = 60;
    }
    let now = now_ms();
    for srv in &mut file.servers {
        normalize_one_mcp_server(srv, now)?;
    }
    assign_slugs_from_names(&mut file.servers);
    Ok(file)
}

fn normalize_one_mcp_server(srv: &mut McpServerEntry, now: i64) -> Result<(), String> {
    if srv.id.trim().is_empty() {
        srv.id = new_mcp_server_id();
        srv.created_at_ms = now;
    }
    srv.id = srv.id.trim().to_string();
    srv.name = srv.name.trim().to_string();
    if srv.name.is_empty() {
        return Err("MCP 服务器 name 不能为空".to_string());
    }
    srv.command = srv.command.trim().to_string();
    srv.args = srv.args.iter().map(|a| a.trim().to_string()).collect();
    srv.env = srv
        .env
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .map(|(k, v)| (k.trim().to_string(), v.clone()))
        .collect();
    srv.cwd = srv
        .cwd
        .take()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    srv.url = srv
        .url
        .take()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    srv.headers = srv
        .headers
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .map(|(k, v)| (k.trim().to_string(), v.clone()))
        .collect();
    validate_mcp_server_endpoints(srv)?;
    if srv.created_at_ms == 0 {
        srv.created_at_ms = now;
    }
    srv.updated_at_ms = now;
    Ok(())
}

fn validate_mcp_server_endpoints(srv: &McpServerEntry) -> Result<(), String> {
    let has_cmd = srv.has_stdio();
    let has_url = srv.has_remote_url();
    if has_cmd && has_url {
        return Err(format!(
            "MCP 服务器「{}」不能同时填写 command 与 url",
            srv.name
        ));
    }
    if srv.enabled && !has_cmd && !has_url {
        return Err(format!(
            "已启用的 MCP 服务器「{}」须填写 command 或 url",
            srv.name
        ));
    }
    if has_url {
        crate::mcp::resolve::validate_mcp_remote_url(srv.url.as_deref().unwrap_or(""))?;
    }
    Ok(())
}

pub fn load_web_sessions(effective_workspace: &str) -> WebSessionsFile {
    read_json_file_or_default(&sessions_path_for_workspace(&root(), effective_workspace))
}

/// 写侧栏会话的**条件写**（`#1621`；语义与 [`save_prefs_if_revision`] 一致）。
///
/// `revision` 按**工作区桶**独立计数（每个 `web_sessions.json` 一份），读-比较-写同样在
/// [`lock_user_data_file`] 的跨进程排他锁里完成。
pub fn save_web_sessions_if_revision(
    effective_workspace: &str,
    file: &WebSessionsFile,
    expected_revision: Option<u64>,
) -> Result<u64, UserDataWriteError> {
    let r = root();
    ensure_tree(&r).map_err(UserDataWriteError::Other)?;
    let path = sessions_path_for_workspace(&r, effective_workspace);
    let _lock = lock_user_data_file(&path).map_err(UserDataWriteError::Other)?;
    // 盘上真值（不走任何缓存；会话列表本来就没有缓存）
    let actual = read_json_file_or_default::<WebSessionsFile>(&path).revision;
    if let Some(expected) = expected_revision
        && expected != actual
    {
        return Err(UserDataWriteError::Conflict { expected, actual });
    }
    if let Some(h) = workspace_partition_hash(effective_workspace) {
        let norm = normalize_workspace_partition_path(effective_workspace);
        if !norm.is_empty() {
            let manifest = WorkspaceManifest {
                workspace_root: effective_workspace.trim().to_string(),
                normalized: norm,
            };
            write_json_atomic(&workspace_manifest_path(&r, &h), &manifest)
                .map_err(UserDataWriteError::Other)?;
        }
    }
    let next = actual.saturating_add(1);
    let mut to_write = file.clone();
    to_write.revision = next;
    write_json_atomic(&path, &to_write).map_err(UserDataWriteError::Other)?;
    Ok(next)
}

pub fn list_workspaces() -> Result<Vec<WorkspaceListEntry>, String> {
    let r = root();
    let ws_root = r.join("workspaces");
    if !ws_root.is_dir() {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&ws_root).map_err(|e| format!("列举工作区桶: {e}"))? {
        let entry = entry.map_err(|e| format!("列举工作区桶: {e}"))?;
        let hash = entry.file_name().to_string_lossy().to_string();
        let manifest_path = workspace_manifest_path(&r, &hash);
        let root_display = if manifest_path.is_file() {
            read_json_file::<WorkspaceManifest>(&manifest_path)
                .map(|m| m.workspace_root)
                .unwrap_or_else(|_| format!("(hash {hash})"))
        } else {
            format!("(hash {hash})")
        };
        out.push(WorkspaceListEntry {
            hash,
            workspace_root: root_display,
        });
    }
    out.sort_by(|a, b| a.workspace_root.cmp(&b.workspace_root));
    Ok(out)
}

pub fn write_secret_web_api_bearer(token: &str) -> Result<(), String> {
    super::credential_store::write_secret("web_api_bearer", token)
}

pub fn read_secret_web_api_bearer() -> Option<String> {
    super::credential_store::read_secret("web_api_bearer")
}

/// 校验 MCP server id 是否可安全用作 secret 文件名片段。
pub fn validate_mcp_secret_server_id(server_id: &str) -> Result<&str, String> {
    let id = server_id.trim();
    if id.is_empty() || id.len() > 128 {
        return Err("MCP 服务器 id 无效".to_string());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("MCP 服务器 id 含非法字符，无法写入 Bearer secret".to_string());
    }
    Ok(id)
}

fn mcp_bearer_secret_name(server_id: &str) -> Result<String, String> {
    let id = validate_mcp_secret_server_id(server_id)?;
    Ok(format!("mcp_bearer_{id}"))
}

/// 远程 MCP Bearer：系统钥匙串账户 `mcp_bearer_{id}`。
pub fn write_secret_mcp_bearer(server_id: &str, token: &str) -> Result<(), String> {
    let name = mcp_bearer_secret_name(server_id)?;
    super::credential_store::write_secret(&name, token)
}

pub fn read_secret_mcp_bearer(server_id: &str) -> Option<String> {
    let name = mcp_bearer_secret_name(server_id).ok()?;
    super::credential_store::read_secret(&name)
}

/// 远程 MCP 条目是否已在系统钥匙串中保存 Bearer。
pub fn mcp_bearer_is_set(server_id: &str) -> bool {
    read_secret_mcp_bearer(server_id).is_some_and(|s| !s.trim().is_empty())
}

/// 公开 MCP 配置体（含各 server `has_bearer`）。
pub fn mcp_servers_file_public(file: &McpServersFile) -> McpServersFilePublic {
    McpServersFilePublic::from_file_with_bearer(file, mcp_bearer_is_set)
}

fn slot_status_from_secret(secret: Option<String>) -> SecretSlotStatus {
    match secret {
        Some(s) => {
            let suffix = if s.chars().count() >= 4 {
                let tail = s
                    .chars()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                Some(tail)
            } else {
                Some("****".to_string())
            };
            SecretSlotStatus { set: true, suffix }
        }
        None => SecretSlotStatus::default(),
    }
}

pub fn secrets_status() -> SecretsStatusResponse {
    SecretsStatusResponse {
        web_api_bearer: slot_status_from_secret(read_secret_web_api_bearer()),
    }
}

/// `web_sessions.json` 的 `sessions` 须为 JSON 数组。
pub fn validate_sessions_value(sessions: &Value) -> Result<(), String> {
    if sessions.is_array() {
        Ok(())
    } else {
        Err("sessions 须为 JSON 数组".to_string())
    }
}

/// 测试辅助（`store` 与 `web` 两侧共用）：共享临时 user-data 根 + `prefs.json` 串行锁。
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    /// 共享临时 user-data 根（经 `CM_CRABMATE_USER_DATA_DIR`）。
    pub(crate) fn user_data_root() -> PathBuf {
        super::super::path::ensure_test_user_data_root()
    }

    /// `prefs.json` 读写串行锁；跨模块测试必须用同一把，否则会互相踩写。
    pub(crate) fn lock_prefs() -> MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
