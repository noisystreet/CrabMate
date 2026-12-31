//! `changelist` 的单测：状态分类、hunk 往返、条数上限、落盘端口与注入正文。
//!
//! 单独成文件是为了让 `changelist.rs` 留在 fn-nloc 门禁的文件行数上限内
//! （与 `web/workspace/git_projection_tests.rs` 同一口径）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use similar::TextDiff;

use super::changelist::*;
use crate::cm_types::CRABMATE_WORKSPACE_CHANGELIST_NAME;
use crate::conversation_store::{ChangelistPersistence, PersistedChangelist};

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
    let (_r, s) = cl.snapshot_markdown(50_000);
    let s = s.expect("body");
    // 注入正文不得携带工具名，避免模型把「CrabMate」误读为当前项目名。
    assert!(!s.contains("CrabMate"));
    assert!(s.contains("[会话工作区变更集]"));
    assert!(s.contains("src/x.rs"));
    assert!(s.contains("```diff"));
    assert!(s.contains("-fn main() {}"));
    assert!(s.contains("+fn main() { let _ = 1; }"));
}

/// 条数上限：`entries` 只给前 `limit` 条，`total` 仍是全量（截断标志靠二者比较）。
///
/// 「先截断再算 `hunk_count`」是性能取舍也有语义后果：被截掉的条目**不带** hunk 数
/// （客户端拿不到它们的下标，也就不会发起越界的 hunk 还原）。
#[test]
fn snapshot_entries_respects_limit_and_reports_total() {
    let cl = WorkspaceChangelist::default();
    for p in ["a.txt", "b.txt", "c.txt"] {
        cl.record_mutation(p, None, Some("x\n".to_string()));
    }
    let (rev, body, entries, total) = cl.snapshot_markdown_with_entries(50_000, 2);
    assert_eq!(rev, 3, "revision 只按记录次数算，与 limit 无关");
    assert!(body.is_some(), "markdown 不受条数上限影响");
    assert_eq!(total, 3, "total 必须是全量");
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, vec!["a.txt", "b.txt"], "前 limit 条 = 首次触碰顺序");

    // limit 0：一条不给，但 total 照旧（UI 能说出「有 N 条，限 0 条」）。
    let (_, _, entries, total) = cl.snapshot_markdown_with_entries(50_000, 0);
    assert!(entries.is_empty());
    assert_eq!(total, 3);

    // limit 不小于总量：全给，total 相等（= files_truncated 判据为 false）。
    let (_, _, entries, total) = cl.snapshot_markdown_with_entries(50_000, 3);
    assert_eq!(entries.len(), 3);
    assert_eq!(total, 3);
}

/// 两个预算互不裁剪：`markdown` 被字符预算裁到放不下第二个 diff 块时，`files` 仍完整。
///
/// 注意第一个 diff 块**总会**给（`cost > budget && !diff_blocks.is_empty()`），所以判据是
/// 「第二条的 diff 段没了 + 出现截断提示」，不是「一条 diff 都没有」。
#[test]
fn files_are_not_cropped_by_the_markdown_budget() {
    let cl = WorkspaceChangelist::default();
    for p in ["a.txt", "b.txt"] {
        cl.record_mutation(p, Some("old\n".to_string()), Some("new\n".to_string()));
    }
    let (_rev, body, entries, total) = cl.snapshot_markdown_with_entries(10, 500);
    assert_eq!(total, 2, "files 不被 max_total_chars 裁");
    assert_eq!(entries.len(), 2);
    let body = body.expect("body");
    assert!(
        body.contains("#### `a.txt`"),
        "第一块总会给（至少让用户看到一个）：{body}"
    );
    assert!(
        !body.contains("#### `b.txt`"),
        "预算放不下第二块，应被裁：{body}"
    );
    assert!(
        body.contains("尚有路径未展示"),
        "裁了就要有提示（不静默截断）：{body}"
    );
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

/// `unified_diff_for` 的截断判据：**按字符**卡在 `UNIFIED_DIFF_MAX_CHARS`，且判据是 `>`（刚好等于不算截断）。
///
/// 与 markdown 里那块共用同一个额度，所以「一边全一边半」在结构上不可能。
#[test]
fn unified_diff_for_flags_truncation_at_the_char_boundary() {
    let small = unified_diff_for("a.txt", Some("old\n"), Some("new\n"));
    assert!(!small.1, "小 diff 不该截断");
    assert!(small.0.contains("--- a/a.txt"), "{}", small.0);
    assert!(small.0.contains("+++ b/a.txt"), "{}", small.0);

    // 造一段超过上限的 diff（每行 ~40 字符）。
    let before: String = (0..400)
        .map(|i| format!("old line number {i} with padding xxxxxxxx\n"))
        .collect();
    let after: String = (0..400)
        .map(|i| format!("new line number {i} with padding yyyyyyyy\n"))
        .collect();
    let (text, truncated) = unified_diff_for("huge.txt", Some(&before), Some(&after));
    assert!(truncated, "必须报告截断");
    assert_eq!(
        text.chars().count(),
        UNIFIED_DIFF_MAX_CHARS,
        "截断点是**字符**上限，不是字节"
    );
}

/// `path_diff`：只给这一条（不克隆全量），未知路径给 `None`；`hunk_count` 与列表同口径。
#[test]
fn path_diff_returns_only_the_requested_path() {
    let cl = WorkspaceChangelist::default();
    cl.record_mutation("a.txt", Some("x\n".to_string()), Some("y\n".to_string()));
    let (rev, found) = cl.path_diff("a.txt");
    let found = found.expect("命中");
    assert_eq!(rev, 1);
    assert_eq!(found.state, ChangelistEntryState::Modified);
    assert_eq!(found.hunk_count, 1, "一处改动 = 一个 hunk");
    assert_eq!(found.baseline.as_deref(), Some("x\n"));
    assert_eq!(found.current.as_deref(), Some("y\n"));

    let (_, missing) = cl.path_diff("nope.txt");
    assert!(missing.is_none(), "不在变更集里 → None（路由按 404）");
    // 首尾空白**不** trim：`" a.txt"` 是另一个 key。
    let (_, padded) = cl.path_diff(" a.txt");
    assert!(padded.is_none(), "不 trim：带空白的路径查不到");
}

/// `diff` 的 `@@` 段数**必须等于** `grouped_hunk_count`（= 列表里的 `hunk_count`）——对任意改动间距都成立。
///
/// 这条不变式是「点开看的第 N 段」与「按 hunk 还原的下标 N」对得上的前提：`unified_diff()` 的
/// `context_radius(3)` 与 `grouped_ops(3)` 一旦分组规则不同（例如 3 行 vs 6 行合并阈值），
/// 中间隔着几行未改动内容的两处改动就会被一边并成一段、一边拆成两段。
#[test]
fn diff_hunk_markers_match_grouped_hunk_count() {
    for gap in [0usize, 1, 2, 3, 4, 5, 6, 7, 8, 12] {
        let mut after: Vec<String> = (0..(gap + 12)).map(|i| format!("line {i}\n")).collect();
        after[2] = "changed A\n".to_string();
        let second = 2 + gap + 1;
        after[second] = "changed B\n".to_string();
        let before: Vec<String> = (0..(gap + 12)).map(|i| format!("line {i}\n")).collect();
        let (b, a) = (before.concat(), after.concat());

        let (diff, _truncated) = unified_diff_for("x.txt", Some(&b), Some(&a));
        let markers = diff.lines().filter(|l| l.starts_with("@@")).count() as u32;
        assert_eq!(
            markers,
            grouped_hunk_count(&b, &a),
            "gap={gap} 行时 `@@` 段数与 `hunk_count` 不一致（分组规则漂了？）"
        );
    }
}

/// `unchanged` 形态（净差异为零）：没有 hunk，`@@` 段数 0（`diff` 只剩 `a/` `b/` 头）。
///
/// 这条钉住「`unchanged` 也会出现在 `files` 里、也能调 diff 端点」时客户端拿到的形状——
/// 别把它当成「有 N 段」去对齐 hunk 下标。
#[test]
fn unified_diff_for_unchanged_has_no_hunks() {
    let (diff, truncated) = unified_diff_for("x.txt", Some("same\n"), Some("same\n"));
    assert!(!truncated);
    assert_eq!(
        diff.lines().filter(|l| l.starts_with("@@")).count(),
        0,
        "无改动不应出现 @@：{diff}"
    );
    assert!(
        !diff
            .lines()
            .any(|l| l.starts_with('+') || l.starts_with('-')),
        "无改动不应出现增删行：{diff}"
    );
}
