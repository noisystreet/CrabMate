//! 出站 `chat/completions`：按厂商目录改写 `image_url` 内容块。
//!
//! 会话仍保存 **`/uploads/<文件名>`** 与工作区 **`@路径`**。真正 HTTP 前：文本网关压成纯文本；视觉网关读盘打成 **`data:`** URL。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::cm_llm::outbound_workspace_images::{
    attach_workspace_image_refs, tool_output_image_parts,
};
use crate::cm_llm::vendor_catalog::resolved_vendor_caps;
use crate::cm_types::{Message, MessageContent};

const MAX_INLINE_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const FLATTEN_PLACEHOLDER: &str = "（用户发送了图片，但当前模型不支持视觉输入。）";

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
    let mut i = 0;
    while i < messages.len() {
        let is_tool = messages[i].role == "tool";
        let msg = &mut messages[i];
        if is_tool {
            pending_tool_images.extend(tool_output_image_parts(
                msg,
                allow,
                workspace_root,
                &mut budget,
                &mut inlined,
            ));
        } else {
            attach_workspace_image_refs(msg, allow, workspace_root, &mut budget, &mut inlined);
        }
        rewrite_one_message(msg, allow, uploads_dir, &mut budget);

        let next_is_tool = messages.get(i + 1).is_some_and(|m| m.role == "tool");
        if !pending_tool_images.is_empty() && !next_is_tool {
            let parts = std::mem::take(&mut pending_tool_images);
            messages.insert(i + 1, tool_image_user_message(parts));
            i += 1; // 跳过刚插入的合成消息，别对它再跑一遍改写
        }
        i += 1;
    }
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
) {
    let Some(MessageContent::Parts(parts)) = msg.content.as_mut() else {
        return;
    };
    if allow {
        *parts = inline_image_parts(std::mem::take(parts), uploads_dir, budget);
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
) -> Vec<serde_json::Value> {
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        match rewrite_image_url_part(&part, uploads_dir, budget) {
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
mod tests {
    use super::*;
    use base64::Engine;

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn flatten_drops_image_url_for_text_deepseek() {
        let mut msgs = vec![Message::user_with_images(
            "看图",
            &["/uploads/a.png".into()],
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash",
            "https://api.deepseek.com/v1",
            None,
            None,
        );
        let MessageContent::Text(t) = msgs[0].content.as_ref().expect("text") else {
            panic!("expected flattened text");
        };
        assert!(t.contains("看图"));
        assert!(t.contains("不支持视觉"));
        assert!(!t.contains("image_url"));
    }

    #[test]
    fn flatten_text_deepseek_on_proxy_host() {
        let mut msgs = vec![Message::user_with_images(
            "看图",
            &["/uploads/a.png".into()],
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash",
            "https://llm.example.com/v1",
            None,
            None,
        );
        let MessageContent::Text(t) = msgs[0].content.as_ref().expect("text") else {
            panic!("expected flattened text");
        };
        assert!(t.contains("不支持视觉"));
    }

    #[test]
    fn vision_inlines_png_as_data_url() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::write(dir.path().join("a.png"), PNG_1X1).expect("write");
        let mut msgs = vec![Message::user_with_images(
            "描述",
            &["/uploads/a.png".into()],
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            Some(dir.path()),
            None,
        );
        let MessageContent::Parts(parts) = msgs[0].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        let url = parts[1]["image_url"]["url"].as_str().expect("url");
        assert!(url.starts_with("data:image/png;base64,"));
        assert!(parts[0]["text"].as_str() == Some("描述"));
    }

    #[test]
    fn vision_missing_file_becomes_note() {
        let dir = tempfile::tempdir().expect("tmp");
        let mut msgs = vec![Message::user_with_images("", &["/uploads/gone.png".into()])];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            Some(dir.path()),
            None,
        );
        match msgs[0].content.as_ref() {
            Some(MessageContent::Text(t)) => {
                assert!(t.contains("已过期") || t.contains("无法读取"))
            }
            Some(MessageContent::Parts(p)) => {
                let joined: String = p
                    .iter()
                    .filter_map(|v| v.get("text").and_then(|x| x.as_str()))
                    .collect();
                assert!(joined.contains("已过期") || joined.contains("无法读取"));
            }
            _ => panic!("expected note"),
        }
    }

    #[test]
    fn vision_non_image_file_explains_type() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::write(dir.path().join("a.png"), b"not-an-image").expect("write");
        let mut msgs = vec![Message::user_with_images("", &["/uploads/a.png".into()])];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            Some(dir.path()),
            None,
        );
        let joined = match msgs[0].content.as_ref() {
            Some(MessageContent::Text(t)) => t.clone(),
            Some(MessageContent::Parts(p)) => p
                .iter()
                .filter_map(|v| v.get("text").and_then(|x| x.as_str()))
                .collect(),
            _ => panic!("expected note"),
        };
        assert!(joined.contains("不是 JPEG/PNG/GIF/WebP"));
    }

    #[test]
    fn over_budget_jpeg_is_too_large() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::write(dir.path().join("a.jpg"), [0xFF, 0xD8, 0xFF, 0x01]).expect("write");
        let mut budget = 3;
        assert!(matches!(
            read_upload_as_data_url(dir.path(), "a.jpg", &mut budget),
            Err(InlineFail::TooLarge)
        ));
    }

    #[test]
    fn rejects_path_escape_in_uploads_name() {
        assert!(uploads_file_name("/uploads/../etc/passwd").is_none());
        assert!(uploads_file_name("/uploads/a/b.png").is_none());
        assert_eq!(
            uploads_file_name("/uploads/ok.png").as_deref(),
            Some("ok.png")
        );
    }

    #[test]
    fn vision_inlines_workspace_at_ref() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("plot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![crate::cm_types::Message::user_only(
            "看 @plot.png".to_string(),
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        let MessageContent::Parts(parts) = msgs[0].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        let url = parts
            .iter()
            .find_map(|p| {
                p.get("image_url")
                    .and_then(|i| i.get("url"))
                    .and_then(|u| u.as_str())
            })
            .expect("data url");
        assert!(url.starts_with("data:image/png;base64,"));
        assert!(
            parts
                .iter()
                .any(|p| p.get("text").and_then(|t| t.as_str()) == Some("看 @plot.png"))
        );
    }

    #[test]
    fn text_model_does_not_embed_workspace_png_bytes() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("plot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![crate::cm_types::Message::user_only(
            "看 @plot.png".to_string(),
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        let MessageContent::Text(t) = msgs[0].content.as_ref().expect("text") else {
            panic!("expected text");
        };
        assert!(t.contains("看 @plot.png"));
        assert!(t.contains("不支持视觉"));
        assert!(!t.contains("data:image"));
    }

    #[test]
    fn text_model_placeholder_once_for_at_and_uploads() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("plot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![Message::user_with_images(
            "看 @plot.png",
            &["/uploads/a.png".into()],
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        let MessageContent::Text(t) = msgs[0].content.as_ref().expect("text") else {
            panic!("expected text");
        };
        assert_eq!(t.matches("不支持视觉").count(), 1);
    }

    #[test]
    fn vision_inlines_at_ref_despite_illegal_sibling_token() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("plot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![crate::cm_types::Message::user_only(
            "看 @plot.png 和 @/etc/passwd".to_string(),
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        let MessageContent::Parts(parts) = msgs[0].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        assert!(parts.iter().any(|p| {
            p.get("image_url")
                .and_then(|i| i.get("url"))
                .and_then(|u| u.as_str())
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
        }));
    }

    fn image_url_count(parts: &[serde_json::Value]) -> usize {
        parts
            .iter()
            .filter(|p| p.get("image_url").is_some())
            .count()
    }

    #[test]
    fn vision_tool_output_image_lands_in_followup_user_message() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("shot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![crate::cm_types::Message::tool_result(
            "call_1",
            "截图已存 @shot.png",
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        assert_eq!(msgs.len(), 2, "tool 块之后应插入一条合成 user 图片消息");
        let MessageContent::Text(t) = msgs[0].content.as_ref().expect("tool text") else {
            panic!("tool 消息 content 必须保持文本（image_url 会被严格网关拒收）");
        };
        assert!(t.contains("@shot.png"), "tool 原文不得被改写掉");
        assert_eq!(msgs[1].role, "user");
        let MessageContent::Parts(parts) = msgs[1].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        assert_eq!(parts[0]["text"].as_str(), Some(TOOL_IMAGE_USER_NOTE));
        assert_eq!(image_url_count(parts), 1);
        assert!(parts.iter().any(|p| {
            p.get("image_url")
                .and_then(|i| i.get("url"))
                .and_then(|u| u.as_str())
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
        }));
    }

    #[test]
    fn vision_consecutive_tool_messages_get_one_insert_after_the_block() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("shot.png"), PNG_1X1).expect("write");
        std::fs::write(ws.path().join("shot2.png"), PNG_1X1).expect("write");
        let mut msgs = vec![
            crate::cm_types::Message::tool_result("call_1", "无图"),
            crate::cm_types::Message::tool_result("call_2", "图 @shot.png"),
            crate::cm_types::Message::tool_result("call_3", "再一张 @shot2.png"),
            crate::cm_types::Message::user_only("继续".to_string()),
        ];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        assert_eq!(msgs.len(), 5, "整块 tool 消息之后只插一条");
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["tool", "tool", "tool", "user", "user"]);
        let MessageContent::Parts(parts) = msgs[3].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        assert_eq!(image_url_count(parts), 2, "两条 tool 各带一张图");
        assert!(
            matches!(msgs[4].content.as_ref(), Some(MessageContent::Text(t)) if t == "继续"),
            "插入不得扰动原有后序消息"
        );
    }

    #[test]
    fn vision_tool_output_same_path_inlined_once_per_request() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("shot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![
            crate::cm_types::Message::tool_result("call_1", "图 @shot.png"),
            crate::cm_types::Message::tool_result("call_2", "还是 @shot.png"),
        ];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        assert_eq!(msgs.len(), 3, "同图只内联一次，仍只插一条合成消息");
        let MessageContent::Parts(parts) = msgs[2].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        assert_eq!(image_url_count(parts), 1, "重复路径不得重复 base64");
    }

    #[test]
    fn vision_user_message_repeated_ref_is_inlined_once() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("plot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![crate::cm_types::Message::user_only(
            "看 @plot.png，再看 @plot.png".to_string(),
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        let MessageContent::Parts(parts) = msgs[0].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        assert_eq!(image_url_count(parts), 1);
    }

    #[test]
    fn text_model_does_not_attach_tool_output_image() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("shot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![crate::cm_types::Message::tool_result(
            "call_1",
            "图 @shot.png",
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        assert_eq!(msgs.len(), 1, "非视觉网关不得插入合成消息");
        let MessageContent::Text(t) = msgs[0].content.as_ref().expect("text") else {
            panic!("expected text");
        };
        assert!(t.contains("@shot.png"));
        assert!(
            !t.contains("不支持视觉"),
            "给用户发言写的占位不该套到工具输出上"
        );
    }

    #[test]
    fn vision_tool_output_missing_image_inserts_nothing() {
        let ws = tempfile::tempdir().expect("tmp");
        let mut msgs = vec![crate::cm_types::Message::tool_result(
            "call_1",
            "图 @gone.png",
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        assert_eq!(msgs.len(), 1, "没有可附的图时不得插入空壳 user 消息");
    }

    #[test]
    fn assistant_message_image_ref_is_not_attached() {
        let ws = tempfile::tempdir().expect("tmp");
        std::fs::write(ws.path().join("shot.png"), PNG_1X1).expect("write");
        let mut msgs = vec![crate::cm_types::Message::assistant_only("图在 @shot.png")];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        assert_eq!(msgs.len(), 1);
        let MessageContent::Text(t) = msgs[0].content.as_ref().expect("text") else {
            panic!("expected text");
        };
        assert_eq!(t, "图在 @shot.png");
    }

    /// `#1683` Phase 0 收尾（端到端）：MCP 图像块落盘 → `@路径` 进 tool 文本 → 出站插一条合成
    /// `user` 图片消息。两段的分界钉在这里 —— `persist_mcp_image` 产出的相对路径必须被出站那条
    /// `@路径` 扫描认出来（`is_workspace_chat_image_rel` + 读盘策略），否则图照样到不了模型。
    #[test]
    fn mcp_image_landed_in_workspace_reaches_vision_channel() {
        let ws = tempfile::tempdir().expect("tmp");
        let b64 = base64::engine::general_purpose::STANDARD.encode(PNG_1X1);
        let rel = crate::mcp::mcp_images::persist_mcp_image(ws.path(), "image/png", &b64)
            .expect("persist mcp image");
        let mut msgs = vec![crate::cm_types::Message::tool_result(
            "call_1",
            format!("MCP 截图：@{rel}"),
        )];
        rewrite_messages_for_vendor(
            &mut msgs,
            "deepseek-v4-flash-vision-exp",
            "https://api.deepseek.com/v1",
            None,
            Some(ws.path()),
        );
        assert_eq!(msgs.len(), 2, "MCP 图应经 `@路径` 走到合成 user 图片消息");
        let MessageContent::Parts(parts) = msgs[1].content.as_ref().expect("parts") else {
            panic!("expected parts");
        };
        assert_eq!(image_url_count(parts), 1);
        assert!(parts.iter().any(|p| {
            p.get("image_url")
                .and_then(|i| i.get("url"))
                .and_then(|u| u.as_str())
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
        }));
    }
}
