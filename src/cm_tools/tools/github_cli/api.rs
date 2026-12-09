//! `gh api` 子命令实现（与 `run_command` 封装分离以降低 `mod.rs` 体量）。

use super::common::GhCtx;
use crate::cm_tool_result::ToolError;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value as JsonValue;

use super::{attach_json_if_exit_zero, gh_allowed, validate_api_path, validate_extra_args};
use crate::cm_tools::tools::output_util;
use crate::cm_tools::tools::parse_args_json;

const TRUNCATE_LINES: usize = 500;

fn validate_gh_api_json(v: &JsonValue) -> Result<(), ToolError> {
    let path = match v.get("path").and_then(|x| x.as_str()) {
        Some(p) => p.trim(),
        None => return Err(ToolError::invalid_args("错误：缺少 path".to_string())),
    };
    validate_api_path(path)?;
    let method = gh_api_method(v);
    if !matches!(
        method.as_str(),
        "GET" | "HEAD" | "POST" | "PATCH" | "PUT" | "DELETE"
    ) {
        return Err(ToolError::invalid_args(
            "错误：method 须为 GET、HEAD、POST、PATCH、PUT 或 DELETE".to_string(),
        ));
    }
    validate_gh_api_body(
        v.get("body").and_then(|x| x.as_str()).map(str::trim),
        &method,
    )?;
    gh_api_query_pairs(v)?;
    if let Some(arr) = v.get("extra_args").and_then(|x| x.as_array()) {
        let extra: Vec<String> = arr
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        validate_extra_args(&extra)?;
        reject_reserved_gh_api_extra(&extra)?;
    }
    Ok(())
}

/// 校验 `gh api` 的 body：GET 不允许 body，非空 body 须为合法 JSON。
fn validate_gh_api_body(body: Option<&str>, method: &str) -> Result<(), ToolError> {
    let Some(b) = body else {
        return Ok(());
    };
    if !b.is_empty() && method == "GET" {
        return Err(ToolError::invalid_args(
            "错误：GET 请求不应带 body".to_string(),
        ));
    }
    if !b.is_empty() && serde_json::from_str::<JsonValue>(b).is_err() {
        return Err(ToolError::invalid_args(
            "错误：body 须为合法 JSON 字符串".to_string(),
        ));
    }
    Ok(())
}

fn gh_api_method(v: &JsonValue) -> String {
    v.get("method")
        .and_then(|x| x.as_str())
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase()
}

fn gh_api_extra_args(v: &JsonValue) -> Vec<String> {
    v.get("extra_args")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// 将 `query` 对象解析为有序 `(key, value)` 对，供 [`build_gh_api_argv`] 拼进 endpoint URL 的 query string。
///
/// `query` 缺失或为 `null` 返回空；非对象报错。键须非空且仅 `字母数字 + - _ .`；
/// 值须为字符串/数字/布尔，且不得含 `\0` / `\n` / `\r`。
fn gh_api_query_pairs(v: &JsonValue) -> Result<Vec<(String, String)>, ToolError> {
    let Some(q) = v.get("query") else {
        return Ok(Vec::new());
    };
    if q.is_null() {
        return Ok(Vec::new());
    }
    let obj = q.as_object().ok_or_else(|| {
        ToolError::invalid_args("错误：query 须为对象（如 {\"state\":\"open\"}）".to_string())
    })?;
    let mut out = Vec::with_capacity(obj.len());
    for (k, val) in obj {
        let key = k.trim();
        if key.is_empty() {
            return Err(ToolError::invalid_args(
                "错误：query 键不能为空".to_string(),
            ));
        }
        if !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        {
            return Err(ToolError::invalid_args(format!(
                "错误：query 键 {key:?} 仅允许字母数字与 - _ ."
            )));
        }
        out.push((key.to_string(), query_scalar_to_string(key, val)?));
    }
    Ok(out)
}

/// `query` 值转为字符串：仅接受字符串/数字/布尔；拒绝换行与空字符。
fn query_scalar_to_string(key: &str, val: &JsonValue) -> Result<String, ToolError> {
    let s = match val {
        JsonValue::String(s) => s.clone(),
        JsonValue::Number(n) => n.to_string(),
        JsonValue::Bool(b) => b.to_string(),
        _ => {
            return Err(ToolError::invalid_args(format!(
                "错误：query 值 {key:?} 须为字符串、数字或布尔"
            )));
        }
    };
    if s.contains('\0') || s.contains('\n') || s.contains('\r') {
        return Err(ToolError::invalid_args(format!(
            "错误：query 值 {key:?} 不得含换行或空字符"
        )));
    }
    Ok(s)
}

/// 构造 `gh api` 之后的 argv。
///
/// **始终**显式传 `--method`：`gh` 见到 `-f`/`-F` 时会默认改用 POST，
/// 只有显式传 `--method GET` 才能保证 GET 不被翻转。
///
/// `query` 由本函数 percent-encode 后拼进 endpoint URL（[`append_query_string`]），**不再**用 `-f`：
/// `gh api` 对 `-f` 的落点取决于有没有 `--input`——无 body 的写请求里它会变成**请求体字段**、
/// 并把数字/布尔字符串化；只有 URL 里的 query 在每个方法上同义（#1593）。
///
/// **`body_nonempty` 时必须追加 `--input -`**：`gh api` 只在见到 `--input` 时才读 stdin，
/// 少了这个 flag，调用方写进 stdin 的 body 会被静默丢弃、请求以空体发出（#1591）。
fn build_gh_api_argv(
    method: &str,
    path: &str,
    body_nonempty: bool,
    query: &[(String, String)],
    extra: &[String],
) -> Vec<String> {
    // 固定最多 5 项：`--method` + 方法名 + endpoint，带 body 时再补 `--input -`。
    let mut argv = Vec::with_capacity(5 + extra.len());
    argv.push("--method".to_string());
    argv.push(method.to_string());
    argv.push(append_query_string(path, query));
    if body_nonempty {
        argv.push("--input".to_string());
        argv.push("-".to_string());
    }
    argv.extend(extra.iter().cloned());
    argv
}

/// 把 `(key, value)` 对拼成 `path?k=v&k2=v2`；`query` 为空时原样返回 `path`。
fn append_query_string(path: &str, query: &[(String, String)]) -> String {
    if query.is_empty() {
        return path.to_string();
    }
    let mut out = String::with_capacity(path.len() + 1 + query.len() * 16);
    out.push_str(path);
    out.push('?');
    for (i, (k, v)) in query.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        out.push_str(&percent_encode_query_component(k));
        out.push('=');
        out.push_str(&percent_encode_query_component(v));
    }
    out
}

/// RFC 3986 percent-encode：只保留 unreserved（`A-Za-z0-9-_.~`），其余按 UTF-8 逐字节 `%XX`。
///
/// 自己实现而不引新依赖：值里的 `&` / `=` / `#` / `+` / 空格必须编码，否则会改写 query 结构。
fn percent_encode_query_component(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

/// 拦掉会改写本工具契约的 `gh api` flag。
///
/// `-f` / `-F` 的落点取决于有没有 `--input`（见 [`build_gh_api_argv`]），放进来等于把 #1593 的
/// 语义漂移重新打开；`--input` 会让 `gh` 去读 argv 指向的文件、并与本工具写 stdin 的 body 打架；
/// `--method` **与它的短形式 `-X`** 会盖掉上面已校验过的 `method`。只作用于 `gh_api`——`gh_pr`
/// 等没有这套约束。
///
/// 只拦「改写本工具契约」这一族；`-H` / `--hostname` 等请求面旗标仍放行（见 PR 的非目标）。
fn reject_reserved_gh_api_extra(extra: &[String]) -> Result<(), ToolError> {
    const RESERVED: [&str; 7] = [
        "-f",
        "-F",
        "-X",
        "--field",
        "--raw-field",
        "--input",
        "--method",
    ];
    for a in extra {
        if let Some(hit) = RESERVED.iter().find(|r| a.trim().starts_with(**r)) {
            return Err(ToolError::invalid_args(format!(
                "错误：extra_args 不得含 {hit:?}（query 请用 query 对象、body 请用 body、方法请用 method）"
            )));
        }
    }
    Ok(())
}

/// 渲染 `gh api` 的输出；**非零退出即失败**（`gh_api_failed`）。
///
/// 这条路径不经 `run_gh_vec`（body 要经 stdin 传入），所以退出码判定在这里补：
/// 以前非零退出只留一个「退出码：N」正文，靠 `parse_tool_output` 的 `parse_exit_code`
/// 兜底。
fn format_gh_api_process_output(
    out: std::process::Output,
    max_output_len: usize,
) -> Result<String, ToolError> {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let code = out.status.code().unwrap_or(-1);

    let mut result = format!("退出码：{code}\n");
    if !stdout.is_empty() {
        result.push_str("标准输出：\n");
        result.push_str(stdout.as_ref());
        if !stdout.ends_with('\n') {
            result.push('\n');
        }
    }
    if !stderr.is_empty() {
        result.push_str("标准错误：\n");
        result.push_str(stderr.as_ref());
        if !stderr.ends_with('\n') {
            result.push('\n');
        }
    }
    if stdout.is_empty() && stderr.is_empty() && out.status.success() {
        result.push_str("(无输出)");
    }

    let truncated = output_util::truncate_output_lines(&result, max_output_len, TRUNCATE_LINES);
    let body = attach_json_if_exit_zero(truncated, stdout.as_ref());
    if code == 0 {
        return Ok(body);
    }
    Err(ToolError::external_code("gh_api_failed", body))
}

/// `gh api`（受限 path + 方法；可选 JSON body 经 stdin 传入）
pub fn gh_api_try(args_json: &str, ctx: &GhCtx<'_>) -> Result<String, ToolError> {
    gh_allowed(ctx.allowed_commands)?;
    let v = parse_args_json(args_json).map_err(ToolError::invalid_args)?;
    validate_gh_api_json(&v)?;
    let path = v.get("path").and_then(|x| x.as_str()).expect("validated");
    let method = gh_api_method(&v);
    let body = v.get("body").and_then(|x| x.as_str()).map(str::trim);
    let body_nonempty = body.is_some_and(|b| !b.is_empty());
    let query = gh_api_query_pairs(&v).unwrap_or_default();
    let extra = gh_api_extra_args(&v);
    let argv = build_gh_api_argv(&method, path, body_nonempty, &query, &extra);

    let mut cmd = Command::new("gh");
    crate::cm_tools::github_token::apply_gh_token_env(&mut cmd);
    cmd.arg("api");
    cmd.args(&argv);
    cmd.current_dir(ctx.working_dir);
    if body_nonempty {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let base = format!("错误：无法启动 gh：{e}");
            return Err(ToolError::external_code(
                "command_not_found",
                output_util::append_notfound_install_hint(base, &e, "gh"),
            ));
        }
    };
    if body_nonempty {
        let b = body.unwrap_or("");
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b.as_bytes());
        }
    }
    let out = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => {
            return Err(ToolError::external_code(
                "gh_api_failed",
                format!("错误：等待 gh 结束失败：{e}"),
            ));
        }
    };
    format_gh_api_process_output(out, ctx.max_output_len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn build_argv_always_passes_method_even_for_get() {
        let argv = build_gh_api_argv("GET", "repos/o/r/issues", false, &[], &[]);
        assert_eq!(argv, vec!["--method", "GET", "repos/o/r/issues"]);
    }

    /// #1591：`gh api` 只在见到 `--input` 时才读 stdin，带 body 必须自己补 `--input -`。
    #[test]
    fn build_argv_passes_input_dash_when_body_present() {
        let argv = build_gh_api_argv("POST", "markdown", true, &[], &[]);
        assert_eq!(argv, vec!["--method", "POST", "markdown", "--input", "-"]);
    }

    #[test]
    fn build_argv_omits_input_dash_without_body() {
        let argv = build_gh_api_argv("POST", "markdown", false, &[], &[]);
        assert_eq!(argv, vec!["--method", "POST", "markdown"]);
    }

    /// #1593：query 一律进 URL，`-f` 不再承担 query 职责（它的落点取决于有没有 `--input`）。
    #[test]
    fn build_argv_puts_query_in_url_before_extra() {
        let query = vec![("state".to_string(), "open".to_string())];
        let extra = vec!["--paginate".to_string()];
        let argv = build_gh_api_argv("GET", "repos/o/r/issues", false, &query, &extra);
        assert_eq!(
            argv,
            vec![
                "--method",
                "GET",
                "repos/o/r/issues?state=open",
                "--paginate",
            ]
        );
    }

    /// 写方法 + 无 body：这条分支以前会把 `-f` 落成请求体字段。
    #[test]
    fn build_argv_puts_query_in_url_for_write_without_body() {
        let query = vec![("force".to_string(), "true".to_string())];
        let argv = build_gh_api_argv("DELETE", "repos/o/r/git/refs/heads/x", false, &query, &[]);
        assert_eq!(
            argv,
            vec![
                "--method",
                "DELETE",
                "repos/o/r/git/refs/heads/x?force=true"
            ]
        );
        assert!(!argv.iter().any(|a| a == "-f" || a == "-F"), "{argv:?}");
    }

    #[test]
    fn append_query_string_percent_encodes_values() {
        let query = vec![
            ("q".to_string(), "a b&c=d#e+f".to_string()),
            ("note".to_string(), "中文".to_string()),
        ];
        assert_eq!(
            append_query_string("search/issues", &query),
            "search/issues?q=a%20b%26c%3Dd%23e%2Bf&note=%E4%B8%AD%E6%96%87"
        );
    }

    #[test]
    fn append_query_string_keeps_unreserved_and_handles_empty() {
        assert_eq!(append_query_string("repos/o/r", &[]), "repos/o/r");
        let query = vec![("k".to_string(), "Az09-_.~".to_string())];
        assert_eq!(append_query_string("p", &query), "p?k=Az09-_.~");
    }

    #[test]
    fn extra_args_rejects_flags_that_rewrite_gh_api_contract() {
        for bad in [
            vec!["-f".to_string(), "x=1".to_string()],
            vec!["-Fx=1".to_string()],
            vec!["--field=x".to_string()],
            vec!["--raw-field".to_string()],
            vec!["--input".to_string(), "-".to_string()],
            vec!["--method".to_string(), "POST".to_string()],
            // `-X` 是 `--method` 的短形式，只拦长形式等于没拦。
            vec!["-X".to_string(), "DELETE".to_string()],
            vec!["-XDELETE".to_string()],
        ] {
            assert!(reject_reserved_gh_api_extra(&bad).is_err(), "{bad:?}");
        }
        assert!(reject_reserved_gh_api_extra(&["--paginate".to_string()]).is_ok());
    }

    /// 拒绝表必须接在 [`validate_gh_api_json`] 上——只测函数本身等于没测接线。
    #[test]
    fn validate_json_rejects_reserved_extra_args() {
        for extra in [
            json!(["-f", "x=1"]),
            json!(["-F", "x=@notes.txt"]),
            json!(["-X", "POST"]),
            json!(["--method", "POST"]),
            json!(["--input", "-"]),
        ] {
            let v = json!({"path": "repos/o/r", "extra_args": extra});
            assert!(validate_gh_api_json(&v).is_err(), "{v}");
        }
        let ok = json!({"path": "repos/o/r", "extra_args": ["--paginate"]});
        assert!(validate_gh_api_json(&ok).is_ok(), "{ok}");
    }

    #[test]
    fn query_pairs_accepts_scalars() {
        let v = json!({"query": {"state": "open", "per_page": 50, "all": true}});
        let mut pairs = gh_api_query_pairs(&v).unwrap();
        pairs.sort();
        assert_eq!(
            pairs,
            vec![
                ("all".to_string(), "true".to_string()),
                ("per_page".to_string(), "50".to_string()),
                ("state".to_string(), "open".to_string()),
            ]
        );
    }

    #[test]
    fn query_pairs_missing_or_null_is_empty() {
        assert!(gh_api_query_pairs(&json!({})).unwrap().is_empty());
        assert!(
            gh_api_query_pairs(&json!({"query": null}))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn query_pairs_rejects_non_object_and_bad_key() {
        assert!(gh_api_query_pairs(&json!({"query": ["a=b"]})).is_err());
        assert!(gh_api_query_pairs(&json!({"query": {"a b": "x"}})).is_err());
        assert!(gh_api_query_pairs(&json!({"query": {"": "x"}})).is_err());
    }

    #[test]
    fn query_pairs_rejects_non_scalar_and_control_chars() {
        assert!(gh_api_query_pairs(&json!({"query": {"a": {"b": 1}}})).is_err());
        assert!(gh_api_query_pairs(&json!({"query": {"a": "x\ny"}})).is_err());
    }
}
