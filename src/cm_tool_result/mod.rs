//! 统一工具执行结果：用于工作流等编排场景的结构化状态判断。
//!
//! ## 写入对话历史的 `role: tool` 信封（**恒开**；配置键 `tool_result_envelope_v1` / `CM_TOOL_RESULT_ENVELOPE_V1` 已移除，见 #1440）
//!
//! 顶层键 **`crabmate_tool`**，内含 `v`（**载荷版本**，当前为 **1**；与 SSE 整条控制面的 **`SseMessage.v`** 不同）、`name`、`summary`（与 SSE / `summarize_tool_call` 同源）、
//! `ok`、`exit_code`、`error_code`、`output`（工具原始返回正文，供模型阅读或再解析）。
//! 可选 **`structured_payload`**：机器可读的小对象；**`schema`** 见 **`docs/工具说明.md`**（**`run_command_exit_v1`**、**`subprocess_exit_v1`**、**`http_tool_response_v1`** 等），与正文并存；SSE **`tool_result.structured_preview`** 可与首行 **`crabmate_tool_output`** 合并下发。
//! SSE `tool_result` 对象另含 **`result_version`**，与 `crabmate_tool.v` 对齐，便于客户端区分「控制面版本」与「工具结果载荷版本」。
//! 可选扩展（见 [`ToolEnvelopeContext`]）：**`tool_call_id`**、**`execution_mode`**（`serial` / `parallel_readonly_batch`）、
//! **`parallel_batch_id`**（同批并行只读工具共享）、失败时的 **`failure_category`**（与 [`tool_error::ToolFailureCategory`] 蛇形字符串同源，由 **`error_code`** 推导）、**`retryable`**（与 `error_code` 配套的启发式，非保证）。
//! 经 [`maybe_compress_tool_message_content`] 截断时，会保留 **`output` 的首尾采样**（便于 grep/构建日志等仍见上下文），并写入
//! **`output_truncated`**、**`output_original_chars`**、**`output_kept_head_chars`**、**`output_kept_tail_chars`** 供模型与 UI 引用。
//!
//! 读路径请优先经 [`normalize::NormalizedToolEnvelope`]（[`normalize_tool_message_content`]），避免在展示层重复解析 `crabmate_tool` 字段。

pub(crate) mod error_text;
mod normalize;
mod output_header;
pub(crate) mod retry;
mod run_command;
pub(crate) mod status;
mod tool_error;

pub use normalize::{NormalizedToolEnvelope, ToolOutcomeFacts, normalize_tool_message_content};
#[allow(unused_imports)] // 保留既有 pub 再导出面；#1422 C1 之后 crate 内已无消费者
pub use output_header::prepend_crabmate_tool_output;
pub use output_header::{
    CrabmateToolOutputEnvelope, CrabmateToolOutputMeta, ListTreeOutputFields,
    PREVIEW_WORKSPACE_WRITE_DIFF, ReadDirOutputFields, ReadFileOutputFields,
    SearchInFilesOutputFields, WorkspaceWriteDiffFields, WorkspaceWriteDiffFile,
    prepend_crabmate_tool_output_with_ok, prepend_crabmate_tool_output_with_ok_and_error_code,
};
/// 三态判定只服务 crate 内的消费侧（`cm_memory`），**不**进 crates.io 承诺面：
/// `root public API list` 门禁只扫 `src/lib.rs` 顶格 `pub`，嵌套模块的 `pub` 它拦不住，
/// 所以这里显式收窄（#1401 P1 review）。
pub(crate) use status::{ToolStatus, tool_output_status};
#[allow(unused_imports)] // `pub use` 再导出供外部使用，本文件不直接引用
pub use tool_error::{ToolError, ToolFailureCategory, failure_category_for_error_code};

use std::borrow::Cow;

use serde_json::Value;

use crate::cm_names as tool_names;
use run_command::{
    exit_code_in_header_region, extract_streams, looks_like_failure, parse_exit_code,
    run_command_structured_payload, strip_leading_command_invocation_line,
};

#[derive(Debug, Clone)]
pub struct ToolResult {
    /// 工具调用是否成功（由退出码或错误语义推断）
    pub ok: bool,
    /// 若输出可解析出退出码，则填充该字段
    pub exit_code: Option<i32>,
    /// 原始输出（兼容现有前端/模型消费逻辑）
    pub message: String,
    /// 若可抽取，标准输出文本
    pub stdout: String,
    /// 若可抽取，标准错误文本
    pub stderr: String,
    /// 机器可读错误码（失败时填充）
    pub error_code: Option<String>,
}

/// 兼容旧字符串输出的解析结果（不复制整段 `message`）。
#[derive(Debug, Clone)]
pub struct ParsedToolOutput {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub error_code: Option<String>,
}

/// 首行是否为 `crabmate_tool_output` 结构化头。
fn is_tool_output_header(first: &str) -> bool {
    CrabmateToolOutputMeta::parse_line(first).is_some()
        || first.contains("\"kind\":\"crabmate_tool_output\"") // 非法 JSON 回退；合法头走 parse_line
}

/// 本仓自产工具的**部分失败区块行首**（`apply_patch` 的 `失败：`、`delete_files` 的
/// `删除失败（N 个）：`）。
///
/// 这类正文把「成功区块」和「失败区块」并列，失败信息既不在首行、也不带 `错误：` 前缀。
/// 它们是**固定格式而非用户措辞**（#1440 K8），所以只在这里逐行扫，不放进首行前缀表。
fn is_partial_failure_block_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with(error_text::PATCH_PARTIAL_FAILURE_PREFIX)
        || t.starts_with(error_text::PATCH_FAILED_PREFIX)
        || t.starts_with(error_text::DELETE_FAILED_PREFIX)
}

fn body_after_header_looks_like_failure(body: &str) -> bool {
    body.lines()
        .skip(1)
        .any(|l| looks_like_failure(l.trim()) || is_partial_failure_block_line(l))
}

/// 按 **header 契约** 判断，不维护工具名白名单：
/// 1. 头上显式 `ok` → 以它为准（生产端已知成败）；
/// 2. `preview=workspace_write_diff` → 写预览可与失败正文并存，扫 header **之后**的状态行（仅旧输出无 `ok` 时兜底）；
/// 3. 其余（`read_file` 等载荷头）错误路径不带该头，有头即成功，避免扫文件/命中正文。
fn structured_header_output_ok(header: &CrabmateToolOutputMeta, body: &str) -> bool {
    if let Some(ok) = header.ok {
        return ok;
    }
    if header.is_workspace_write_diff() {
        return !body_after_header_looks_like_failure(body);
    }
    true
}

/// 解析旧格式工具输出，仅返回状态与分流字段，避免复制完整 message。
pub fn parse_tool_output(tool_name: &str, output: &str) -> ParsedToolOutput {
    let body = strip_leading_command_invocation_line(output);
    let first = body.lines().next().unwrap_or("").trim();
    // 首行通常即 `退出码：N`；多行 `命令：` 回显会让首行落在参数正文上，故再扫头部区域。
    let exit_code = parse_exit_code(first).or_else(|| exit_code_in_header_region(output));
    let (stdout, stderr) = extract_streams(output);

    let header = CrabmateToolOutputMeta::parse_line(first);
    let ok = if let Some(header) = header.as_ref() {
        if header.ok.is_none() && !header.is_workspace_write_diff() {
            // ② 级：有头但没显式 `ok`，按「错误路径不带头」的隐式约定判成功。
            // 属于 #1401 #6 三步走要消灭的分支之一——先埋点统计命中率，归零后再补 `ok`。
            tracing::debug!(
                target: "crabmate::tool_result",
                tool = tool_name,
                "tool status from header without explicit ok"
            );
        }
        structured_header_output_ok(header, body)
    } else if is_tool_output_header(first) {
        !body_after_header_looks_like_failure(body)
    } else if let Some(code) = exit_code {
        code == 0
    } else {
        // ④ 级：无头、无退出码，纯靠首行前缀判定。
        //
        // **#1440 K8**：与 ②③ 及 `body` 扫描共用同一个 [`looks_like_failure`]
        // （只认 `error_text::KNOWN_ERROR_PREFIXES`）；不再有宽口径分支。
        tracing::debug!(
            target: "crabmate::tool_result",
            tool = tool_name,
            first_line = %crate::redact::preview_chars(first, 80),
            "tool status fell back to text heuristics (no header, no exit_code)"
        );
        !looks_like_failure(first)
    };
    // 生产者显式声明的 `error_code` 优先于正文启发式，避免精确码（如 `invalid_args`）
    // 在主 Agent / SSE 路径退化为 `{tool}_failed`。
    let error_code = if ok {
        None
    } else {
        header
            .as_ref()
            .and_then(|h| h.error_code.as_deref())
            .filter(|code| !code.is_empty())
            .map(str::to_string)
            .or_else(|| Some(classify_error_code(first, tool_name)))
    };

    ParsedToolOutput {
        ok,
        exit_code,
        stdout,
        stderr,
        error_code,
    }
}

impl ToolResult {
    /// 将既有“字符串工具输出”转换为结构化结果。
    pub fn from_output(tool_name: &str, output: String) -> Self {
        let parsed = parse_tool_output(tool_name, &output);
        Self::from_parsed(output, parsed)
    }

    /// 已由 [`parse_tool_output`] 解析过的输出（与 `tools::run_tool_result` 单次解析路径共用）。
    pub fn from_parsed(output: String, parsed: ParsedToolOutput) -> Self {
        Self {
            ok: parsed.ok,
            exit_code: parsed.exit_code,
            message: output,
            stdout: parsed.stdout,
            stderr: parsed.stderr,
            error_code: parsed.error_code,
        }
    }
}

/// 与 `error_code` 配套的**启发式**：是否值得由编排层自动重试（超时、工作流汇合类）；多数业务失败为 `false`。
/// 前端/模型仅作提示，**不**替代各工具的真实语义。
///
/// 口径本身在 [`retry::error_code_retry_scope`] 的单一表里；本函数只是历史名字的薄包装，
/// 免得本模块与 `cm_workflow::execute::retry` 各自维护一份白名单（#1401 P1）。
pub fn tool_error_retryable_heuristic(error_code: Option<&str>) -> bool {
    retry::tool_error_retryable(error_code)
}

/// 从正文首行提取**显式错误码标记**（形如 `错误[http_timeout]：…`），由网络类工具在错误文本中主动嵌入，
/// 供 `classify_error_code` 精确归类而非依赖关键词推断。仅接受小写字母、数字与下划线组成的码。
/// **该格式为服务端保留协议**：其他工具的错误正文请勿以 `错误[小写码]` 开头，以免被误提取。
fn extract_error_code_marker(first_line: &str) -> Option<String> {
    let rest = first_line.strip_prefix(error_text::ERROR_CODE_MARKER_PREFIX)?;
    let end = rest.find(']')?;
    let code = &rest[..end];
    if code.is_empty()
        || !code
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    Some(code.to_string())
}

/// 正文首行 → `error_code` 的反查（兜底路径；能从产生处带码的不要走这里）。
///
/// 所有字面量都换成 [`error_text`] 的常量：分类器按子串匹配，文案与常量分家的写法则
/// 会在改文案时静默退化成 `{tool}_failed`。
fn classify_error_code(first_line: &str, tool_name: &str) -> String {
    if let Some(code) = extract_error_code_marker(first_line) {
        return code;
    }
    if first_line.contains(error_text::REPEATED_SAME_COMMAND_PREFIX) {
        return "repeated_tool_failure_short_circuit".to_string();
    }
    if first_line.contains(error_text::REPEATED_FAILURE_FAMILY_PREFIX) {
        return "repeated_tool_family_failure_short_circuit".to_string();
    }
    // 两种入参文案（「参数解析错误」与「参数 JSON 无效:」）都归 `invalid_args`：
    // 只认前者会让 `parse_args_json` 的失败退化成 `{tool}_failed`。
    if first_line.contains(error_text::INVALID_ARGS_PREFIX)
        || first_line.contains(error_text::INVALID_ARGS_JSON_PREFIX)
    {
        return "invalid_args".to_string();
    }
    if first_line.contains(error_text::WRITE_PRECHECK_FAILED_PREFIX) {
        return "write_precheck_failed".to_string();
    }
    if first_line.contains(error_text::ARGS_SCHEMA_MISMATCH_PREFIX) {
        return "invalid_args".to_string();
    }
    if first_line.contains(error_text::COMMAND_NOT_ALLOWED_PREFIX) {
        return "command_not_allowed".to_string();
    }
    if first_line.contains(error_text::WORKSPACE_NOT_SET_PREFIX) {
        return "workspace_not_set".to_string();
    }
    if first_line.contains(error_text::TIMEOUT_MARKER) {
        return "timeout".to_string();
    }
    if first_line.starts_with(error_text::UNKNOWN_TOOL_PREFIX) {
        return "unknown_tool".to_string();
    }
    format!("{}_failed", tool_name)
}

/// 仅供 [`error_text`] 的回归测试：把上面那张反查表钉住。
#[cfg(test)]
pub(crate) fn classify_error_code_fixture(first_line: &str, tool_name: &str) -> String {
    classify_error_code(first_line, tool_name)
}

/// 供 **`crabmate_tool.structured_payload`** 与 SSE 合并路径使用：对已格式化命令输出生成稳定 JSON（**不含** stdout/stderr 全文）。
pub fn structured_payload_for_tool(tool_name: &str, raw_output: &str) -> Option<Value> {
    if tool_name == tool_names::RUN_COMMAND {
        return Some(run_command_structured_payload(raw_output));
    }
    if matches!(tool_name, tool_names::HTTP_FETCH | tool_names::HTTP_REQUEST) {
        return http_tool_response_v1_payload(tool_name, raw_output);
    }
    if tool_name.starts_with("cargo_") {
        return subprocess_exit_v1_payload(tool_name, raw_output);
    }
    None
}

/// `output_util::format_exited_command_output` 形状：`{title} (exit=N):` + 正文。
fn subprocess_exit_v1_payload(tool_name: &str, raw_output: &str) -> Option<Value> {
    let first = raw_output.lines().next()?.trim();
    let (title, exit_code) = parse_title_exit_prefix_line(first)?;
    let ok = exit_code == 0;
    Some(serde_json::json!({
        "kind": "crabmate_structured_payload",
        "tool": tool_name,
        "version": 1_u64,
        "schema": "subprocess_exit_v1",
        "title": title,
        "exit_code": exit_code,
        "ok": ok,
    }))
}

fn parse_title_exit_prefix_line(line: &str) -> Option<(String, i32)> {
    let idx = line.rfind(" (exit=")?;
    let after = &line[idx + " (exit=".len()..];
    let end_paren = after.find(')')?;
    let code = after[..end_paren].trim().parse::<i32>().ok()?;
    let rest = after[end_paren + 1..].trim_start();
    if !rest.starts_with(':') {
        return None;
    }
    let title = line[..idx].trim().to_string();
    Some((title, code))
}

/// `http_fetch` / `http_request` 失败正文前缀 / 中缀（命中则不生成结构化载荷）。
/// `错误[` 为网络工具显式错误码标记（如 `错误[http_timeout]`），须与旧 `错误：` 一并识别。
const HTTP_TOOL_FAILURE_PREFIXES: &[&str] = &[
    "错误：",
    "错误[",
    "请求失败:",
    "读取响应体失败:",
    "HTTP 客户端构建失败",
    "json_body 序列化失败",
];
const HTTP_TOOL_FAILURE_SUBSTRINGS: &[&str] = &["未匹配配置的 http_fetch_allowed_prefixes"];

/// `http_fetch` / `http_request` 成功响应正文：`method:` / `请求 URL:` / `状态:` 等（见 **`http_fetch.rs`**）。
fn http_tool_response_v1_payload(tool_name: &str, raw_output: &str) -> Option<Value> {
    if HTTP_TOOL_FAILURE_PREFIXES
        .iter()
        .any(|p| raw_output.starts_with(p))
        || HTTP_TOOL_FAILURE_SUBSTRINGS
            .iter()
            .any(|s| raw_output.contains(s))
    {
        return None;
    }
    let mut method = None::<String>;
    let mut request_url = None::<String>;
    let mut status_line = None::<String>;
    for line in raw_output.lines() {
        capture_http_v1_field(line.trim(), &mut method, &mut request_url, &mut status_line);
    }
    let status_text = status_line?;
    let status_code = status_text
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u16>().ok());
    let ok = status_code.is_some_and(|c| (200..300).contains(&c));
    let method = method?;
    let request_url = request_url?;
    Some(serde_json::json!({
        "kind": "crabmate_structured_payload",
        "tool": tool_name,
        "version": 1_u64,
        "schema": "http_tool_response_v1",
        "method": method,
        "request_url": request_url,
        "http_status": status_text,
        "http_status_code": status_code,
        "ok": ok,
    }))
}

/// 解析 `http_tool_response_v1` 头部的 `method:` / `请求 URL:` / `状态:` 行字段。
fn capture_http_v1_field(
    t: &str,
    method: &mut Option<String>,
    request_url: &mut Option<String>,
    status_line: &mut Option<String>,
) {
    if let Some(rest) = t.strip_prefix("method:") {
        *method = Some(rest.trim().to_string());
    } else if let Some(rest) = t.strip_prefix("请求 URL:") {
        *request_url = Some(rest.trim().to_string());
    } else if let Some(rest) = t.strip_prefix("状态:") {
        *status_line = Some(rest.trim().to_string());
    }
}

/// 写入 `crabmate_tool` 时的可选关联字段（与 SSE `tool_result` 对齐）。
#[derive(Debug, Clone, Copy)]
pub struct ToolEnvelopeContext<'a> {
    pub tool_call_id: &'a str,
    /// `serial` 或 `parallel_readonly_batch`
    pub execution_mode: &'a str,
    /// 仅 `parallel_readonly_batch` 时有值；同批内多工具共享同一 id。
    pub parallel_batch_id: Option<&'a str>,
}

/// 将工具结果编码为单行 JSON，写入 `Message.content`（`role: tool`），便于下游按字段聚合/统计。
/// `summary` 须与 SSE `ToolResultBody.summary` 及 `summarize_tool_call*` 一致。
/// `envelope_ctx` 为 `None` 时不写入关联字段（兼容旧测试与外部回放数据）。
pub fn encode_tool_message_envelope_v1(
    tool_name: &str,
    summary: String,
    parsed: &ParsedToolOutput,
    raw_output: &str,
    envelope_ctx: Option<&ToolEnvelopeContext<'_>>,
) -> String {
    let structured_payload = structured_payload_for_tool(tool_name, raw_output);
    NormalizedToolEnvelope::from_tool_run(
        tool_name,
        summary,
        parsed,
        raw_output,
        envelope_ctx,
        structured_payload,
    )
    .encode_to_message_line()
}

/// 从 `role: tool` 正文中取出用于 **JSON 再解析** 的载荷（如 `workflow_validate_result`）。
/// 非信封或解析失败时返回 trim 后的 `content` 借用。
pub fn tool_message_payload_for_inner_parse<'a>(content: &'a str) -> Cow<'a, str> {
    if let Some(env) = normalize_tool_message_content(content) {
        return Cow::Owned(env.output);
    }
    Cow::Borrowed(content.trim())
}

/// 从已写入对话历史的 `role: tool` `content` 判断工具是否**成功**（与信封 `ok` 或 `parse_tool_output` 一致）。
/// `tool_name_fallback` 在非信封正文时用于 `parse_tool_output` 的错误码归类。
#[cfg(test)]
pub fn tool_message_content_ok_for_model(content: &str, tool_name_fallback: &str) -> bool {
    if let Some(env) = normalize_tool_message_content(content) {
        return env.ok;
    }
    parse_tool_output(tool_name_fallback, content.trim()).ok
}

/// 为 `output` 字段生成首尾采样正文（Unicode 标量计数），`max_output_chars` 为**整个**替换后 `output` 字符串的字符上限。
fn tool_output_head_tail_sample(original: &str, max_output_chars: usize) -> (String, usize, usize) {
    let total = original.chars().count();
    debug_assert!(total > max_output_chars);
    // 分隔说明与尾注占用预算，避免采样后仍超 `tool_message_max_chars` 触发反复压缩
    const MARKER_OVERHEAD: usize = 160;
    let inner_budget = max_output_chars.saturating_sub(MARKER_OVERHEAD).max(16);
    let half = inner_budget / 2;
    let head_n = half.max(1).min(inner_budget.saturating_sub(1));
    let tail_n = inner_budget.saturating_sub(head_n).max(1);
    let head: String = original.chars().take(head_n).collect();
    let tail: String = original
        .chars()
        .rev()
        .take(tail_n)
        .collect::<Vec<char>>()
        .into_iter()
        .rev()
        .collect();
    let omitted = total.saturating_sub(head_n + tail_n);
    let body = format!(
        "{head}\n\n---\n…（省略约 {omitted} 字符）…\n---\n\n{tail}\n\n\
         [输出已采样：原文约 {total} 字符；仅首尾片段进入模型上下文，可按路径缩小范围或分页读取后重试。]",
    );
    (body, head_n, tail_n)
}

/// 对过长 `role: tool` 正文截断：若为 [`encode_tool_message_envelope_v1`] 形状，对 **`output`** 做**首尾采样**并写入
/// `output_truncated` / `output_original_chars` / `output_kept_*`；否则整段按前缀截断。
pub fn maybe_compress_tool_message_content(content: &str, max_chars: usize) -> Option<String> {
    let max_chars = max_chars.max(256);
    let total_chars = content.chars().count();
    if total_chars <= max_chars {
        return None;
    }
    if let Some(mut env) = normalize_tool_message_content(content) {
        let out_chars = env.output.chars().count();
        if out_chars > max_chars {
            let (sampled, head_n, tail_n) = tool_output_head_tail_sample(&env.output, max_chars);
            env.output = sampled;
            env.output_truncated = true;
            env.output_original_chars = Some(out_chars as u64);
            env.output_kept_head_chars = Some(head_n as u64);
            env.output_kept_tail_chars = Some(tail_n as u64);
            return Some(env.encode_to_message_line());
        }
        return None;
    }
    let truncated: String = content.chars().take(max_chars).collect();
    Some(format!(
        "{}\n\n[... 已截断，原始约 {} 字符，保留前 {} 字符 ...]",
        truncated, total_chars, max_chars
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn parse_ok_when_first_line_is_tool_output_header_with_failure_word() {
        // diff 预览内容行含「失败」字样时，结构化头（成功路径生成）应判定成功而非 modify_file_failed。
        let raw = r##"{"files":[{"path":"conf.py","unified_diff":"--- a/conf.py\n+++ b/conf.py\n-构建失败重试说明\n+新内容\n","truncated":false}],"kind":"crabmate_tool_output","preview":"workspace_write_diff","preview_truncated":false,"tool":"modify_file","version":1}
路径：conf.py
已按行替换（行 4-15，共删除 12 行，写入新内容 763 字节）"##;
        let parsed = parse_tool_output("modify_file", raw);
        assert!(parsed.ok);
        assert_eq!(parsed.error_code, None);
    }

    #[test]
    fn explicit_error_code_marker_parsed_and_classified() {
        // 网络工具错误正文首行 `错误[码]：` 显式标记：原样提取、数字码、向后兼容、非法格式拒绝、retryable。
        let code = |l: &str| {
            parse_tool_output("http_fetch", l)
                .error_code
                .map(|s| s.to_string())
        };
        assert_eq!(
            code("错误[http_timeout]：请求失败: timed out").as_deref(),
            Some("http_timeout")
        );
        assert_eq!(
            code("错误[http_network_error]：请求失败: dns").as_deref(),
            Some("http_network_error")
        );
        assert_eq!(
            code("错误[http_body_read_error]：读取响应体失败: io").as_deref(),
            Some("http_body_read_error")
        );
        assert_eq!(
            code("错误[http_5xx]：上游 5xx").as_deref(),
            Some("http_5xx")
        );
        assert_eq!(
            code("错误[timeout]：网络请求超时").as_deref(),
            Some("timeout")
        );
        // #1430：无结构化前缀的正文在 ④ 级不再判失败，故用带前缀的形态测 classify。
        assert_eq!(
            code("错误：请求失败: connect error").as_deref(),
            Some("http_fetch_failed")
        );
        assert_eq!(extract_error_code_marker("错误：未知错误"), None);
        assert_eq!(extract_error_code_marker("错误[Invalid]：…"), None);
        assert_eq!(extract_error_code_marker("错误[]：…"), None);
        assert_eq!(extract_error_code_marker("错误[a-b]：…"), None);
        assert!(tool_error_retryable_heuristic(Some("http_timeout")));
        assert!(tool_error_retryable_heuristic(Some("timeout")));
        assert!(!tool_error_retryable_heuristic(Some("http_network_error")));
        assert!(!tool_error_retryable_heuristic(Some(
            "web_search_api_error"
        )));
    }

    #[test]
    fn parse_ok_when_read_file_body_contains_failure_word() {
        // 文件短于 max_lines 时整段进入正文；内容含「失败」不得把成功读取标成 read_file_failed。
        let raw = r#"{"end_line_shown":3,"file_empty":false,"has_more":false,"kind":"crabmate_tool_output","line_count_returned":3,"path":"github_trending.py","start_line":1,"tool":"read_file","total_lines":null,"truncated_by_max_lines":false,"version":1}
文本编码: UTF-8
文件: github_trending.py
总行数: 未统计（大文件可避免 count_total_lines 以省时间）
本段行范围: 1-3（单次 max_lines=500）
已读到文件末尾（本段范围内无更多行）。

1|print("ok")
2|raise RuntimeError("请求失败")
3|# 超时重试"#;
        let parsed = parse_tool_output("read_file", raw);
        assert!(parsed.ok, "short successful read must stay ok");
        assert_eq!(parsed.error_code, None);
    }

    #[test]
    fn parse_ok_when_search_hit_line_contains_failure_word() {
        let raw = r#"{"files_visited":1,"kind":"crabmate_tool_output","match_count":1,"max_results":200,"pattern":"Error","root":".","tool":"search_in_files","truncated":false,"version":1}
搜索："Error"
范围：.
a.py:10: raise RuntimeError("请求失败")"#;
        let parsed = parse_tool_output("search_in_files", raw);
        assert!(parsed.ok);
        assert_eq!(parsed.error_code, None);
    }

    #[test]
    fn parse_ok_when_payload_header_even_if_tool_name_unknown() {
        // 不靠工具名白名单：无 write-diff preview 的载荷头，正文含「失败」仍为成功。
        let raw = r#"{"kind":"crabmate_tool_output","tool":"future_list","version":1}
条目：构建失败.log"#;
        let parsed = parse_tool_output("future_list", raw);
        assert!(parsed.ok);
        assert_eq!(parsed.error_code, None);
    }

    #[test]
    fn parse_respects_explicit_ok_on_header() {
        let fail = r#"{"kind":"crabmate_tool_output","ok":false,"tool":"read_file","version":1}
文件: a.txt"#;
        let parsed = parse_tool_output("read_file", fail);
        assert!(!parsed.ok);

        let ok_write = r##"{"kind":"crabmate_tool_output","ok":true,"preview":"workspace_write_diff","tool":"modify_file","version":1}
路径：a
错误：不应再扫正文"##;
        let parsed = parse_tool_output("modify_file", ok_write);
        assert!(parsed.ok);
    }

    #[test]
    fn parse_fails_when_header_body_has_reject_error_line() {
        // full overwrite 未带 confirm 的拒绝路径：header 后正文含「错误：…未写盘」。
        let raw = r##"{"files":[{"path":"conf.py","unified_diff":"--- a/conf.py\n+++ b/conf.py\n-旧\n+新\n","truncated":false}],"kind":"crabmate_tool_output","preview":"workspace_write_diff","preview_truncated":false,"tool":"modify_file","version":1}
路径：conf.py
错误：本次整文件覆盖将大幅缩短、删去大量行或清空非空文件。**未写盘**。"##;
        let parsed = parse_tool_output("modify_file", raw);
        assert!(!parsed.ok);
        assert_eq!(parsed.error_code.as_deref(), Some("modify_file_failed"));
    }

    #[test]
    fn parse_fails_when_header_body_has_patch_partial_failure() {
        // apply_patch 部分失败同样生成 header，正文带「失败：」行。
        let raw = r##"{"files":[{"path":"a.rs","unified_diff":"--- a/a.rs\n+++ b/a.rs\n+ok\n","truncated":false}],"kind":"crabmate_tool_output","preview":"workspace_write_diff","preview_truncated":false,"tool":"apply_patch","version":1}
补丁部分应用：
成功：
a.rs
失败：
b.rs"##;
        let parsed = parse_tool_output("apply_patch", raw);
        assert!(!parsed.ok);
    }

    #[test]
    fn tool_output_header_rejects_plain_error_first_line() {
        assert!(!is_tool_output_header("错误：未设置工作区"));
        assert!(!is_tool_output_header("执行失败：xxx"));
    }

    #[test]
    fn parse_exit_code_from_chinese_prefix() {
        let r =
            ToolResult::from_output("run_command", "退出码：0\n标准输出：\nhello\n".to_string());
        assert!(r.ok);
        assert_eq!(r.exit_code, Some(0));
        assert_eq!(r.stdout, "hello");
    }

    #[test]
    fn parse_skips_command_invocation_prefix() {
        let raw = "命令：pwd\n退出码：0\n标准输出：\n/\n";
        let r = ToolResult::from_output("run_command", raw.to_string());
        assert!(r.ok);
        assert_eq!(r.exit_code, Some(0));
        assert_eq!(r.stdout, "/");
    }

    #[test]
    fn parse_exit_code_from_exit_pattern() {
        let r = ToolResult::from_output("cargo_test", "cargo test (exit=1):\nfailed".to_string());
        assert!(!r.ok);
        assert_eq!(r.exit_code, Some(1));
        assert_eq!(r.error_code.as_deref(), Some("cargo_test_failed"));
    }

    #[test]
    fn classify_workspace_error_without_exit_code() {
        let r = ToolResult::from_output("run_command", "错误：未设置工作区".to_string());
        assert!(!r.ok);
        assert_eq!(r.exit_code, None);
        assert_eq!(r.error_code.as_deref(), Some("workspace_not_set"));
    }

    #[test]
    fn classify_repeated_tool_short_circuit_errors() {
        let r = ToolResult::from_output(
            "run_command",
            "错误：检测到同命令重复失败，已短路本次调用（error=run_command_failed）。".to_string(),
        );
        assert!(!r.ok);
        assert_eq!(
            r.error_code.as_deref(),
            Some("repeated_tool_failure_short_circuit")
        );

        let r = ToolResult::from_output(
            "run_command",
            "错误：检测到同类失败已发生（family=cargo_manifest_missing），已短路本次调用。"
                .to_string(),
        );
        assert_eq!(
            r.error_code.as_deref(),
            Some("repeated_tool_family_failure_short_circuit")
        );
    }

    #[test]
    fn tool_message_content_ok_reads_envelope_ok() {
        let raw = "错误：不允许的命令\n";
        let parsed = parse_tool_output("run_command", raw);
        let env = encode_tool_message_envelope_v1("run_command", "s".into(), &parsed, raw, None);
        assert!(!tool_message_content_ok_for_model(&env, "run_command"));
        let ok_raw = "退出码：0\n标准输出：\nhi\n";
        let ok_parsed = parse_tool_output("run_command", ok_raw);
        let ok_env =
            encode_tool_message_envelope_v1("run_command", "s".into(), &ok_parsed, ok_raw, None);
        assert!(tool_message_content_ok_for_model(&ok_env, "run_command"));
    }

    #[test]
    fn envelope_includes_structured_payload_subprocess_cargo() {
        let raw = "cargo check (exit=0):\n(check output)";
        let parsed = parse_tool_output("cargo_check", raw);
        let s = encode_tool_message_envelope_v1("cargo_check", "s".into(), &parsed, raw, None);
        let v: Value = serde_json::from_str(&s).unwrap();
        let sp = v["crabmate_tool"]["structured_payload"]
            .as_object()
            .expect("sp");
        assert_eq!(sp["schema"], "subprocess_exit_v1");
        assert_eq!(sp["exit_code"], 0);
        assert_eq!(sp["title"], "cargo check");
    }

    #[test]
    fn envelope_includes_structured_payload_http_fetch() {
        let raw = r#"method: GET
请求 URL: https://example.com/a
最终 URL: https://example.com/a
状态: 200 OK
Content-Type: text/plain

正文:
hi"#;
        let parsed = parse_tool_output("http_fetch", raw);
        let s = encode_tool_message_envelope_v1("http_fetch", "s".into(), &parsed, raw, None);
        let v: Value = serde_json::from_str(&s).unwrap();
        let sp = v["crabmate_tool"]["structured_payload"]
            .as_object()
            .expect("sp");
        assert_eq!(sp["schema"], "http_tool_response_v1");
        assert_eq!(sp["http_status_code"], 200);
        assert_eq!(sp["method"], "GET");
        assert_eq!(sp["request_url"], "https://example.com/a");
    }

    #[test]
    fn structured_payload_http_skips_prefix_errors() {
        let raw = "错误：当前 URL 未匹配配置的 http_fetch_allowed_prefixes";
        assert!(structured_payload_for_tool("http_fetch", raw).is_none());
    }

    #[test]
    fn structured_payload_http_skips_error_code_marker_prefix() {
        // 显式错误码标记同样命中失败前缀，不生成结构化载荷。
        assert!(
            structured_payload_for_tool("http_fetch", "错误[http_timeout]：请求失败: timed out")
                .is_none()
        );
        assert!(
            structured_payload_for_tool("http_request", "错误[http_network_error]：请求失败: dns")
                .is_none()
        );
    }

    #[test]
    fn envelope_includes_structured_payload_run_command() {
        let raw = "命令：echo hi\n退出码：0\n标准输出：\nhi\n";
        let parsed = parse_tool_output("run_command", raw);
        let s = encode_tool_message_envelope_v1("run_command", "s".into(), &parsed, raw, None);
        let v: Value = serde_json::from_str(&s).unwrap();
        let ct = v.get("crabmate_tool").unwrap();
        let sp = ct.get("structured_payload").expect("structured_payload");
        assert_eq!(sp["schema"], "run_command_exit_v1");
        assert_eq!(sp["exit_code"], 0);
        assert!(sp["stdout_nonempty"].as_bool() == Some(true));
    }

    #[test]
    fn envelope_roundtrip_and_inner_payload() {
        let raw = "退出码：0\n标准输出：\nhi\n";
        let parsed = parse_tool_output("run_command", raw);
        let s = encode_tool_message_envelope_v1("run_command", "true".into(), &parsed, raw, None);
        assert!(s.contains("crabmate_tool"));
        assert!(s.contains("\"summary\":\"true\""));
        let inner = tool_message_payload_for_inner_parse(&s);
        assert_eq!(inner.as_ref(), raw);
    }

    #[test]
    fn inner_parse_passes_through_plain_and_legacy_json() {
        let j = r#"{"report_type":"workflow_validate_result","spec":{"layer_count":2}}"#;
        assert_eq!(tool_message_payload_for_inner_parse(j).as_ref(), j);
        assert_eq!(
            tool_message_payload_for_inner_parse(" plain ").as_ref(),
            "plain"
        );
    }

    #[test]
    fn compress_envelope_truncates_output_only() {
        let long = "x".repeat(500);
        let parsed = parse_tool_output("x", &long);
        let env = encode_tool_message_envelope_v1("x", "s".into(), &parsed, &long, None);
        let out = maybe_compress_tool_message_content(&env, 100).expect("compress");
        assert!(out.len() < env.len());
        let inner = tool_message_payload_for_inner_parse(&out);
        assert!(
            inner.contains("输出已采样") || inner.contains("省略约"),
            "expected head/tail sample markers in {}",
            inner
        );
        let v: Value = serde_json::from_str(&out).expect("json");
        let ct = v
            .get("crabmate_tool")
            .and_then(|x| x.as_object())
            .expect("ct");
        assert_eq!(
            ct.get("output_truncated").and_then(|x| x.as_bool()),
            Some(true)
        );
        assert_eq!(
            ct.get("output_original_chars").and_then(|x| x.as_u64()),
            Some(500)
        );
    }

    #[test]
    fn envelope_includes_retryable_on_failure() {
        let raw = "错误：超时\n";
        let parsed = parse_tool_output("run_command", raw);
        let s = encode_tool_message_envelope_v1("run_command", "s".into(), &parsed, raw, None);
        let v: Value = serde_json::from_str(&s).unwrap();
        let ct = v.get("crabmate_tool").unwrap();
        assert_eq!(ct.get("retryable").and_then(|x| x.as_bool()), Some(true));
        assert_eq!(
            ct.get("failure_category").and_then(|x| x.as_str()),
            Some("timeout")
        );
    }

    #[test]
    fn envelope_includes_tool_call_id_and_batch() {
        let raw = "退出码：0\n";
        let parsed = parse_tool_output("read_file", raw);
        let ctx = ToolEnvelopeContext {
            tool_call_id: "call_abc",
            execution_mode: "parallel_readonly_batch",
            parallel_batch_id: Some("pb-1"),
        };
        let s = encode_tool_message_envelope_v1("read_file", "s".into(), &parsed, raw, Some(&ctx));
        let v: Value = serde_json::from_str(&s).unwrap();
        let ct = v.get("crabmate_tool").unwrap();
        assert_eq!(
            ct.get("tool_call_id").and_then(|x| x.as_str()),
            Some("call_abc")
        );
        assert_eq!(
            ct.get("execution_mode").and_then(|x| x.as_str()),
            Some("parallel_readonly_batch")
        );
        assert_eq!(
            ct.get("parallel_batch_id").and_then(|x| x.as_str()),
            Some("pb-1")
        );
    }
}

#[cfg(test)]
mod golden_envelope_tests {
    use std::fs;
    use std::path::PathBuf;

    use serde_json::Value;

    use super::normalize_tool_message_content;

    #[test]
    fn tool_result_envelope_golden_roundtrip() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let path = root.join("src/cm_tools/fixtures/tool_result_envelope_golden.jsonl");
        let raw =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        for (line_no, line) in raw.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let mut parts = t.splitn(2, '\t');
            let label = parts.next().unwrap_or("?");
            let expected_line = parts
                .next()
                .unwrap_or_else(|| panic!("line {}: missing tab-separated JSON", line_no + 1));
            let expected: Value = serde_json::from_str(expected_line).unwrap_or_else(|e| {
                panic!(
                    "line {} ({}): invalid expected JSON: {e}",
                    line_no + 1,
                    label
                )
            });
            let content = expected_line.to_string();
            let norm = normalize_tool_message_content(&content).unwrap_or_else(|| {
                panic!(
                    "line {} ({}): normalize_tool_message_content returned None",
                    line_no + 1,
                    label
                )
            });
            let round = norm.encode_to_message_line();
            let got: Value = serde_json::from_str(&round).unwrap_or_else(|e| {
                panic!(
                    "line {} ({}): round-trip JSON invalid: {e}",
                    line_no + 1,
                    label
                )
            });
            assert_eq!(
                got,
                expected,
                "line {} ({}): round-trip mismatch\nexpected: {}\n     got: {}",
                line_no + 1,
                label,
                expected_line,
                round
            );
        }
    }
}
