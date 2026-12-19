//! 助手消息合并与「本轮用户后」UI 分隔线插入。

use crate::cm_types::{Message, is_chat_ui_separator, message_content_as_str};

pub fn push_assistant_merging_trailing_empty_placeholder(
    messages: &mut Vec<Message>,
    msg: Message,
) {
    if msg.role != "assistant" {
        messages.push(msg);
        return;
    }
    if let Some(last) = messages.last_mut()
        && last.role == "assistant"
        && last.tool_calls.is_none()
        && message_content_as_str(&last.content)
            .map(|s| s.trim())
            .unwrap_or("")
            .is_empty()
    {
        *last = msg;
        return;
    }
    messages.push(msg);
}

/// 在「最后一个真实 user」之后插入本轮 UI 分隔线（已有则不动）。
///
/// 返回**插入位置**（`None` = 未插入）。调用方要靠它维护「本轮新增起点」边界：插在历史中间
/// （续跑等「最后真实 user 不在尾部」的 seed）会把边界之后的消息整体后移一位，插在尾部不会。
pub fn insert_separator_after_last_user_for_turn(messages: &mut Vec<Message>) -> Option<usize> {
    let user_idx = messages
        .iter()
        .rposition(|m| m.role == "user" && !crate::cm_types::is_server_injected_user_message(m))?;
    if messages.get(user_idx + 1).is_some_and(is_chat_ui_separator) {
        return None;
    }
    let sep = Message::chat_ui_separator(true);
    match messages.get(user_idx + 1) {
        Some(m) if m.role == "assistant" => {
            messages.insert(user_idx + 1, sep);
            Some(user_idx + 1)
        }
        _ => {
            messages.push(sep);
            Some(messages.len().saturating_sub(1))
        }
    }
}
