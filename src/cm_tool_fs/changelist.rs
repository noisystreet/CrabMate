//! 按会话作用域（`long_term_memory_scope_id` / Web `conversation_id`）累积**工作区内工具写入**的相对路径与 unified diff 摘要，
//! 在每次调用模型前注入一条 `user` 消息（见 [`crate::cm_types::CRABMATE_WORKSPACE_CHANGELIST_NAME`]），减少大仓库下路径猜测。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use similar::TextDiff;

use crate::cm_types::CRABMATE_WORKSPACE_CHANGELIST_NAME;

/// `scope_id` → 本会话变更集；由 Web/CLI 入口显式持有 [`Arc<WorkspaceChangelistRegistry>`]，**不**使用进程级 `static`。
#[derive(Default)]
pub struct WorkspaceChangelistRegistry {
    scopes: Mutex<HashMap<String, Arc<WorkspaceChangelist>>>,
}

impl WorkspaceChangelistRegistry {
    /// 返回给定作用域的变更集句柄（不存在则插入空表）。
    pub fn changelist_for_scope(self: &Arc<Self>, scope_id: &str) -> Arc<WorkspaceChangelist> {
        let key = scope_id.trim();
        let key_owned = if key.is_empty() {
            "__default__".to_string()
        } else {
            key.to_string()
        };
        let mut guard = self.scopes.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .entry(key_owned)
            .or_insert_with(|| Arc::new(WorkspaceChangelist::default()))
            .clone()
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
            return;
        }
        g.order.push(rel.to_string());
        g.files.insert(
            rel.to_string(),
            TrackedFile {
                baseline: before,
                current: after,
            },
        );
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
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        for p in paths {
            if let Some(t) = g.files.get_mut(p)
                && t.current != t.baseline
            {
                t.current = t.baseline.clone();
                changed = true;
            }
        }
        if changed {
            g.revision = g.revision.saturating_add(1);
        }
        g.revision
    }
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
            })
        })
        .collect()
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
}
