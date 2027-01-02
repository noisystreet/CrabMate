//! 出站 `chat/completions`：按厂商目录改写 `image_url` 内容块。
//!
//! 会话仍保存 **`/uploads/<文件名>`** 与工作区 **`@路径`**。真正 HTTP 前：文本网关压成纯文本；视觉网关读盘打成 **`data:`** URL。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::cm_llm::outbound_workspace_images::{
    attach_workspace_image_refs, image_keys_in_message, tool_output_image_parts,
};
use crate::cm_llm::vendor_catalog::resolved_vendor_caps;
use crate::cm_types::{Message, MessageContent};

const MAX_INLINE_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
/// 一次请求里最多内联多少张图 —— **只保留最近 N 张**，更旧的历史图降级成占位文本（`#1683` Q5）。
///
/// 为什么要有这道闸：历史每轮重发，`seen` 只挡「同一次请求里同一路径重复」，跨回合的旧截图会每轮
/// 重新 base64 一遍 —— 屏幕 / MCP 截图这类一次回合好几张的工具开起来，token 与成本跟轮数线性涨。
/// `0` = 关掉这道闸（全部内联，只剩 [`MAX_INLINE_IMAGE_BYTES`] 的字节预算）。
///
/// 最新那条消息里的图**不计入 N**（用户刚发的 / 工具刚出的都照给），否则一条带 5 张图的消息在
/// `N = 3` 下会被整条丢光。N 是常量而不是配置键：要按部署调，先看有没有第二个场景需要它。
const MAX_INLINE_IMAGES_PER_REQUEST: usize = 4;
pub(super) const FLATTEN_PLACEHOLDER: &str = "（用户发送了图片，但当前模型不支持视觉输入。）";
/// 非视觉网关下**工具输出**里的图片：用工具自己的措辞（`FLATTEN_PLACEHOLDER` 说的是「用户发送了图片」，
/// 套在工具输出上是假话）。就地附在本条 tool 消息里，不插合成 `user` 消息（`#1683` 验收第 1 条）。
pub(super) const TOOL_FLATTEN_PLACEHOLDER: &str = "（工具输出了图片，但当前模型不支持视觉输入。）";

/// 合成 `user` 图片消息的提示语（告诉模型：图来自上面的工具输出，不是用户新发言）。
pub(super) const TOOL_IMAGE_USER_NOTE: &str =
    "（系统自动附图：上面工具输出中引用的工作区图片，非用户发言。）";

/// 按 **`image_url_content_parts`** 改写 `messages`（就地）。应在请求 JSON 序列化之前、日志预览之后调用，避免把 base64 打进日志。
///
/// **工具输出的图片**（`role: "tool"` 正文里的 `@路径` 栅格图）在这里会**插入一条合成的 `user` 消息**承载：
/// OpenAI 兼容协议的 `tool` 角色 `content` 只接受文本，带 `image_url` 会被严格网关拒收；
/// 插入点还要落在一整块连续 tool 消息之后，否则会打乱 assistant `tool_calls` ↔ tool 的位次。
/// 这条消息纯出站，不落盘、不进会话历史。
pub fn rewrite_messages_for_vendor(
    messages: &mut Vec<Message>,
    model: &str,
    api_base: &str,
    uploads_dir: Option<&Path>,
    workspace_root: Option<&Path>,
) {
    let allow = resolved_vendor_caps(model, api_base).image_url_content_parts;
    let mut budget = MAX_INLINE_IMAGE_BYTES;
    // 本次请求已内联过的图片路径：历史每轮重发，同图重复内联只是白烧上下文。
    let mut inlined: HashSet<String> = HashSet::new();
    let mut pending_tool_images: Vec<serde_json::Value> = Vec::new();
    // 「只保留最近 N 张」：cutoff 是**原数组**里的下标，插入合成消息后要按 `inserted` 校正。
    let cutoff = history_image_cutoff(messages, MAX_INLINE_IMAGES_PER_REQUEST);
    let mut inserted = 0usize;
    let mut i = 0;
    while i < messages.len() {
        let is_tool = messages[i].role == "tool";
        let drop_images = i.saturating_sub(inserted) < cutoff;
        let msg = &mut messages[i];
        if is_tool {
            pending_tool_images.extend(tool_output_image_parts(
                msg,
                allow,
                workspace_root,
                &mut budget,
                &mut inlined,
                drop_images,
            ));
        } else {
            attach_workspace_image_refs(
                msg,
                allow,
                workspace_root,
                &mut budget,
                &mut inlined,
                drop_images,
            );
        }
        rewrite_one_message(msg, allow, uploads_dir, &mut budget, drop_images);

        let next_is_tool = messages.get(i + 1).is_some_and(|m| m.role == "tool");
        if !pending_tool_images.is_empty() && !next_is_tool {
            let parts = std::mem::take(&mut pending_tool_images);
            messages.insert(i + 1, tool_image_user_message(parts));
            inserted += 1;
            i += 1; // 跳过刚插入的合成消息，别对它再跑一遍改写
        }
        i += 1;
    }
}

/// 「只保留最近 N 张」（`#1683` Q5）：从最新一条往回数**不同的**图片键
/// （[`image_keys_in_message`]），返回**原数组**的消息下标 `cutoff` —— `< cutoff` 的消息里的图一律
/// 降级成占位文本。
///
/// - 按**不同图去重**计数：`seen` 只让同一路径内联一次，所以「N 张」说的是不同的图；同一张图在多条
///   消息里反复提到只算一张（否则会把本来免费的图误判成越界）；
/// - 最新那条**有图**的消息不计入 N（用户刚发的 / 工具刚出的都照给；否则一条带多张图的消息在
///   `N = 3` 下会被整条丢光）；
/// - 再往前的按**消息**粒度截断：一条消息只要越界就整条降级（不在一段话里挑三拣四）；
/// - `keep == 0` ⇒ 不截断。
fn history_image_cutoff(messages: &[Message], keep: usize) -> usize {
    if keep == 0 {
        return 0;
    }
    let mut counted: HashSet<String> = HashSet::new();
    for i in (0..messages.len()).rev() {
        let fresh: Vec<String> = image_keys_in_message(&messages[i])
            .into_iter()
            .filter(|k| !counted.contains(k))
            .collect();
        if fresh.is_empty() {
            continue;
        }
        // `counted` 空 = 这是最新那条**有图**的消息：它的图不计入 N。
        if !counted.is_empty() && counted.len() + fresh.len() > keep {
            return i + 1;
        }
        counted.extend(fresh);
    }
    0
}

/// 历史图片降级占位（`#1683` Q5）：这张图不再内联，只留一句带路径的说明。
pub(super) fn history_omit_note(shown: &str) -> String {
    format!("（历史图片已省略：只保留最近 {MAX_INLINE_IMAGES_PER_REQUEST} 张，此图见 {shown}）")
}

fn tool_image_user_message(image_parts: Vec<serde_json::Value>) -> Message {
    let mut parts = Vec::with_capacity(image_parts.len() + 1);
    parts.push(serde_json::json!({"type": "text", "text": TOOL_IMAGE_USER_NOTE}));
    parts.extend(image_parts);
    Message {
        role: "user".to_string(),
        content: Some(MessageContent::Parts(parts)),
        reasoning_content: None,
        reasoning_details: None,
        tool_calls: None,
        name: None,
        tool_call_id: None,
    }
}

fn rewrite_one_message(
    msg: &mut Message,
    allow: bool,
    uploads_dir: Option<&Path>,
    budget: &mut u64,
    drop_images: bool,
) {
    let Some(MessageContent::Parts(parts)) = msg.content.as_mut() else {
        return;
    };
    if allow {
        *parts = inline_image_parts(std::mem::take(parts), uploads_dir, budget, drop_images);
        collapse_single_text_part(msg);
    } else {
        flatten_image_parts(msg);
    }
}

fn collapse_single_text_part(msg: &mut Message) {
    let Some(MessageContent::Parts(parts)) = &msg.content else {
        return;
    };
    if parts.len() != 1 {
        return;
    }
    let Some(obj) = parts[0].as_object() else {
        return;
    };
    let is_text = obj.get("type").and_then(|v| v.as_str()) == Some("text");
    if !is_text {
        return;
    }
    let Some(text) = obj.get("text").and_then(|v| v.as_str()) else {
        return;
    };
    msg.content = Some(MessageContent::Text(text.to_string()));
}

fn flatten_image_parts(msg: &mut Message) {
    let Some(MessageContent::Parts(parts)) = &msg.content else {
        return;
    };
    let mut texts = Vec::new();
    let mut dropped_image = false;
    for part in parts {
        let Some(obj) = part.as_object() else {
            continue;
        };
        let typ = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if typ == "text" {
            if let Some(t) = obj.get("text").and_then(|v| v.as_str())
                && !t.trim().is_empty()
            {
                texts.push(t.to_string());
            }
        } else if typ == "image_url" {
            dropped_image = true;
        }
    }
    let mut body = texts.join("\n");
    if dropped_image && body.trim().is_empty() {
        body = FLATTEN_PLACEHOLDER.to_string();
    } else if dropped_image {
        body.push('\n');
        body.push_str(FLATTEN_PLACEHOLDER);
    }
    msg.content = Some(MessageContent::Text(body));
}

fn inline_image_parts(
    parts: Vec<serde_json::Value>,
    uploads_dir: Option<&Path>,
    budget: &mut u64,
    drop_images: bool,
) -> Vec<serde_json::Value> {
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        match rewrite_image_url_part(&part, uploads_dir, budget, drop_images) {
            ImagePartOutcome::Keep(v) => out.push(v),
            ImagePartOutcome::SkipNote(note) => {
                out.push(serde_json::json!({"type": "text", "text": note}));
            }
        }
    }
    out
}

enum ImagePartOutcome {
    Keep(serde_json::Value),
    SkipNote(String),
}

fn rewrite_image_url_part(
    part: &serde_json::Value,
    uploads_dir: Option<&Path>,
    budget: &mut u64,
    drop_images: bool,
) -> ImagePartOutcome {
    let Some(obj) = part.as_object() else {
        return ImagePartOutcome::Keep(part.clone());
    };
    if obj.get("type").and_then(|v| v.as_str()) != Some("image_url") {
        return ImagePartOutcome::Keep(part.clone());
    }
    let Some(url) = obj
        .get("image_url")
        .and_then(|v| v.get("url"))
        .and_then(|v| v.as_str())
    else {
        return ImagePartOutcome::Keep(part.clone());
    };
    let url = url.trim();
    if url.starts_with("data:") || looks_like_http_url(url) {
        return ImagePartOutcome::Keep(part.clone());
    }
    if drop_images {
        // 历史图片降级（`#1683` Q5）：不读盘、不占预算，只留带路径的占位。
        return ImagePartOutcome::SkipNote(history_omit_note(url));
    }
    let Some(name) = uploads_file_name(url) else {
        return ImagePartOutcome::SkipNote(omit_note(InlineFail::BadPath, url));
    };
    let shown = format!("/uploads/{name}");
    let Some(dir) = uploads_dir else {
        return ImagePartOutcome::SkipNote(omit_note(InlineFail::NoDir, &shown));
    };
    match read_upload_as_data_url(dir, &name, budget) {
        Ok(data_url) => {
            let mut cloned = part.clone();
            if let Some(img) = cloned.get_mut("image_url").and_then(|v| v.as_object_mut()) {
                img.insert("url".into(), serde_json::Value::String(data_url));
            }
            ImagePartOutcome::Keep(cloned)
        }
        Err(fail) => ImagePartOutcome::SkipNote(omit_note(fail, &shown)),
    }
}

#[derive(Clone, Copy)]
pub(super) enum InlineFail {
    BadPath,
    NoDir,
    Read,
    Empty,
    TooLarge,
    NotImage,
}

pub(super) fn omit_note(fail: InlineFail, shown: &str) -> String {
    let why = match fail {
        InlineFail::TooLarge => "附图超过出站大小上限",
        InlineFail::NotImage => "附图不是 JPEG/PNG/GIF/WebP",
        InlineFail::Empty => "附图为空",
        InlineFail::NoDir | InlineFail::Read | InlineFail::BadPath => "附图已过期或无法读取",
    };
    format!("（{why}，已省略：{shown}）")
}

pub(super) fn bytes_to_data_url(bytes: &[u8], budget: &mut u64) -> Result<String, InlineFail> {
    let len = bytes.len() as u64;
    if len == 0 {
        return Err(InlineFail::Empty);
    }
    if len > *budget {
        return Err(InlineFail::TooLarge);
    }
    let mime = sniff_image_mime(bytes).ok_or(InlineFail::NotImage)?;
    *budget -= len;
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{b64}"))
}

fn looks_like_http_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.starts_with("https://") || u.starts_with("http://")
}

fn uploads_file_name(url: &str) -> Option<String> {
    let t = url.trim();
    if t.contains("..") || t.contains('\\') || t.contains("//") {
        return None;
    }
    let name = t.strip_prefix("/uploads/")?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    Some(name.to_string())
}

fn read_upload_as_data_url(dir: &Path, name: &str, budget: &mut u64) -> Result<String, InlineFail> {
    let path = safe_upload_path(dir, name).ok_or(InlineFail::BadPath)?;
    let bytes = std::fs::read(&path).map_err(|_| InlineFail::Read)?;
    bytes_to_data_url(&bytes, budget)
}

fn safe_upload_path(dir: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return None;
    }
    Some(dir.join(name))
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if is_jpeg_magic(bytes) {
        return Some("image/jpeg");
    }
    if is_png_magic(bytes) {
        return Some("image/png");
    }
    if is_gif_magic(bytes) {
        return Some("image/gif");
    }
    if is_webp_magic(bytes) {
        return Some("image/webp");
    }
    None
}

fn is_jpeg_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF
}

fn is_png_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

fn is_gif_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"))
}

fn is_webp_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP"
}

#[cfg(test)]
#[path = "outbound_images_tests.rs"]
mod tests;
