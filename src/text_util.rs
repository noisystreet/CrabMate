//! 与 UI/日志/提示词相关的短字符串工具（按 Unicode 标量值截断）。
//!
//! # 三份截断契约，名字即契约
//!
//! 都按**字符**（不是字节）裁、都不切半个 UTF-8，区别只在「省略号占不占额度」：
//!
//! | 函数 | 结果长度 | 超长时 |
//! |------|----------|--------|
//! | [`truncate_chars`] | ≤ `max` | 纯裁剪，**不**加提示 |
//! | [`truncate_chars_within`] | ≤ `max` | 补 `…`，**占**一个字符额度 |
//! | [`truncate_chars_with_ellipsis`] | `max + 1` | 补 `…`，**不占**额度 |
//!
//! 收敛前这三套语义以同名 `fn truncate_chars` 散在 6 个文件里：2 份逐字相同，其余在
//! `max == 0` 上各给各的答案（原样返回 / 空串 / 只剩一个 `…`）。光看签名辨不出拿到的是
//! 哪一种，故统一到这里，由**函数名**区分契约；`max == 0` 的分岔见 [`tests::zero_budget_differs_by_contract`]。

/// 取前 `max` 个字符，**不**加省略号（纯裁剪；`max == 0` 得空串）。
#[must_use]
pub fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// 结果（**含省略号**）不超过 `max` 个字符；`max == 0` 得空串。
///
/// 用在「预算是这么多」而不是「内容有多长」的场合：省略号要与正文争同一份额度，
/// 于是先给它留出 1 个字符。
#[must_use]
pub fn truncate_chars_within(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// 取前 `max` 个字符；若原文更长则在末尾加 `…`（用于错误摘要等）。
///
/// 省略号**不占** `max` 的额度，故结果最长 `max + 1` 个字符。
#[must_use]
pub fn truncate_chars_with_ellipsis(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    if t.len() < s.len() {
        format!("{t}…")
    } else {
        t
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// 递归扫 `dir` 下所有 `.rs`，收集行首的函数定义名（`(函数名, 文件名)`）。
    fn collect_fn_defs(dir: &Path, out: &mut Vec<(String, String)>) {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).expect("读目录") {
                let p = entry.expect("目录项").path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let file = p
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or_default()
                    .to_string();
                for name in defined_fn_names(&std::fs::read_to_string(&p).expect("读源文件")) {
                    out.push((name, file.clone()));
                }
            }
        }
    }

    /// 摘出源码里的函数定义名：**只看行首**，文档注释里提到 `fn x` 不算。
    fn defined_fn_names(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for line in text.lines() {
            let mut t = line.trim_start();
            if let Some(r) = t.strip_prefix("pub(crate) ") {
                t = r;
            } else if let Some(r) = t.strip_prefix("pub ") {
                t = r;
            }
            if let Some(r) = t.strip_prefix("async ") {
                t = r;
            }
            if let Some(rest) = t.strip_prefix("fn ") {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    out.push(name);
                }
            }
        }
        out
    }

    #[test]
    fn ellipsis_when_longer() {
        assert_eq!(truncate_chars_with_ellipsis("abcdef", 3), "abc…");
        assert_eq!(truncate_chars_with_ellipsis("ab", 3), "ab");
    }

    #[test]
    fn plain_cut_never_adds_ellipsis() {
        assert_eq!(truncate_chars("abcdef", 3), "abc");
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("abc", 0), "");
    }

    /// 省略号占一个字符额度：结果字符数**恰好** `<= max`，且不切坏多字节字符。
    #[test]
    fn within_keeps_budget_including_ellipsis() {
        let s = "äöü中文🙂abcdef";
        let cut = truncate_chars_within(s, 5);
        assert_eq!(cut.chars().count(), 5, "{cut}");
        assert!(cut.ends_with('…'), "{cut}");
        assert_eq!(truncate_chars_within("abc", 5), "abc");
        assert_eq!(truncate_chars_within("abc", 1), "…");
        assert_eq!(truncate_chars_within("abc", 0), "");
    }

    /// `max == 0` 上的分岔是**故意**保留的三份契约，钉住以免再被「顺手统一」。
    #[test]
    fn zero_budget_differs_by_contract() {
        assert_eq!(truncate_chars("abc", 0), "");
        assert_eq!(truncate_chars_within("abc", 0), "");
        assert_eq!(truncate_chars_with_ellipsis("abc", 0), "…");
    }

    /// 共享辅助**只许有一处定义**——这是这轮收敛的护栏。
    ///
    /// 上一轮之所以能散成 6 份同名 `truncate_chars`，靠的正是「没有东西在看」：后来两份在
    /// `max == 0` 上分岔了也没人发现。谁再顺手抄个本地副本，这里就红。
    #[test]
    fn shared_helpers_are_defined_in_one_place_only() {
        // (函数名, 唯一允许它出现的文件名)
        const CANONICAL: [(&str, &str); 5] = [
            ("truncate_chars", "text_util.rs"),
            ("truncate_chars_within", "text_util.rs"),
            ("truncate_chars_with_ellipsis", "text_util.rs"),
            ("loopback_http_client", "test_support.rs"),
            ("ctx_at", "testing.rs"),
        ];
        let root = crate::test_fixtures::repo_root().join("src");
        let mut defs: Vec<(String, String)> = Vec::new();
        collect_fn_defs(&root, &mut defs);
        for (name, home) in CANONICAL {
            let mut homes: Vec<String> = Vec::new();
            for (n, f) in &defs {
                if n == name {
                    homes.push(f.clone());
                }
            }
            // 正主不见了 → 守卫会静默空转，也算失败。
            assert!(
                homes.iter().any(|f| f.as_str() == home),
                "{name} 在 {home} 里找不到定义：{homes:?}"
            );
            assert!(
                homes.iter().all(|f| f.as_str() == home),
                "{name} 只许在 {home} 定义，却另有副本：{homes:?}"
            );
        }
    }
}
