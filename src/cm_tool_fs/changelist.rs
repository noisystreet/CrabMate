//! 按会话作用域（`long_term_memory_scope_id` / Web `conversation_id`）累积**工作区内工具写入**的相对路径与 unified diff 摘要，
//! 在每次调用模型前注入一条 `user` 消息（见 [`crate::cm_types::CRABMATE_WORKSPACE_CHANGELIST_NAME`]），减少大仓库下路径猜测。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use similar::TextDiff;

use crate::cm_types::CRABMATE_WORKSPACE_CHANGELIST_NAME;
use crate::conversation_store::{
    ChangelistPersistence, PersistedChangelist, PersistedChangelistEntry,
};

/// `scope_id` → 本会话变更集；由 Web/CLI 入口显式持有 [`Arc<WorkspaceChangelistRegistry>`]，**不**使用进程级 `static`。
#[derive(Default)]
pub struct WorkspaceChangelistRegistry {
    scopes: Mutex<HashMap<String, Arc<WorkspaceChangelist>>>,
    /// 落盘端口（`None` = 纯内存，例如没配会话 SQLite）。`serve` 按会话库后端装上；
    /// `POST /config/session/conversation-store` 换后端时跟着换。
    persistence: Mutex<Option<Arc<dyn ChangelistPersistence>>>,
}

/// 作用域归一：空 / 纯空白 → `__default__`（与 `GET /workspace/changelog` 的 scope 同一口径）。
fn normalize_scope(scope_id: &str) -> String {
    let key = scope_id.trim();
    if key.is_empty() {
        "__default__".to_string()
    } else {
        key.to_string()
    }
}

/// 一个变更集的落盘目标：**只记「问谁要端口」**（`Weak` 回 registry）+ 自己的作用域。
///
/// 为什么不是直接把 `Arc<dyn ChangelistPersistence>` 存在变更集里：那样 `set_persistence`
/// （启动时装、`POST /config/session/conversation-store` 换后端时换）对**已经在内存里**的
/// scopes 不生效——它们会一直往旧端口写。改成每次写穿现查，换后端对全体立刻生效。
struct PersistTarget {
    registry: Weak<WorkspaceChangelistRegistry>,
    scope: String,
}

impl WorkspaceChangelistRegistry {
    /// 装 / 卸落盘端口（`None` = 卸掉，退回纯内存）。
    ///
    /// 立刻对**所有**作用域生效（包括已经在内存里的那些）：写穿时现查端口，所以装之前就加载过的
    /// scopes 从这里开始落盘、卸掉之后立刻停止（内存里那份仍可读 / 还原）。
    pub fn set_persistence(&self, p: Option<Arc<dyn ChangelistPersistence>>) {
        *self.persistence.lock().unwrap_or_else(|e| e.into_inner()) = p;
    }

    /// 当前端口（没装 → `None`）。
    fn current_persistence(&self) -> Option<Arc<dyn ChangelistPersistence>> {
        self.persistence
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 返回给定作用域的变更集句柄（内存里没有 → 先从落盘端口懒加载，再插表）。
    pub fn changelist_for_scope(self: &Arc<Self>, scope_id: &str) -> Arc<WorkspaceChangelist> {
        let key_owned = normalize_scope(scope_id);
        let mut guard = self.scopes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&key_owned) {
            return Arc::clone(existing);
        }
        let loaded = self.current_persistence().and_then(|s| s.load(&key_owned));
        // 即使现在没端口也带上落盘目标：之后 `set_persistence` 装上去，这个 scope 也会开始落盘。
        let cl = Arc::new(WorkspaceChangelist::from_persisted(
            loaded,
            Some(PersistTarget {
                registry: Arc::downgrade(self),
                scope: key_owned.clone(),
            }),
        ));
        guard.insert(key_owned, Arc::clone(&cl));
        cl
    }
}

#[derive(Debug, Clone)]
struct TrackedFile {
    /// 本会话内**首次**记录该路径时的内容；`None` 表示当时文件不存在。
    baseline: Option<String>,
    /// 最近一次成功写操作后的磁盘内容；删除后为 `None`。
    current: Option<String>,
}

/// 单作用域变更集（`Arc` 共享，内层 `Mutex` 保护）。
#[derive(Default)]
pub struct WorkspaceChangelist {
    inner: Mutex<ChangelistInner>,
    /// 落盘目标（`None` = 纯内存：没配会话 SQLite，或还没装端口）。
    persist: Option<PersistTarget>,
}

#[derive(Default)]
struct ChangelistInner {
    /// 插入顺序（首次触碰）
    order: Vec<String>,
    files: HashMap<String, TrackedFile>,
    /// 每次成功记录后递增；用于跳过重复的注入内容。
    pub(super) revision: u64,
}

impl WorkspaceChangelist {
    /// 用落盘读到的快照建一个（`None` = 磁盘上也没有 → 空表）。
    fn from_persisted(p: Option<PersistedChangelist>, persist: Option<PersistTarget>) -> Self {
        let inner = match p {
            Some(p) => {
                let mut order = Vec::with_capacity(p.entries.len());
                let mut files = HashMap::with_capacity(p.entries.len());
                for e in p.entries {
                    order.push(e.path.clone());
                    files.insert(
                        e.path,
                        TrackedFile {
                            baseline: e.baseline,
                            current: e.current,
                        },
                    );
                }
                ChangelistInner {
                    order,
                    files,
                    revision: p.revision,
                }
            }
            None => ChangelistInner::default(),
        };
        Self {
            inner: Mutex::new(inner),
            persist,
        }
    }

    /// 调用方**已持锁**：把当前快照整段写盘（现查端口：没装 / 已卸 / registry 已 drop → 空操作）。
    fn persist_locked(&self, g: &ChangelistInner) {
        let Some(t) = &self.persist else { return };
        let Some(store) = t.registry.upgrade().and_then(|r| r.current_persistence()) else {
            return;
        };
        store.save(
            &t.scope,
            &PersistedChangelist {
                revision: g.revision,
                entries: g
                    .order
                    .iter()
                    .filter_map(|p| {
                        let f = g.files.get(p)?;
                        Some(PersistedChangelistEntry {
                            path: p.clone(),
                            baseline: f.baseline.clone(),
                            current: f.current.clone(),
                        })
                    })
                    .collect(),
            },
        );
    }

    /// 工具成功改写工作区文件后调用：`rel_path` 为相对工作区路径（与工具参数一致），`before` 为写前全文（`None` = 不存在）。
    pub fn record_mutation(&self, rel_path: &str, before: Option<String>, after: Option<String>) {
        let rel = rel_path.trim();
        if rel.is_empty() {
            return;
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.revision = g.revision.saturating_add(1);
        if let Some(t) = g.files.get_mut(rel) {
            t.current = after;
        } else {
            g.order.push(rel.to_string());
            g.files.insert(
                rel.to_string(),
                TrackedFile {
                    baseline: before,
                    current: after,
                },
            );
        }
        // 写穿（在锁内：同一作用域的落盘顺序 = 内存顺序）。
        self.persist_locked(&g);
    }

    /// 本变更集已触碰的**工作区相对路径**（按首次写入顺序）。
    ///
    /// #839 P1 用它在子回合前后取差集，得到「这次子任务改动了哪些文件」——
    /// 这是唯一**通用**的路径来源：不依赖各工具的 `Args` 形状（按参数名解析每加一个工具
    /// 就要同步一次提取器），而是复用工具层写盘时本就会调用的 `record_mutation`。
    ///
    /// **只含写路径**：只读探索不会产生条目，此时返回空——语义上正确
    /// （「关键路径」= 被改动的文件），见 [`crate::cm_tools::delegation_host::SubTaskReport`]。
    #[must_use]
    pub fn touched_paths(&self) -> Vec<String> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.order.clone()
    }

    fn snapshot_revision_and_format(&self, max_total_chars: usize) -> (u64, Option<String>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let rev = g.revision;
        let body = format_inner(&g, max_total_chars);
        (rev, body)
    }

    /// 与注入模型的变更集正文一致；供 Web **`GET /workspace/changelog`** 等只读展示。
    pub fn snapshot_markdown(&self, max_total_chars: usize) -> (u64, Option<String>) {
        self.snapshot_revision_and_format(max_total_chars)
    }

    /// **结构化**投影（`GET /workspace/changelog` 的 `files`）：`revision` + 逐路径状态，
    /// 顺序 = 首次触碰顺序（与 [`Self::touched_paths`] 同源）。同一次加锁读出，二者不会错位。
    #[must_use]
    pub fn snapshot_entries(&self) -> (u64, Vec<ChangelistEntry>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.revision, entries_of(&g))
    }

    /// **一次加锁**读出 `GET /workspace/changelog` 的三个字段（`revision` / `markdown` / 结构化条目）。
    ///
    /// 分两次加锁读会让「中间被写一次」的窗口漏出去：`revision` 与 `files` 互相对不上，
    /// 而 Client 拿这个 `revision` 去 `POST …/restore` 会被判过期。所以只暴露这一个组合口。
    #[must_use]
    pub fn snapshot_markdown_with_entries(
        &self,
        max_total_chars: usize,
    ) -> (u64, Option<String>, Vec<ChangelistEntry>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let body = format_inner(&g, max_total_chars);
        (g.revision, body, entries_of(&g))
    }

    /// 还原所需的一对快照（`baseline` = 首次触碰前、`current` = 最近一次写入后），同样连 `revision`
    /// 一起读出：调用方据此做 `expected_revision` 的过期判定。
    #[must_use]
    pub fn restore_items(&self) -> (u64, Vec<ChangelistRestoreItem>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let items = g
            .order
            .iter()
            .filter_map(|p| {
                let t = g.files.get(p)?;
                Some(ChangelistRestoreItem {
                    path: p.clone(),
                    baseline: t.baseline.clone(),
                    current: t.current.clone(),
                })
            })
            .collect();
        (g.revision, items)
    }

    /// 还原成功后把 `current` 对齐到 `baseline`（幂等：已是基线则不动）。
    ///
    /// **有实际变化时**整体 bump 一次 `revision`（一次还原算一次变更，不按路径数累加）：
    /// 于是「拿到旧 `revision` 的第二个还原请求」会因过期被拒，而不是在已还原的树上再做一次判断。
    /// 返回写入后的 `revision`。
    pub fn mark_restored(&self, paths: &[String]) -> u64 {
        let updates: Vec<(String, Option<String>)> = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            paths
                .iter()
                .filter_map(|p| g.files.get(p).map(|t| (p.clone(), t.baseline.clone())))
                .collect()
        };
        self.commit_restore(&updates)
    }

    /// 还原落盘之后同步内存：把各路径的 `current` 换成给定值（`None` = 不存在），整体 bump 一次 `revision`。
    ///
    /// 整文件还原传 `(path, baseline)`（[`Self::mark_restored`] 就是它的特例）；**hunk 级还原**传
    /// `(path, 混合后的全文)`。无实际变化 → 不 bump（幂等）。落盘端口在时写穿。
    pub fn commit_restore(&self, updates: &[(String, Option<String>)]) -> u64 {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        for (path, current) in updates {
            if let Some(t) = g.files.get_mut(path)
                && t.current != *current
            {
                t.current = current.clone();
                changed = true;
            }
        }
        if changed {
            g.revision = g.revision.saturating_add(1);
            self.persist_locked(&g);
        }
        g.revision
    }
}

/// 当前 diff 的 hunk 块数（`@@` 段数）。
///
/// 与 `format_changelist_diff_block` 的 Markdown **同分组**（`grouped_ops(3)` = context 3）：
/// Client 数 Markdown 里的 `@@` 段拿到的编号就是这里的 `0..hunk_count`。
/// 只有 `baseline`/`current` 都在（= `modified`）才有 hunk；其余状态返回 0（hunk 级还原不支持它们）。
#[must_use]
pub fn grouped_hunk_count(baseline: &str, current: &str) -> u32 {
    if baseline == current {
        return 0;
    }
    TextDiff::from_lines(baseline, current).grouped_ops(3).len() as u32
}

/// 把 `current` 里选中的 hunk 换成 `baseline` 的对应片段，返回**混合后的全文**。
///
/// `indices` 与 [`grouped_hunk_count`] 同一编号（`0..hunk_count`，可任意顺序，重复会被忽略）。
/// 任一下标越界 → `None`（调用方按 400 处理：宁可报错也不猜用户想还原哪一块）。
///
/// 换行切分必须与 `TextDiff::from_lines` **逐字节一致**（否则下标对不上、拼出来的文件也会变样）——
/// `split_lines_keep_ending` 照抄它的规则，并由 `split_lines_matches_similar_tokenizer` 钉住。
#[must_use]
pub fn revert_hunks(baseline: &str, current: &str, indices: &[usize]) -> Option<String> {
    let diff = TextDiff::from_lines(baseline, current);
    let groups = diff.grouped_ops(3);
    let mut picked: Vec<usize> = indices.to_vec();
    picked.sort_unstable();
    picked.dedup();
    if picked.iter().any(|i| *i >= groups.len()) {
        return None;
    }
    let old_lines = split_lines_keep_ending(baseline);
    let mut new_lines: Vec<String> = split_lines_keep_ending(current)
        .into_iter()
        .map(str::to_string)
        .collect();
    // 从后往前替换：前面的 `new_range` 下标不会因后面的替换而漂移。
    for gi in picked.into_iter().rev() {
        let g = &groups[gi];
        let (Some(first), Some(last)) = (g.first(), g.last()) else {
            return None;
        };
        let old_range = first.old_range().start..last.old_range().end;
        let new_range = first.new_range().start..last.new_range().end;
        if old_range.end > old_lines.len() || new_range.end > new_lines.len() {
            return None;
        }
        let replacement: Vec<String> = old_lines[old_range]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        new_lines.splice(new_range, replacement);
    }
    Some(new_lines.concat())
}

/// 按 `similar` 的 `tokenize_lines` 同样规则切行：**保留行尾**（`\n` / `\r\n` / 单独的 `\r`），
/// 末尾没有换行的残段也算一行。
///
/// 与 `str::lines()` 的差别正是「保留行尾」与「单独 `\r` 也断行」——`revert_hunks` 靠它把
/// 原内容逐字节拼回去。
fn split_lines_keep_ending(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            out.push(&s[start..i + 1]);
            start = i + 1;
        } else if bytes[i] == b'\r' {
            if bytes.get(i + 1) == Some(&b'\n') {
                out.push(&s[start..i + 2]);
                start = i + 2;
                i += 2;
                continue;
            }
            out.push(&s[start..i + 1]);
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() {
        out.push(&s[start..]);
    }
    out
}

/// 变更集里单个路径的**结构化状态**。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangelistEntryState {
    /// 会话内新建（`baseline` 不存在、`current` 存在）。
    Added,
    /// 内容相对基线有变化。
    Modified,
    /// 会话内删除（`baseline` 存在、`current` 不存在）。
    Deleted,
    /// 净差异为零：与基线相同（含「新建后又被删掉」与「还原回基线」）。
    Unchanged,
}

impl ChangelistEntryState {
    /// 线上的取值（与 `cm_api_contract::workspace::WorkspaceChangelistFileStatus` 的
    /// `snake_case` 一一对应）。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Unchanged => "unchanged",
        }
    }
}
/// 逐路径状态（`GET /workspace/changelog` 的 `files` 每项）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelistEntry {
    pub path: String,
    pub state: ChangelistEntryState,
    /// 当前 diff 的 hunk 块数（`0..hunk_count` 就是 `hunks` 还原能用的编号）；
    /// 非 `modified` 恒为 0（hunk 级还原只支持会话改过的文件）。
    pub hunk_count: u32,
}

/// 还原所需的逐路径快照（`POST /workspace/changelog/restore` 的判据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelistRestoreItem {
    pub path: String,
    /// 首次触碰前的全文；`None` = 当时文件不存在（还原 = 删除它）。
    pub baseline: Option<String>,
    /// 最近一次写入后的全文；`None` = 会话内已被删除（还原 = 写回基线）。
    pub current: Option<String>,
}

fn entries_of(g: &ChangelistInner) -> Vec<ChangelistEntry> {
    g.order
        .iter()
        .filter_map(|p| {
            let t = g.files.get(p)?;
            Some(ChangelistEntry {
                path: p.clone(),
                state: entry_state(t),
                hunk_count: entry_hunk_count(t),
            })
        })
        .collect()
}

/// 只有 `modified`（`baseline` 与 `current` 都在且不同）才有 hunk：其余状态恒 0。
fn entry_hunk_count(t: &TrackedFile) -> u32 {
    match (&t.baseline, &t.current) {
        (Some(b), Some(c)) => grouped_hunk_count(b, c),
        _ => 0,
    }
}

fn entry_state(t: &TrackedFile) -> ChangelistEntryState {
    match (&t.baseline, &t.current) {
        (None, Some(_)) => ChangelistEntryState::Added,
        (Some(_), None) => ChangelistEntryState::Deleted,
        (Some(b), Some(c)) if b != c => ChangelistEntryState::Modified,
        _ => ChangelistEntryState::Unchanged,
    }
}

fn format_inner(inner: &ChangelistInner, max_total_chars: usize) -> Option<String> {
    if inner.order.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    // 注入正文标题不带工具名，避免模型把「CrabMate」误读为当前项目名。
    lines.push("[会话工作区变更集] 下列路径为本会话内工具写入所触碰的**工作区相对路径**（供后续轮次优先参考，避免猜路径）。".to_string());
    lines.push(String::new());
    lines.push("### 已触碰路径（按首次写入顺序）".to_string());
    for p in &inner.order {
        lines.push(format!("- {p}"));
    }
    lines.push(String::new());
    lines.push("### 相对「会话内首次触碰」基线的 unified diff 摘要".to_string());
    lines.push("（大文件或路径过多时可能截断；完整内容请以 `read_file` 为准。）".to_string());
    lines.push(String::new());

    let mut budget = max_total_chars.saturating_sub(estimate_chars(&lines));
    let mut diff_blocks: Vec<String> = Vec::new();

    for p in &inner.order {
        let Some(t) = inner.files.get(p) else {
            continue;
        };
        let block = format_changelist_diff_block(p, t);
        let cost = block.len().div_ceil(2);
        if cost > budget && !diff_blocks.is_empty() {
            diff_blocks.push(format!(
                "\n… 尚有路径未展示（已达 session_workspace_changelist_max_chars≈{max_total_chars} 上限）…"
            ));
            break;
        }
        diff_blocks.push(block);
        budget = budget.saturating_sub(cost);
    }

    lines.push(diff_blocks.join("\n"));
    Some(lines.join("\n"))
}

/// 生成单个路径的 unified diff 块（含新建/删除标注与超长截断）。
fn format_changelist_diff_block(p: &str, t: &TrackedFile) -> String {
    let left = t.baseline.as_deref().unwrap_or("");
    let right = match &t.current {
        Some(s) => s.as_str(),
        None => "",
    };
    let header_note = if t.baseline.is_none() && t.current.is_some() {
        "（新建）"
    } else if t.baseline.is_some() && t.current.is_none() {
        "（已删除）"
    } else {
        ""
    };
    let diff = TextDiff::from_lines(left, right);
    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{p}"), &format!("b/{p}"))
        .to_string();
    const MAX_UNIFIED_BLOCK_CHARS: usize = 6000;
    let unified = if unified.chars().count() > MAX_UNIFIED_BLOCK_CHARS {
        format!(
            "{}…\n（该文件 diff 已截断；请以 read_file 为准）",
            unified
                .chars()
                .take(MAX_UNIFIED_BLOCK_CHARS)
                .collect::<String>()
        )
    } else {
        unified
    };
    if header_note.is_empty() {
        format!("#### `{p}`\n```diff\n{unified}\n```\n")
    } else {
        format!("#### `{p}` {header_note}\n```diff\n{unified}\n```\n")
    }
}

fn estimate_chars(parts: &[String]) -> usize {
    parts.iter().map(|s| s.len().div_ceil(2)).sum()
}

/// 供 `prepare_messages_for_model`：移除旧的注入条并视需要插入最新摘要。
pub fn sync_changelist_user_message(
    messages: &mut Vec<crate::cm_types::Message>,
    changelist: Option<&WorkspaceChangelist>,
    enabled: bool,
    max_body_chars: usize,
) {
    strip_changelist_messages(messages);

    if !enabled {
        return;
    }
    let Some(cl) = changelist else {
        return;
    };
    let (_rev, Some(body)) = cl.snapshot_revision_and_format(max_body_chars) else {
        return;
    };
    if messages.is_empty() {
        return;
    }
    messages.push(crate::cm_types::Message {
        role: "user".to_string(),
        content: Some(body.into()),
        reasoning_content: None,
        reasoning_details: None,
        tool_calls: None,
        name: Some(CRABMATE_WORKSPACE_CHANGELIST_NAME.to_string()),
        tool_call_id: None,
    });
}

fn strip_changelist_messages(messages: &mut Vec<crate::cm_types::Message>) {
    messages.retain(|m| !crate::cm_types::is_workspace_changelist_injection(m));
}

/// 写盘成功后：按相对路径读回当前全文并记入变更集（`before` 为写前快照，`None` 表示当时不存在）。
pub fn record_file_state_after_write(
    cl: Option<&Arc<WorkspaceChangelist>>,
    working_dir: &std::path::Path,
    rel_path: &str,
    before: Option<String>,
) {
    let Some(c) = cl else {
        return;
    };
    let rel = rel_path.trim();
    if rel.is_empty() {
        return;
    }
    let after = match crate::cm_tool_fs::path::absolutize_relative_under_root(working_dir, rel) {
        Ok(p) => std::fs::read_to_string(&p).ok(),
        Err(_) => None,
    };
    c.record_mutation(rel, before, after);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 落盘端口的测试替身：进程内 map，口径与 SQLite 实现一致（按 scope 整段存取）。
    #[derive(Default)]
    struct MemStore {
        scopes: Mutex<HashMap<String, PersistedChangelist>>,
    }
    impl ChangelistPersistence for MemStore {
        fn load(&self, scope: &str) -> Option<PersistedChangelist> {
            self.scopes.lock().unwrap().get(scope).cloned()
        }
        fn save(&self, scope: &str, cl: &PersistedChangelist) {
            self.scopes
                .lock()
                .unwrap()
                .insert(scope.to_string(), cl.clone());
        }
    }

    #[test]
    fn records_and_formats_unified_diff() {
        let cl = WorkspaceChangelist::default();
        cl.record_mutation(
            "src/x.rs",
            Some("fn main() {}\n".to_string()),
            Some("fn main() { let _ = 1; }\n".to_string()),
        );
        let (_r, s) = cl.snapshot_revision_and_format(50_000);
        let s = s.expect("body");
        // 注入正文不得携带工具名，避免模型把「CrabMate」误读为当前项目名。
        assert!(!s.contains("CrabMate"));
        assert!(s.contains("[会话工作区变更集]"));
        assert!(s.contains("src/x.rs"));
        assert!(s.contains("```diff"));
        assert!(s.contains("-fn main() {}"));
        assert!(s.contains("+fn main() { let _ = 1; }"));
    }

    #[test]
    fn sync_appends_changelist_at_end() {
        let cl = WorkspaceChangelist::default();
        cl.record_mutation(
            "a.txt",
            Some("old\n".to_string()),
            Some("new\n".to_string()),
        );
        let mut msgs = vec![
            crate::cm_types::Message::system_only("sys"),
            crate::cm_types::Message::user_only("hi"),
        ];
        sync_changelist_user_message(&mut msgs, Some(&cl), true, 50_000);
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0].role, "system");
        assert_eq!(
            crate::cm_types::message_content_as_str(&msgs[1].content),
            Some("hi")
        );
        assert_eq!(
            msgs[2].name.as_deref(),
            Some(CRABMATE_WORKSPACE_CHANGELIST_NAME)
        );
        assert!(
            crate::cm_types::message_content_as_str(&msgs[2].content)
                .is_some_and(|c| c.contains("a.txt"))
        );
    }

    /// 结构化投影的四种状态；顺序 = 首次触碰顺序。
    #[test]
    fn snapshot_entries_classifies_added_modified_deleted_unchanged() {
        let cl = WorkspaceChangelist::default();
        cl.record_mutation("new.txt", None, Some("n".to_string())); // added
        cl.record_mutation("mod.txt", Some("a".to_string()), Some("b".to_string())); // modified
        cl.record_mutation("del.txt", Some("a".to_string()), None); // deleted
        cl.record_mutation("same.txt", Some("a".to_string()), Some("a".to_string())); // unchanged
        let (rev, entries) = cl.snapshot_entries();
        assert_eq!(rev, 4);
        let got: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.path.as_str(), e.state.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("new.txt", "added"),
                ("mod.txt", "modified"),
                ("del.txt", "deleted"),
                ("same.txt", "unchanged"),
            ]
        );
    }

    /// `mark_restored`：把 `current` 对齐到 `baseline`，**整体** bump 一次 revision（不按路径数累加）；
    /// 已经是基线时**不** bump（幂等），于是重复还原不会让 revision 一直涨。
    #[test]
    fn mark_restored_bumps_revision_once_and_is_idempotent() {
        let cl = WorkspaceChangelist::default();
        cl.record_mutation("a.txt", Some("old".to_string()), Some("new".to_string()));
        cl.record_mutation("b.txt", None, Some("new".to_string()));
        let (rev0, _) = cl.restore_items();
        assert_eq!(rev0, 2);

        let rev1 = cl.mark_restored(&["a.txt".to_string(), "b.txt".to_string()]);
        assert_eq!(rev1, 3, "一次还原只 bump 一次，不按路径数累加");
        let (_, entries) = cl.snapshot_entries();
        assert!(
            entries
                .iter()
                .all(|e| e.state == ChangelistEntryState::Unchanged),
            "还原后两条都回到与基线相同：{entries:?}"
        );
        let (rev_after, items) = cl.restore_items();
        assert_eq!(rev_after, 3);
        assert_eq!(items[0].current.as_deref(), Some("old"));
        assert_eq!(items[1].current, None, "新建文件还原后 = 不存在");

        // 已在基线：再调用不 bump。
        let rev2 = cl.mark_restored(&["a.txt".to_string(), "b.txt".to_string()]);
        assert_eq!(rev2, 3, "幂等：没有实际变化就不 bump");
    }

    /// 落盘端口：写穿 + 「新 registry 懒加载」= 重启后仍能还原的那个不变式。
    #[test]
    fn persistence_writes_through_and_new_registry_loads_lazily() {
        let store = Arc::new(MemStore::default());
        let reg1 = Arc::new(WorkspaceChangelistRegistry::default());
        reg1.set_persistence(Some(Arc::clone(&store) as Arc<dyn ChangelistPersistence>));
        {
            let cl = reg1.changelist_for_scope("conv-1");
            cl.record_mutation("a.txt", Some("old".to_string()), Some("new".to_string()));
            cl.record_mutation("b.txt", None, Some("created".to_string()));
        }
        let persisted = store
            .load("conv-1")
            .expect("写穿：每次 record_mutation 都落盘");
        assert_eq!(persisted.revision, 2);
        assert_eq!(persisted.entries.len(), 2);
        assert_eq!(persisted.entries[0].path, "a.txt");
        assert_eq!(persisted.entries[1].baseline, None);

        // 「重启」：新 registry + 同一份落盘 → 懒加载拿到同样的 revision 与条目。
        let reg2 = Arc::new(WorkspaceChangelistRegistry::default());
        reg2.set_persistence(Some(Arc::clone(&store) as Arc<dyn ChangelistPersistence>));
        let cl2 = reg2.changelist_for_scope("conv-1");
        let (rev, items) = cl2.restore_items();
        assert_eq!(rev, 2);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].baseline.as_deref(), Some("old"));
        assert_eq!(items[0].current.as_deref(), Some("new"));
        assert_eq!(items[1].baseline, None);

        // 还原也会写穿（`commit_restore` 里）。
        assert_eq!(cl2.mark_restored(&["a.txt".to_string()]), 3);
        assert_eq!(store.load("conv-1").expect("persisted").revision, 3);
        assert_eq!(
            store.load("conv-1").expect("persisted").entries[0]
                .current
                .as_deref(),
            Some("old")
        );

        // 没写过的 scope 照样是空表。
        assert!(
            reg2.changelist_for_scope("conv-2")
                .restore_items()
                .1
                .is_empty()
        );
    }

    /// 端口**后装 / 卸掉**对已经加载的 scope 立刻生效（`PersistTarget` 只存 `Weak`、写穿时现查）：
    /// 这是 `POST /config/session/conversation-store` 换后端时不能漂的那条。
    #[test]
    fn attaching_persistence_after_load_takes_effect_immediately() {
        let store = Arc::new(MemStore::default());
        let reg = Arc::new(WorkspaceChangelistRegistry::default());
        // 先无端口：加载 + 写一次 → 只有内存。
        let cl = reg.changelist_for_scope("conv-1");
        cl.record_mutation("a.txt", None, Some("v1".to_string()));
        assert!(store.load("conv-1").is_none(), "没装端口时不落盘");

        // 后装端口：**同一个句柄**的下一次写就落盘（不必重新加载）。
        reg.set_persistence(Some(Arc::clone(&store) as Arc<dyn ChangelistPersistence>));
        cl.record_mutation("b.txt", None, Some("v2".to_string()));
        let p = store.load("conv-1").expect("装上端口后立刻写穿");
        assert_eq!(p.revision, 2);
        assert_eq!(p.entries.len(), 2, "内存里原来那条也一起进快照");

        // 卸掉端口：立刻停写（内存里仍保留）。
        reg.set_persistence(None);
        cl.record_mutation("c.txt", None, Some("v3".to_string()));
        assert_eq!(
            store.load("conv-1").expect("persisted").revision,
            2,
            "卸掉后不再写穿"
        );
        assert_eq!(cl.touched_paths().len(), 3, "内存里三条都在");
    }

    #[test]
    fn hunk_count_and_revert_hunks_roundtrip() {
        let baseline = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\n";
        // 两处相隔很远的改动 → 两个 hunk（context 3 不会把它们并到一起）。
        let current = "l1\nl2\nL3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nL12\n";
        assert_eq!(grouped_hunk_count(baseline, current), 2);

        // 只还原第 1 个 hunk：第 1 处回基线、第 2 处保持会话改动。
        let mixed = revert_hunks(baseline, current, &[0]).expect("revert hunk 0");
        assert_eq!(mixed, "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nL12\n");
        assert_eq!(grouped_hunk_count(baseline, &mixed), 1, "剩一个 hunk");

        // 全选 = 回到基线；空选 = 原样（无操作）。
        assert_eq!(
            revert_hunks(baseline, current, &[0, 1]).expect("revert all"),
            baseline
        );
        assert_eq!(
            revert_hunks(baseline, current, &[]).expect("revert none"),
            current
        );
        // 越界 → None（调用方按 400 处理）。
        assert!(revert_hunks(baseline, current, &[2]).is_none());
        // 相同文本没有 hunk。
        assert_eq!(grouped_hunk_count(baseline, baseline), 0);
    }

    /// 行切分必须与 `similar` 的 `tokenize_lines` 一致（否则下标的行号对不上、拼出来的文件变样）：
    /// 这里直接拿 `TextDiff` 的 ops 对拍，覆盖「无尾换行」「CRLF」「单独 CR」三种边界。
    #[test]
    fn split_lines_matches_similar_tokenizer() {
        for (a, b) in [
            ("a\nb\n", "a\nB\n"),
            ("a\nb", "a\nb\nc"),          // 无尾换行
            ("a\r\nb\r\n", "a\r\nB\r\n"), // CRLF
            ("a\rb\r", "a\rB\r"),         // 单独 CR
            ("", "x\n"),
        ] {
            for s in [a, b] {
                let lines = split_lines_keep_ending(s);
                assert_eq!(lines.concat(), s, "切分必须无损可拼回原文：{s:?}");
            }
            let diff = TextDiff::from_lines(a, b);
            let max_old = diff
                .ops()
                .iter()
                .map(|op| op.old_range().end)
                .max()
                .unwrap_or(0);
            let max_new = diff
                .ops()
                .iter()
                .map(|op| op.new_range().end)
                .max()
                .unwrap_or(0);
            assert!(max_old <= split_lines_keep_ending(a).len());
            assert!(max_new <= split_lines_keep_ending(b).len());
        }
    }
}
