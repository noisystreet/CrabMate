//! `summarize_tool_call` 的摘要形态测试（拆出以降低 `tests.rs` 物理行数）。

use super::*;

/// 摘要行上限的唯一来源（与 `summary_args::fold_and_cap_summary_line` 同一常量）。
const SUMMARY_MAX_CHARS: usize = crate::cm_tool_registry::summary_args::TOOL_SUMMARY_MAX_CHARS;

#[test]
fn test_summarize_tool_call_static() {
    let s = summarize_tool_call("cargo_check", "{}");
    assert_eq!(s, Some("cargo check".to_string()));
}

#[test]
fn test_summarize_tool_call_dynamic() {
    let s = summarize_tool_call("create_file", r#"{"path":"src/foo.rs","content":"hello"}"#);
    assert_eq!(s, Some("create file: src/foo.rs".to_string()));
}

#[test]
fn test_summarize_tool_call_dynamic_run_command() {
    let s = summarize_tool_call("run_command", r#"{"command":"ls","args":["-la"]}"#);
    assert_eq!(s, Some("ls -la".to_string()));
}

/// 模型把整条命令写成数组时摘要仍要出来：字段是 `String` 时反序列化失败，
/// 摘要会退化成占位串 `tool: run_command`，客户端只能再解析一遍参数补回来。
#[test]
fn test_summarize_tool_call_run_command_array_command() {
    let s = summarize_tool_call("run_command", r#"{"command":["git","status","-sb"]}"#);
    assert_eq!(s, Some("git status -sb".to_string()));
}

/// 数组只放程序名、参数另起 `args`：两者都要出现在摘要里。
#[test]
fn test_summarize_tool_call_run_command_array_plus_args() {
    let s = summarize_tool_call(
        "run_command",
        r#"{"command":["git"],"args":["status","-sb"]}"#,
    );
    assert_eq!(s, Some("git status -sb".to_string()));
}

/// `command` 为空串时 `summary_line` 返回 `None`，但**通用参数摘要兜底**仍会给出真实参数
/// （`args=ls`）——兜底只认「有没有可展示的参数」，不认「工具自己的摘要推不推得出」。
#[test]
fn test_summarize_tool_call_run_command_empty_command() {
    let s = summarize_tool_call("run_command", r#"{"command":"","args":["ls"]}"#);
    assert_eq!(s.as_deref(), Some("args=ls"));
}

/// 卡片行要用注册名 `search_replace`：曾硬编码 `search-replace{}: …`，客户端因此显示
/// 了一个工具列表里不存在的连字符名（TUI 还得再归一化一次才不重复打印名字）。
#[test]
fn test_summarize_tool_call_search_replace_preview_uses_registry_name() {
    let s = summarize_tool_call(
        "search_replace",
        r#"{"path":"a.rs","search":"foo","dry_run":true}"#,
    );
    assert_eq!(
        s.as_deref(),
        Some(r#"search_replace (preview): a.rs / "foo""#)
    );
}

/// 写入形态同样不带连字符，`(preview)` 后缀只在预览时出现。
#[test]
fn test_summarize_tool_call_search_replace_write_uses_registry_name() {
    let s = summarize_tool_call(
        "search_replace",
        r#"{"path":"a.rs","search":"foo","dry_run":false}"#,
    );
    assert_eq!(s.as_deref(), Some(r#"search_replace: a.rs / "foo""#));
}

// ── `script` 形态（本轮修的 bug）───────────────────────────────────────────

/// `script` 与 `command`/`args` 互斥；此前摘要只读 `command`，于是所有 script 型组合命令的
/// 摘要恒为 `None`（SSE 省略 `summary` 键、卡片上只剩前缀）。
#[test]
fn test_summarize_tool_call_run_command_script() {
    let s = summarize_tool_call(
        "run_command",
        r#"{"script":"cd /repo && grep -rn x src | head -20"}"#,
    );
    assert_eq!(s.as_deref(), Some("cd /repo && grep -rn x src | head -20"));
}

/// 多行脚本折叠为**一行**（SSE 的 `summary` 是一行文本）。
#[test]
fn test_summarize_tool_call_run_command_script_folds_newlines() {
    let s = summarize_tool_call("run_command", r#"{"script":"cd /repo\n  ls | head"}"#);
    assert_eq!(s.as_deref(), Some("cd /repo ls | head"));
}

/// 摘要随 SSE 下发并写进会话库 ⇒ 必须过启发式脱敏。
#[test]
fn test_summarize_tool_call_redacts_secrets_in_script() {
    let s = summarize_tool_call(
        "run_command",
        r#"{"script":"curl -H \"Authorization: Bearer abcdefgh12345678\" https://x"}"#,
    )
    .expect("summary");
    assert!(!s.contains("abcdefgh12345678"), "{s}");
    assert!(s.contains("Bearer <redacted>"), "{s}");

    let s = summarize_tool_call(
        "run_command",
        r#"{"script":"API_KEY=sk-abcdefghijklmnop make"}"#,
    )
    .expect("summary");
    assert!(!s.contains("sk-abcdefghijklmnop"), "{s}");
    assert!(s.contains("sk-<redacted>"), "{s}");

    let s = summarize_tool_call(
        "run_command",
        r#"{"script":"curl https://x?a=1&token=tok123456"}"#,
    )
    .expect("summary");
    assert!(!s.contains("tok123456"), "{s}");
    assert!(s.contains("token=<redacted>"), "{s}");
}

/// server 只做**安全上限**（`TOOL_SUMMARY_MAX_CHARS`）与省略号；按界面宽度的截断归 Client
/// 显示层，所以 300 字符的脚本原样保留。
#[test]
fn test_summarize_tool_call_caps_only_at_the_safety_limit() {
    let mid = "m".repeat(300);
    let args = serde_json::json!({ "script": mid }).to_string();
    let s = summarize_tool_call("run_command", &args).expect("summary");
    assert_eq!(s.chars().count(), 300, "不应在 40/48 这类宽度上截断");

    let long = "a".repeat(SUMMARY_MAX_CHARS + 50);
    let args = serde_json::json!({ "script": long }).to_string();
    let s = summarize_tool_call("run_command", &args).expect("summary");
    assert_eq!(s.chars().count(), SUMMARY_MAX_CHARS);
    assert!(s.ends_with('…'), "{s}");
}

// ── 通用参数摘要兜底 ───────────────────────────────────────────────────────

/// `summary_line` 推不出来（返回 `None`）时退回**通用参数摘要**：真实参数，不是
/// `tool: <name>` 占位文案（#1604 禁）。
#[test]
fn test_summarize_tool_call_generic_fallback_uses_semantic_slots() {
    // `structured` 的 action 不认识 → `summary_line` 为 None → 兜底取 path 槽。
    assert_eq!(
        summarize_tool_call("structured", r#"{"action":"nope","path":"Cargo.toml"}"#).as_deref(),
        Some("path=Cargo.toml")
    );
    // shell 槽裸出（与 Client `tool_display` 同一优先级）。
    assert_eq!(
        summarize_tool_call("structured", r#"{"command":"git status"}"#).as_deref(),
        Some("git status")
    );
    // 槽都命不中时取前两组 `key=value`（`action` 属 ident 槽，这里换成两个都不在槽里的键）。
    // 顺序是 `serde_json::Map` 的字典序（`bar` < `baz`），不是入参书写顺序。
    assert_eq!(
        summarize_tool_call("structured", r#"{"foo":1,"bar":"x","baz":2}"#).as_deref(),
        Some("bar=x baz=2")
    );
    // 槽位命中时按**槽位优先级**取第一个命中的槽（**Query 槽在 Path 槽之前**，与 Client
    // `tool_display` 的 `VALUE_SLOTS` 同序；#1619），不是字典序（字典序会给出 `path=a.rs`）。
    assert_eq!(
        summarize_tool_call(
            "structured",
            r#"{"pattern":"x","path":"a.rs","action":"nope"}"#
        )
        .as_deref(),
        Some("pattern=x")
    );
}

/// 兜底优先 Query 槽的**真实**成因：`glob_files` 的 `pattern` 是数组成员 → 摘要侧 `arg_str`
/// 判「类型不符」→ `summary_line` 为 `None` → 落到通用参数摘要。修复前这里是 `path=src`
/// （Path 槽排在 Query 槽之前），#1619。
#[test]
fn test_summarize_tool_call_generic_fallback_prefers_query_slot() {
    assert_eq!(
        summarize_tool_call("glob_files", r#"{"pattern":["**/*.rs"],"path":"src"}"#).as_deref(),
        Some("pattern=**/*.rs")
    );
}

/// `ToolSummaryKind::None` 的工具**不**走兜底：那是显式的「没有摘要」。
#[test]
fn test_summarize_tool_call_none_kind_has_no_generic_fallback() {
    assert_eq!(summarize_tool_call("env_var_check", "{}"), None);
    assert_eq!(
        summarize_tool_call("env_var_check", r#"{"names":["PATH"]}"#),
        None
    );
}
