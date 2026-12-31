//! 出站前把 **`@` / `file:///`** 栅格图按 `read_file` 工作区策略读盘，打成 `image_url`。
//!
//! 两个入口：用户消息（[`attach_workspace_image_refs`]）**就地**追加 part；工具输出
//! （[`tool_output_image_parts`]）交给调用方插到 tool 块**之后**的合成 `user` 消息
//! （`tool` 角色 `content` 只收文本，就地塞会被严格网关拒收）。
//!
//! 同一次请求里同一路径只内联一次（`seen`）：历史每轮都重发，不设这道闸就会把同一张图
//! 反复 base64 进上下文。跨回合的「只保留最近 N 张」仍未实现（见 #1683 Q5）。

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use crate::cm_llm::outbound_images::{
    FLATTEN_PLACEHOLDER, InlineFail, bytes_to_data_url, omit_note,
};
use crate::cm_tools::tools::resolve_for_read_open;
use crate::cm_types::{Message, MessageContent};
use crate::context::user_message_file_refs::{
    collect_ordered_rel_paths_lenient, is_workspace_chat_image_rel,
};

pub(super) fn attach_workspace_image_refs(
    msg: &mut Message,
    allow_vision: bool,
    workspace_root: Option<&Path>,
    budget: &mut u64,
    seen: &mut HashSet<String>,
) {
    if msg.role != "user" {
        return;
    }
    let rels = workspace_image_rels_in_message(msg);
    if rels.is_empty() {
        return;
    }
    if !allow_vision {
        // 已有 `image_url` 时由 flatten 写一次说明，避免与 `@` 图重复。
        if !message_has_image_url_parts(msg) {
            append_text_note(msg, FLATTEN_PLACEHOLDER);
        }
        return;
    }
    let Some(root) = workspace_root else {
        append_text_note(msg, "（未设置工作区，已省略工作区图片引用。）");
        return;
    };
    let extra = inline_image_rels(root, rels, budget, seen);
    append_content_parts(msg, extra);
}

/// 工具（`role: "tool"`）输出里引用的工作区图片 → 交由**另起一条 `user` 消息**承载的图片 part。
///
/// 为什么不能就地塞进 tool 消息：OpenAI 兼容协议里 `tool` 角色的 `content` 只接受文本（或文本 part），
/// 带 `image_url` 会被严格网关直接拒收。因此由 [`super::outbound_images`] 在这一整块 tool 消息**之后**
/// 插入一条合成的 `user` 消息（纯出站，不落盘、不进会话历史）。
///
/// 返回空 Vec 表示「没有可附的图」，调用方**不**应插入任何消息：
/// 非视觉网关（占位文案是给用户发言写的，套在工具输出上会说假话，且原文本里的 `@路径` 仍在，
/// 模型可自行 `read_file`）、未设工作区、或全部读盘失败（原 tool 文本里本就有路径）。
pub(super) fn tool_output_image_parts(
    msg: &Message,
    allow_vision: bool,
    workspace_root: Option<&Path>,
    budget: &mut u64,
    seen: &mut HashSet<String>,
) -> Vec<serde_json::Value> {
    if msg.role != "tool" || !allow_vision {
        return Vec::new();
    }
    let rels = workspace_image_rels_in_message(msg);
    if rels.is_empty() {
        return Vec::new();
    }
    let Some(root) = workspace_root else {
        return Vec::new();
    };
    let parts = inline_image_rels(root, rels, budget, seen);
    if !parts.iter().any(is_image_url_part) {
        return Vec::new();
    }
    parts
}

/// 工作区相对路径 → 出站 part（读盘成功给 `image_url`，失败给 `omit_note` 文本）。
///
/// `seen` 是**本次请求**已内联过的路径集合：命中即跳过（原文本里的 `@路径` 仍在，图已在上文）。
fn inline_image_rels(
    root: &Path,
    rels: Vec<String>,
    budget: &mut u64,
    seen: &mut HashSet<String>,
) -> Vec<serde_json::Value> {
    rels.into_iter()
        .filter(|rel| seen.insert(rel.clone()))
        .map(
            |rel| match read_workspace_image_data_url(root, &rel, budget) {
                Ok(data_url) => serde_json::json!({
                    "type": "image_url",
                    "image_url": {"url": data_url}
                }),
                Err(fail) => serde_json::json!({
                    "type": "text",
                    "text": omit_note(fail, &format!("@{rel}"))
                }),
            },
        )
        .collect()
}

fn is_image_url_part(part: &serde_json::Value) -> bool {
    part.get("type").and_then(|v| v.as_str()) == Some("image_url")
}

fn message_has_image_url_parts(msg: &Message) -> bool {
    let Some(MessageContent::Parts(parts)) = msg.content.as_ref() else {
        return false;
    };
    parts.iter().any(is_image_url_part)
}

fn workspace_image_rels_in_message(msg: &Message) -> Vec<String> {
    let mut texts = Vec::new();
    match msg.content.as_ref() {
        Some(MessageContent::Text(t)) => texts.push(t.as_str()),
        Some(MessageContent::Parts(parts)) => {
            for p in parts {
                if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                    texts.push(t);
                }
            }
        }
        None => {}
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for t in texts {
        for rel in collect_ordered_rel_paths_lenient(t) {
            if is_workspace_chat_image_rel(&rel) && seen.insert(rel.clone()) {
                out.push(rel);
            }
        }
    }
    out
}

fn read_workspace_image_data_url(
    root: &Path,
    rel: &str,
    budget: &mut u64,
) -> Result<String, InlineFail> {
    let opened = resolve_for_read_open(root, rel).map_err(|_| InlineFail::Read)?;
    if !opened.metadata.is_file() {
        return Err(InlineFail::Read);
    }
    let len = opened.metadata.len();
    if len == 0 {
        return Err(InlineFail::Empty);
    }
    if len > *budget {
        return Err(InlineFail::TooLarge);
    }
    let mut file = opened.file;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|_| InlineFail::Read)?;
    if bytes.len() as u64 != len {
        return Err(InlineFail::Read);
    }
    bytes_to_data_url(&bytes, budget)
}

fn append_text_note(msg: &mut Message, note: &str) {
    append_content_parts(msg, vec![serde_json::json!({"type": "text", "text": note})]);
}

fn append_content_parts(msg: &mut Message, extra: Vec<serde_json::Value>) {
    if extra.is_empty() {
        return;
    }
    match msg.content.take() {
        Some(MessageContent::Parts(mut parts)) => {
            parts.extend(extra);
            msg.content = Some(MessageContent::Parts(parts));
        }
        Some(MessageContent::Text(t)) => {
            let mut parts = Vec::new();
            if !t.trim().is_empty() {
                parts.push(serde_json::json!({"type": "text", "text": t}));
            }
            parts.extend(extra);
            if parts.is_empty() {
                msg.content = Some(MessageContent::Text(FLATTEN_PLACEHOLDER.to_string()));
            } else {
                msg.content = Some(MessageContent::Parts(parts));
            }
        }
        None => {
            msg.content = Some(MessageContent::Parts(extra));
        }
    }
}
