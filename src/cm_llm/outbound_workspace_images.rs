//! 出站前把 **`@` / `file:///`** 栅格图按 `read_file` 工作区策略读盘，打成 `image_url`。
//!
//! 两个入口：用户消息（[`attach_workspace_image_refs`]）**就地**追加 part；工具输出
//! （[`tool_output_image_parts`]）交给调用方插到 tool 块**之后**的合成 `user` 消息
//! （`tool` 角色 `content` 只收文本，就地塞会被严格网关拒收）。
//!
//! 同一次请求里同一路径只内联一次（`seen`）：历史每轮都重发，不设这道闸就会把同一张图
//! 反复 base64 进上下文。跨回合的「只保留最近 N 张」在 [`super::outbound_images`] 的
//! `MAX_INLINE_IMAGES_PER_REQUEST` / `history_image_cutoff` 里（`#1683` Q5）：更旧的图改由
//! `drop_images` 走占位文本，这里只负责「给不给图」。

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use crate::cm_llm::outbound_images::{
    FLATTEN_PLACEHOLDER, InlineFail, TOOL_FLATTEN_PLACEHOLDER, bytes_to_data_url,
    history_omit_note, omit_note,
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
    drop_images: bool,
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
    if drop_images {
        // 历史图片降级（`#1683` Q5）：不读盘、不占预算、**不进 `seen`**（后文还有同一路径的新引用时
        // 仍要能内联），只留带路径的占位文本。
        let notes = rels.iter().map(|rel| history_omit_part(rel)).collect();
        append_content_parts(msg, notes);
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
/// 非视觉网关（改用 [`TOOL_FLATTEN_PLACEHOLDER`] **就地**附一条工具口径的说明 —— 不套用户发言那
/// 句「用户发送了图片」）、未设工作区、历史图降级（`drop_images`，占位文本就地附在本条 tool 消息里
/// —— 那条合成 `user` 消息的提示语说的是「附图」，这里并没有图）、或全部读盘失败。
pub(super) fn tool_output_image_parts(
    msg: &mut Message,
    allow_vision: bool,
    workspace_root: Option<&Path>,
    budget: &mut u64,
    seen: &mut HashSet<String>,
    drop_images: bool,
) -> Vec<serde_json::Value> {
    if msg.role != "tool" {
        return Vec::new();
    }
    let rels = workspace_image_rels_in_message(msg);
    if rels.is_empty() {
        return Vec::new();
    }
    if !allow_vision {
        // `#1683` 验收第 1 条：非视觉网关下要有「说明且不报错」。原文本里的 `@路径` 仍在
        // （模型可自行 `read_file`），这里补一句它看不见图的实话。
        append_content_parts(
            msg,
            vec![serde_json::json!({"type": "text", "text": TOOL_FLATTEN_PLACEHOLDER})],
        );
        return Vec::new();
    }
    if drop_images {
        // 历史图片降级（`#1683` Q5）：同 user 路径 —— 不读盘 / 不占预算 / 不进 `seen`。
        let notes = rels.iter().map(|rel| history_omit_part(rel)).collect();
        append_content_parts(msg, notes);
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

/// 「只保留最近 N 张」时降级的那张图的占位 part（文本，带 `@路径` 便于回查）。
fn history_omit_part(rel: &str) -> serde_json::Value {
    serde_json::json!({"type": "text", "text": history_omit_note(&format!("@{rel}"))})
}

/// 一条消息里会变成 `image_url` 的**图片键**：文本里的 `@` / `file://` 栅格图引用 + 已有的
/// `image_url` part（取其 `url`）。
///
/// 文本引用只对 **`user` / `tool`** 角色算 —— 别的角色（`assistant` 等）的 `@路径` 根本不会被内联
/// （`attach_workspace_image_refs` / `tool_output_image_parts` 都按角色早退），把它们算进 N 会误伤真的图。
///
/// 键用于「只保留最近 N 张」的**跨消息去重**计数（`#1683` Q5）：`seen` 只让同一路径内联一次，
/// 所以「N 张」说的是**不同**的图 —— 同一张图在多条消息里反复提到只算一张。
pub(super) fn image_keys_in_message(msg: &Message) -> Vec<String> {
    let mut keys = Vec::new();
    if msg.role == "user" || msg.role == "tool" {
        keys.extend(workspace_image_rels_in_message(msg));
    }
    if let Some(MessageContent::Parts(parts)) = msg.content.as_ref() {
        for p in parts.iter().filter(|p| is_image_url_part(p)) {
            if let Some(url) = p
                .get("image_url")
                .and_then(|v| v.get("url"))
                .and_then(|v| v.as_str())
            {
                keys.push(url.trim().to_string());
            }
        }
    }
    keys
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
