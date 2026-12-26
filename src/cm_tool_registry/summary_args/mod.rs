//! 摘要侧的「Args 同源」取值层（#1157）。
//!
//! 每个动态摘要工具在 `tool_summary_args/` 里写一个 `impl ToolArgsSummary for XArgs`，
//! `builtin_tool! { summary: dynamic }` 直接从 Args 类型派生摘要行。
//!
//! **不要** `serde_json::from_value::<XArgs>`：Args 普遍带 `deny_unknown_fields`（schema 需要
//! `additionalProperties: false`），模型多传一个字段就会让摘要静默消失。字段级取值一律走下面的
//! `arg_*` helper——它们把「缺键 / `null` 算没给」与「类型不符算失败」分开表达。

/// #1157：摘要与 Args **同源**后的实现形态——从 args JSON 宽容取值。
///
/// 为什么不直接 `serde_json::from_value::<XArgs>`：`tool_param_types` 的 Args 普遍带
/// `#[serde(deny_unknown_fields)]`（schema 需要 `additionalProperties: false`），而模型
/// 给的 `arguments` 常多带一两个字段。旧的 `*SummaryArgs` 是**故意**不带该属性、只声明
/// 摘要用得到的字段子集。若改成反序列化整个 Args，「参数合法但多一个字段」会让摘要
/// **静默消失**——Chat 面板少一行，且没有任何错误提示。因此摘要侧只按字段名取值。
pub(crate) trait ToolArgsSummary {
    /// 缺失 / 类型不符的字段按「没给」处理，不影响其余部分。
    fn summary_line(args: &serde_json::Value) -> Option<String>;
}

/// 取字符串参数：缺失、类型不符、全空白都算「没给」。
pub(super) fn arg_str<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// 按一组同义键名依次取字符串参数（主名在前，别名在后）。
///
/// 用于「入参键名有主名 + 兼容别名」的工具：`args_summary` 读的是**原始 JSON**，
/// 只认主名会让旧名调用静默丢掉整行摘要（Chat 面板少一行，且没有错误提示）。
pub(super) fn arg_str_any<'a>(
    args: &'a serde_json::Value,
    key: &str,
    aliases: &[&str],
) -> Option<&'a str> {
    arg_str(args, key).or_else(|| aliases.iter().find_map(|alias| arg_str(args, alias)))
}

/// 取非负整数参数：缺失或类型不符算「没给」。
pub(super) fn arg_u64(args: &serde_json::Value, key: &str) -> Option<u64> {
    args.get(key).and_then(serde_json::Value::as_u64)
}

/// 取布尔参数：缺失或类型不符算「没给」（默认值由调用方决定）。
pub(super) fn arg_bool(args: &serde_json::Value, key: &str) -> Option<bool> {
    args.get(key).and_then(serde_json::Value::as_bool)
}

/// 取**原样**字符串参数：不 trim、不把空串当「没给」。
///
/// 迁移时用于旧结构体 `Option<String>` + `unwrap_or(默认值)` 的语义（`code_stats` 的
/// 缺省 `.`、`dependency_graph` 的缺省 `mermaid` 等）：`arg_str` 会把空白当「没给」并
/// 回落默认值，那会改变「显式传空白」时的输出，所以这类字段走这个更贴近原语义的取值。
pub(super) fn arg_str_raw<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(serde_json::Value::as_str)
}

/// `Option<String>` 语义：缺键 / `null` ⇒ `Some(None)`；类型不符 ⇒ `None`（放弃整条摘要）。
///
/// #1157：旧 `*SummaryArgs` 的宽容度是**逐字段**不同的——`Option<T>` / `Vec<T>` 缺键可以被
/// `#[serde(default)]` 放过，但**类型不符一定整体反序列化失败**（= 没有摘要）。摘要改成从
/// `&Value` 手取值后，最顺手的退化就是「类型不符也被当成没给」——摘要会凭空多出一行，且没有
/// 任何报错。所以这类字段一律走下面三个 helper，别直接 `args.get(..)?.as_str()`。
pub(super) fn arg_opt_str<'a>(args: &'a serde_json::Value, key: &str) -> Option<Option<&'a str>> {
    match args.get(key) {
        None => Some(None),
        Some(v) if v.is_null() => Some(None),
        Some(serde_json::Value::String(s)) => Some(Some(s)),
        Some(_) => None,
    }
}

/// `Vec<String>` + `#[serde(default)]` 语义：缺键 ⇒ 空数组；`null` / 非数组 / 含非字符串元素
/// ⇒ `None`（放弃整条摘要）。
pub(super) fn arg_str_vec<'a>(args: &'a serde_json::Value, key: &str) -> Option<Vec<&'a str>> {
    match args.get(key) {
        None => Some(Vec::new()),
        Some(v) => v.as_array()?.iter().map(|item| item.as_str()).collect(),
    }
}

/// `Option<u64>` 语义：缺键 / `null` ⇒ `Some(None)`；非整数或负数 ⇒ `None`（放弃整条摘要）。
pub(super) fn arg_opt_u64(args: &serde_json::Value, key: &str) -> Option<Option<u64>> {
    match args.get(key) {
        None => Some(None),
        Some(v) if v.is_null() => Some(None),
        Some(v) => v.as_u64().map(Some),
    }
}

/// `Option<bool>` 语义：缺键 / `null` ⇒ `Some(None)`；非布尔 ⇒ `None`（放弃整条摘要）。
pub(super) fn arg_opt_bool(args: &serde_json::Value, key: &str) -> Option<Option<bool>> {
    match args.get(key) {
        None => Some(None),
        Some(v) if v.is_null() => Some(None),
        Some(v) => v.as_bool().map(Some),
    }
}

/// `bool` + `#[serde(default)]` 语义：缺键 ⇒ `Some(false)`；`null` / 非布尔 ⇒ `None`。
pub(super) fn arg_bool_default(args: &serde_json::Value, key: &str) -> Option<bool> {
    match args.get(key) {
        None => Some(false),
        Some(v) => v.as_bool(),
    }
}

/// `String` + `#[serde(default)]` 语义：缺键 ⇒ `Some("")`；`null` / 非字符串 ⇒ `None`。
pub(super) fn arg_str_default<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    match args.get(key) {
        None => Some(""),
        Some(v) => v.as_str(),
    }
}

// ── 摘要出口：单行化 → 脱敏 → 安全上限 ──────────────────────────────────────

/// 摘要行的字符上限（Unicode 标量）。
///
/// Server 只负责「语义完整的一行」，**不按界面宽度截断**：截断与省略号是 Client 显示层的
/// 职责（`crabmate-client-api::tool_display::LINE_MAX_CHARS` /
/// `crabmate-tool-card::COMPACT_MAX_CHARS`）。这里只是防畸形的安全上限——一条命令、一个长
/// query 都够放，超了才截尾加 `…`。
pub(crate) const TOOL_SUMMARY_MAX_CHARS: usize = 1024;

/// 摘要出口的统一收尾：折叠空白为单行 + 超上限截尾。
///
/// 这两件事此前由各工具自己干（7 处各自 `truncate_chars(…, 40)`）：截掉的都是信息量最大的
/// 尾部，而 `script` 这类多行入参还会把换行带进 SSE 的一行摘要。收在一处后，各工具的
/// `summary_line` 只需要给出**完整**的一行。
///
/// **脱敏不在这里**：本模块是零 `crate::` 依赖的注册面（`scripts/check-crate-deps.sh`），
/// `redact_secrets_in_line` 由调用方 `cm_tools::tools::assembly` 施加（先脱敏、再收尾）。
pub(crate) fn fold_and_cap_summary_line(line: String) -> Option<String> {
    let folded = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.is_empty() {
        return None;
    }
    let count = folded.chars().count();
    if count <= TOOL_SUMMARY_MAX_CHARS {
        return Some(folded);
    }
    let mut out: String = folded.chars().take(TOOL_SUMMARY_MAX_CHARS - 1).collect();
    out.push('…');
    Some(out)
}

// ── 通用参数摘要（兜底）───────────────────────────────────────────────────

/// 语义槽：**与 Client `crabmate-client-api::tool_display` 同一套、同一优先级**。
///
/// 两边不一致会让同一次调用在实时（SSE）与水合（历史回放）两条路上给出不同的一行。
/// 组序照 Client 的 `VALUE_SLOTS = [Query, Path, Url, Ident]`——**Query 在 Path 之前**：
/// `search_in_files` / `glob_files` 同时带 `pattern` 与 `path`（`root`）时，前者才是
/// 「这次在找什么」，`root=.` 几乎没有信息量（#1619）。
const SHELL_SLOT_KEYS: [&str; 3] = ["command", "cmd", "script"];
const VALUE_SLOT_KEYS: [&[&str]; 4] = [
    &["pattern", "query", "regex", "symbol"],
    &["path", "paths", "file", "target", "root"],
    &["url", "endpoint"],
    &["id", "name", "session_id", "action"],
];

/// 通用参数摘要：具体工具的 `summary_line` 推不出来时，按语义槽从 args 取**真实**内容。
///
/// 为什么要有：每个工具手写 `summary_line`，**漏读一个字段就返回 `None`**——
/// `run_command` 漏 `script` 就是这样（本仓会话库里 112/165 次调用没有摘要，卡片上只剩前缀）。
/// 有兜底后，同类漏读最坏也只是少一点信息，而不是整行消失。
///
/// 产出的是真实参数（`path=src/lib.rs`），**不是** `tool: <name>` 那种占位文案——后者被
/// #1604 明令禁止下发（看着像真文案，消费方分不清「信号缺失」与「真实值」）。
pub(crate) fn generic_arg_line(args: &serde_json::Value) -> Option<String> {
    shell_slot_line(args)
        .or_else(|| value_slot_line(args))
        .or_else(|| generic_pair_line(args))
}

/// shell 槽裸出（一行命令不加 `command=` 前缀，与 `summarize_tool_call` 的既有文案一致）。
fn shell_slot_line(args: &serde_json::Value) -> Option<String> {
    SHELL_SLOT_KEYS
        .iter()
        .find_map(|key| slot_value_text(args.get(*key)))
}

/// 其余槽按 `key=value` 渲染；`key` 用槽里**实际命中**的那个（`root=…` 而不是 `path=…`）。
fn value_slot_line(args: &serde_json::Value) -> Option<String> {
    VALUE_SLOT_KEYS.iter().find_map(|keys| {
        keys.iter()
            .find_map(|key| slot_value_text(args.get(*key)).map(|v| format!("{key}={v}")))
    })
}

/// 未知参数（如 MCP 工具）：取前两组 `key=value`，让新工具也有可读的一行。
///
/// 走到这里说明 shell 槽与全部 value 槽都没有可展示的值（`generic_arg_line` 的前两步已把
/// 「任一槽命中」的情况带走），所以顺序只能是 `serde_json::Map` 的**字典序**。原实现还先按
/// 槽位键序扫一遍再回落，那段循环恒不命中（死代码），#1619 一并删掉——槽序仍只有
/// `SHELL_SLOT_KEYS` / `VALUE_SLOT_KEYS` 一处定义。
fn generic_pair_line(args: &serde_json::Value) -> Option<String> {
    let obj = args.as_object()?;
    let parts: Vec<String> = obj
        .iter()
        .filter_map(|(k, v)| slot_value_text(Some(v)).map(|t| format!("{k}={t}")))
        .take(2)
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// 单个参数值的展示文本：标量原样、数组摊平空格拼接、对象不展开（`None`）。
fn slot_value_text(v: Option<&serde_json::Value>) -> Option<String> {
    match v? {
        serde_json::Value::Null => None,
        serde_json::Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        serde_json::Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|item| slot_value_text(Some(item)))
                .collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        }
        serde_json::Value::Object(_) => None,
    }
}

// 各工具族的摘要实现（#1510 后清理：原为 6 个 `fragment_*.rs` 经 `include!` 拼进本模块的
// 同一作用域，属「假模块」——rust-analyzer 看不到边界、`tests` 名不能复用只能加前缀。
// 现改为真子模块，各自 `use super::{…}` 显式依赖 helper 与 trait。
// `specs/*.inc.rs` 用 `ts::summary_copy_file` / `ts::summary_move_file` 指定摘要函数。
pub(crate) use args_summary::{summary_copy_file, summary_move_file};

mod args_summary;
mod core;
mod file_ops;
mod gh_archive;
mod git_files_diff;
mod web_search;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// #1619：Query 槽排在 Path 槽之前——与 Client `tool_display` 的
    /// `VALUE_SLOTS = [Query, Path, Url, Ident]` 同序（`root=.` 几乎没有信息量）。
    #[test]
    fn generic_arg_line_prefers_query_slot_over_path_slot() {
        assert_eq!(
            generic_arg_line(&json!({ "pattern": "x", "root": "." })).as_deref(),
            Some("pattern=x")
        );
        assert_eq!(
            generic_arg_line(&json!({ "path": "src/lib.rs", "query": "/a/b" })).as_deref(),
            Some("query=/a/b")
        );
    }

    /// 组序 query → path → url → ident；shell 槽仍最先（且不带 `key=` 前缀）。
    #[test]
    fn generic_arg_line_slot_group_order() {
        assert_eq!(
            generic_arg_line(&json!({ "command": "ls", "pattern": "x" })).as_deref(),
            Some("ls")
        );
        assert_eq!(
            generic_arg_line(&json!({ "path": "src/lib.rs", "url": "https://example.test/x" }))
                .as_deref(),
            Some("path=src/lib.rs")
        );
        assert_eq!(
            generic_arg_line(&json!({ "url": "https://example.test/x", "id": "abc" })).as_deref(),
            Some("url=https://example.test/x")
        );
    }

    /// 组内按**键序**取第一个命中的键（`pattern` 先于 `query`）。
    #[test]
    fn generic_arg_line_first_key_wins_within_group() {
        assert_eq!(
            generic_arg_line(&json!({ "query": "q", "pattern": "p" })).as_deref(),
            Some("pattern=p")
        );
    }

    /// 没有可展示的参数时不出兜底行（`tool: <name>` 占位文案被 #1604 禁）。
    #[test]
    fn generic_arg_line_is_none_without_displayable_value() {
        assert!(generic_arg_line(&json!({})).is_none());
        assert!(generic_arg_line(&json!({ "pattern": "   ", "path": null })).is_none());
    }

    /// 槽全空时退回 `serde_json::Map` 的**字典序**前两组（槽序在别处已无第二份拷贝）。
    #[test]
    fn generic_arg_line_without_any_slot_uses_map_order_pairs() {
        assert_eq!(
            generic_arg_line(&json!({ "zeta": 1, "alpha": "a" })).as_deref(),
            Some("alpha=a zeta=1")
        );
        // 对象值不展开（`slot_value_text` 给 `None`），也不因为「槽键有值」而被算成命中。
        assert_eq!(
            generic_arg_line(&json!({ "path": {}, "beta": "b" })).as_deref(),
            Some("beta=b")
        );
    }
}
