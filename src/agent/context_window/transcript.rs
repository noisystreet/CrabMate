//! 摘要请求的 **transcript** 渲染与超长截断（`context_summary_transcript_max_chars`）。
//!
//! 截断**保尾**（越靠后的内容越贴近当前决策），并按「完整交互组边界 → 整条消息边界 →
//! 按字符取尾」三层递降，见 [`truncate_transcript_keep_tail`]。取舍理由见 issue `#1686` 的决策 D1。
//!
//! 独立成模块：这条规则本身有语义（不是单纯的行数搬家），而 `context_window.rs` 受
//! 「单文件 ≤ 920 行」棘轮约束。

use crate::types::{
    Message, is_message_excluded_from_llm_context_except_memory, message_content_as_str,
};

/// 连最近一个交互组都放不下、退到按字符取尾时的提示（这时给不出省略条数）。
const TRANSCRIPT_TRUNCATION_MARKER_CHARS: &str = "[... 摘要输入过长，已省略更早的内容 ...]\n";
/// 截断提示的宽度预留（提示正文 ≈30 字符，余量吸收省略条数的位数变化）。
const TRANSCRIPT_TRUNCATION_MARKER_RESERVE: usize = 64;

/// 省略 `omitted` 条消息时的前缀提示行。
fn omitted_prefix(omitted: usize) -> String {
    format!("[... 摘要输入过长，已省略更早的 {omitted} 条消息 ...]\n")
}

fn format_message_for_transcript(m: &Message) -> String {
    let role = m.role.as_str();
    let body = if m.role == "assistant"
        && m.reasoning_content
            .as_deref()
            .is_some_and(|r| !r.trim().is_empty())
    {
        let r = m.reasoning_content.as_deref().unwrap_or("").trim();
        match message_content_as_str(&m.content)
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(c) => format!("[reasoning]\n{r}\n\n[answer]\n{c}"),
            None => format!("[reasoning]\n{r}"),
        }
    } else if let Some(c) = message_content_as_str(&m.content) {
        c.to_string()
    } else if let Some(ref tcs) = m.tool_calls {
        let args: Vec<String> = tcs
            .iter()
            .map(|tc| format!("{}({})", tc.function.name, tc.function.arguments))
            .collect();
        format!("[tool_calls] {}", args.join(", "))
    } else {
        String::new()
    };
    format!("{role}: {body}\n")
}

/// 中间段（`messages[1..len - tail]`）的 transcript，超 `cap` 时**保尾**截断。
///
/// 返回 `None` 表示没有中间段可摘要（消息太少）。空正文由调用方判空后跳过。
pub(super) fn build_transcript_middle(
    messages: &[Message],
    tail: usize,
    cap: usize,
) -> Option<String> {
    if messages.len() <= 1 + tail + 1 {
        return None;
    }
    let end = messages.len() - tail;
    let middle = &messages[1..end];
    // 逐条渲染再决定取舍：截断要按**完整消息 / 交互组**取整，不能对拼好的大字符串切字符。
    let rendered: Vec<Option<String>> = middle
        .iter()
        .map(|message| {
            (!is_message_excluded_from_llm_context_except_memory(message))
                .then(|| format_message_for_transcript(message))
        })
        .collect();
    let suffix_chars = transcript_suffix_chars(&rendered);
    if suffix_chars[0] <= cap {
        return Some(rendered.into_iter().flatten().collect());
    }
    Some(truncate_transcript_keep_tail(
        middle,
        &rendered,
        &suffix_chars,
        cap,
    ))
}

/// 每条渲染文本的字符数后缀和：`v[i]` 是 `rendered[i..]` 的字符总数，`v[len] == 0`。
fn transcript_suffix_chars(rendered: &[Option<String>]) -> Vec<usize> {
    let mut suffix = vec![0usize; rendered.len().saturating_add(1)];
    for (index, text) in rendered.iter().enumerate().rev() {
        let chars = text.as_deref().map_or(0, |t| t.chars().count());
        suffix[index] = suffix[index + 1].saturating_add(chars);
    }
    suffix
}

/// 第一层：「保尾」截断的起点取**完整交互组**边界（候选 = 组起点 + `0`），取最早放得下的那个
/// （即舍弃得最少）。`None` = 连最后一个交互组都放不下。
///
/// 为什么保尾：transcript 按时间递增排列，越靠后越贴近当前决策；与 `tool` 正文降级同取向
/// （那边也是头尾采样，不丢尾部）。候选取组起点是为了不把半截工具链喂给摘要模型。
fn transcript_tail_start(
    middle: &[Message],
    suffix_chars: &[usize],
    budget: usize,
) -> Option<usize> {
    let mut starts: Vec<usize> = crate::agent::message_pipeline::conversation_turn_groups(middle)
        .iter()
        .map(|group| group.start)
        .collect();
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    starts
        .into_iter()
        .find(|&start| suffix_chars.get(start).is_some_and(|n| *n <= budget))
}

/// 第二层：退到**整条消息**边界。`suffix_chars` 单调不增，故从 `0` 起找第一个放得下的下标
/// 就是覆盖最多消息的那个；范围排除末尾（`空尾` 恒成立），否则会产出空 transcript。
fn message_tail_start(suffix_chars: &[usize], budget: usize) -> Option<usize> {
    (0..suffix_chars.len().saturating_sub(1)).find(|&start| suffix_chars[start] <= budget)
}

/// 第三层：连最后一条消息都放不下时，按**字符**取尾部（此时对不齐任何边界，但仍保住最新原文）。
fn char_tail_transcript(rendered: &[Option<String>], budget: usize) -> String {
    let joined: String = rendered.iter().flatten().map(String::as_str).collect();
    let skip = joined.chars().count().saturating_sub(budget);
    let mut out = String::from(TRANSCRIPT_TRUNCATION_MARKER_CHARS);
    out.extend(joined.chars().skip(skip));
    out
}

/// 超上限时保留**离当前最近**的一段，前缀加一行省略说明。
///
/// 三层递降：完整交互组边界（首选，保 ReAct 单位可读）→ 整条消息边界（至少保住 `role:` 头）
/// → 按字符取尾。旧实现是「保头 + 切字符」，等于把最新那段整块丢掉。
fn truncate_transcript_keep_tail(
    middle: &[Message],
    rendered: &[Option<String>],
    suffix_chars: &[usize],
    cap: usize,
) -> String {
    let budget = cap.saturating_sub(TRANSCRIPT_TRUNCATION_MARKER_RESERVE);
    if let Some(start) = transcript_tail_start(middle, suffix_chars, budget)
        .or_else(|| message_tail_start(suffix_chars, budget))
    {
        // 只数**真正渲染进 transcript** 的条数：被排除的旁注（UI 分隔 / 时间线 / artifact）
        // 本来就不展示，算不上「省略」。
        let omitted = rendered[..start].iter().flatten().count();
        let mut out = omitted_prefix(omitted);
        out.extend(rendered[start..].iter().flatten().map(String::as_str));
        return out;
    }
    char_tail_transcript(rendered, budget)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造 `groups` 个「user + assistant」完整交互组（每条正文 200 字符），外加一条 `system`。
    fn transcript_fixture(groups: usize) -> Vec<Message> {
        let mut messages = vec![Message::system_only("s")];
        for i in 0..groups {
            messages.push(Message::user_only(format!(
                "OLDER_USER_{i}: {}",
                "x".repeat(200)
            )));
            messages.push(Message::assistant_only(format!(
                "OLDER_ASSISTANT_{i}: {}",
                "y".repeat(200)
            )));
        }
        messages
    }

    /// 中间段为空（消息太少）时不产出 transcript。
    #[test]
    fn transcript_needs_a_middle() {
        let messages = vec![Message::system_only("s"), Message::user_only("u")];
        assert!(build_transcript_middle(&messages, 0, 100_000).is_none());
    }

    /// #1686 P0-1（决策 D1）第一层：transcript 超 `cap` 时**保尾**——离当前最近的交互组进摘要输入，
    /// 更早的整组被省略，且截断点落在完整交互组边界（不出现半截工具链）。
    #[test]
    fn transcript_overflow_keeps_recent_groups() {
        let messages = transcript_fixture(6);
        // tail=2（末组）⇒ middle = 前 5 组；cap=600 只放得下最后 1 组（每组 ≈450 字符）。
        let cap = 600;
        let transcript =
            build_transcript_middle(&messages, 2, cap).expect("消息足够多时应产出 transcript");

        assert!(
            transcript.contains("OLDER_USER_4") && transcript.contains("OLDER_ASSISTANT_4"),
            "最近的交互组必须留在 transcript 内：{transcript}"
        );
        assert!(
            !transcript.contains("OLDER_USER_3") && !transcript.contains("OLDER_USER_0"),
            "更早的交互组应被整组省略：{transcript}"
        );
        assert!(
            transcript.chars().count() <= cap,
            "截断后不得超过 cap：{} vs {cap}",
            transcript.chars().count()
        );
        // 逐条渲染 ⇒ 起点对齐组边界：省略提示之后的第一行必须是 `user:`（组起点），不是 `assistant:`。
        let first_kept = transcript.lines().nth(1).unwrap_or("");
        assert!(
            first_kept.starts_with("user: "),
            "截断点应对齐完整交互组：{first_kept}"
        );
        assert!(
            transcript.starts_with("[... 摘要输入过长，已省略更早的 8 条消息 ...]\n"),
            "省略提示应在前缀并给出条数：{transcript}"
        );
    }

    /// 第二层：整组放不下但**最后一条消息**放得下 ⇒ 退到整条消息边界（保住 `role:` 头，不切字符）。
    #[test]
    fn transcript_overflow_falls_back_to_whole_message() {
        let messages = transcript_fixture(6);
        // 预算 300 字符：一个交互组 ≈450 放不下，最后一条 assistant ≈231 放得下。
        let cap = 364; // ⇒ budget = cap - 64 = 300
        let transcript =
            build_transcript_middle(&messages, 2, cap).expect("消息足够多时应产出 transcript");

        assert!(
            transcript.contains("OLDER_ASSISTANT_4"),
            "最后一条消息应完整保留：{transcript}"
        );
        assert!(
            !transcript.contains("OLDER_USER_4"),
            "同组的 user 放不下时，应从整条消息边界开始（不切半截）：{transcript}"
        );
        assert!(
            transcript.starts_with("[... 摘要输入过长，已省略更早的 9 条消息 ...]\n"),
            "省略条数按被丢掉的整条消息算：{transcript}"
        );
        assert!(
            transcript.chars().count() <= cap,
            "截断后不得超过 cap：{} vs {cap}",
            transcript.chars().count()
        );
    }

    /// 第三层：连最后一条消息都放不下时按字符取尾部，仍然保住**最新**原文。
    #[test]
    fn transcript_overflow_falls_back_to_char_tail() {
        let messages = transcript_fixture(6);
        let cap = 200; // < 单条消息（≈231 字符）
        let transcript =
            build_transcript_middle(&messages, 2, cap).expect("消息足够多时应产出 transcript");

        assert!(
            transcript.starts_with(TRANSCRIPT_TRUNCATION_MARKER_CHARS),
            "兜底路径应使用无条数的省略提示：{transcript}"
        );
        assert!(
            transcript.chars().count() <= cap,
            "兜底路径同样不得超过 cap：{} vs {cap}",
            transcript.chars().count()
        );
        // 尾部保住的必须是新内容（旧实现保头，这里会是 OLDER_USER_0 的开头）。
        assert!(
            transcript.trim_end().ends_with(&"y".repeat(32)),
            "应保留最近一条消息的尾部原文：{transcript}"
        );
        assert!(
            !transcript.contains("OLDER_USER_0"),
            "最旧的消息不得出现在保尾的 transcript 里：{transcript}"
        );
    }
}
