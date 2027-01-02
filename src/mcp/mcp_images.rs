//! MCP 工具结果里的**图像内容块** → 落盘工作区 → `@相对路径` 交给出站图片回灌（`#1683` Phase 0 收尾）。
//!
//! 为什么绕一圈落盘：OpenAI 兼容协议的 `tool` 角色 `content` 只收文本，图片得走
//! `cm_llm::outbound_workspace_images` 那条「`@路径` → 合成 `user` 图片消息」的既有通道
//! （`#1684`）。所以这里只做三件事：校验 + 解码 base64 → 落到
//! `<workspace>/agent_space/mcp_images/` → 回一个 `agent_space/mcp_images/<sha16>.<ext>`。
//!
//! - 文件名用**内容哈希**：同一张图重复返回不重复写盘，也不会同名冲突；
//! - 目录在 `agent_space/` 下：本仓约定的临时产物区（已 gitignore）；出站内联只按**扩展名**
//!   认图（`user_message_file_refs::is_workspace_chat_image_rel`），故 `agent_space/…png` 天然入列；
//! - **不**记进会话变更集：它是工具产物，不是用户文件的改动（与 `/uploads/` 附图同档）。

use std::path::Path;

use base64::Engine;
use sha2::{Digest, Sha256};

/// 相对工作区根的落盘目录。
pub(crate) const MCP_IMAGE_DIR: &str = "agent_space/mcp_images";
/// 单张图解码后的上限（与出站内联的整请求预算同量级：再大也进不了上下文）。
const MAX_MCP_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// 文件名取内容哈希的前几个字节（16 个 hex 字符）。
const HASH_PREFIX_BYTES: usize = 8;

/// MIME → 扩展名：只认 `is_workspace_chat_image_rel` 认的那几种栅格图（`svg` 不算）。
fn ext_for_mime(mime_type: &str) -> Option<&'static str> {
    let mime = mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    }
}

/// 把 MCP 的 `ImageContent`（base64 + mime）落到工作区，返回**工作区相对路径**（正斜杠）。
///
/// 失败给可读原因（调用方拿它拼占位文本，不吞错）。失败路径**不**创建目录 / 写空文件。
pub(crate) fn persist_mcp_image(
    workspace_root: &Path,
    mime_type: &str,
    base64_data: &str,
) -> Result<String, String> {
    let ext = ext_for_mime(mime_type).ok_or_else(|| {
        format!(
            "不支持的图片类型 `{}`（只接受 png / jpeg / webp / gif）",
            mime_type.trim()
        )
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64_data.trim())
        .map_err(|e| format!("base64 解码失败: {e}"))?;
    if bytes.is_empty() {
        return Err("图片内容为空".to_string());
    }
    if bytes.len() > MAX_MCP_IMAGE_BYTES {
        return Err(format!(
            "图片 {} 字节超过上限 {MAX_MCP_IMAGE_BYTES}",
            bytes.len()
        ));
    }
    let stem: String = Sha256::digest(&bytes)
        .iter()
        .take(HASH_PREFIX_BYTES)
        .map(|b| format!("{b:02x}"))
        .collect();
    let rel = format!("{MCP_IMAGE_DIR}/{stem}.{ext}");
    write_workspace_artifact(workspace_root, &rel, &bytes)?;
    Ok(rel)
}

/// 经**工作区路径策略**落盘（`write_bytes_under_root`：Linux 上 `openat2` `RESOLVE_IN_ROOT` +
/// `mkdirat` 目录链）。
///
/// 为什么不能 `std::fs::create_dir_all` + `write`（AGENTS §4.6「文件读写工具」那条）：
/// `agent_space/` 在用户工作区里可能是**指向工作区外的软链**，直写就跟 `resolve_for_write`
/// 那层的语义分叉了；走同一套 openat2 语义才与 `create_file` 等写工具一致。内容按哈希命名，
/// 重复写同一路径是幂等的，所以不查存在性、直接覆盖写。
fn write_workspace_artifact(workspace_root: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let base = crate::cm_tool_fs::path::canonical_workspace_root(workspace_root)
        .map_err(|e| format!("工作区根不可用：{e}"))?;
    let logical = base.join(rel);
    crate::cm_tool_fs::fs::write_bytes_under_root(&base, &logical, bytes, false, false)
        .map_err(|e| format!("写入 {rel}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1x1 透明 PNG（与 `cm_llm::outbound_images` 测试里那张同源）。
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn png_lands_under_agent_space_and_is_recognized_as_chat_image() {
        let ws = tempfile::tempdir().expect("tmp");
        let rel = persist_mcp_image(ws.path(), "image/png", &b64(PNG_1X1)).expect("persist");
        assert!(rel.starts_with("agent_space/mcp_images/"), "{rel}");
        assert!(rel.ends_with(".png"), "{rel}");
        assert!(
            crate::context::user_message_file_refs::is_workspace_chat_image_rel(&rel),
            "出站只按扩展名认图，落盘名必须入列：{rel}"
        );
        let on_disk = std::fs::read(ws.path().join(&rel)).expect("read back");
        assert_eq!(on_disk, PNG_1X1, "落盘字节须与解码结果一致");
    }

    #[test]
    fn same_image_is_written_once_and_path_is_stable() {
        let ws = tempfile::tempdir().expect("tmp");
        let a = persist_mcp_image(ws.path(), "image/png", &b64(PNG_1X1)).expect("first");
        let b = persist_mcp_image(ws.path(), "image/png", &b64(PNG_1X1)).expect("second");
        assert_eq!(a, b, "内容哈希命名 ⇒ 同图同路径");
        let entries = std::fs::read_dir(ws.path().join(MCP_IMAGE_DIR))
            .expect("dir")
            .count();
        assert_eq!(entries, 1, "同图只落一份");
    }

    #[test]
    fn mime_and_payload_errors_are_readable_and_leave_no_trace() {
        let ws = tempfile::tempdir().expect("tmp");
        let err = persist_mcp_image(ws.path(), "image/svg+xml", &b64(b"<svg/>")).expect_err("svg");
        assert!(err.contains("不支持的图片类型"), "{err}");
        let err = persist_mcp_image(ws.path(), "image/png", "!!not-base64!!").expect_err("b64");
        assert!(err.contains("base64"), "{err}");
        let err = persist_mcp_image(ws.path(), "image/png", "").expect_err("empty");
        assert!(err.contains("为空"), "{err}");
        assert!(
            !ws.path().join(MCP_IMAGE_DIR).exists(),
            "校验失败不得留下目录 / 空文件"
        );
    }

    #[test]
    fn jpeg_and_webp_ext_follow_mime() {
        let ws = tempfile::tempdir().expect("tmp");
        let jpg = persist_mcp_image(ws.path(), "image/jpeg", &b64(b"jpeg-bytes")).expect("jpeg");
        assert!(jpg.ends_with(".jpg"), "{jpg}");
        let webp = persist_mcp_image(ws.path(), "image/webp; charset=x", &b64(b"webp-bytes"))
            .expect("webp");
        assert!(webp.ends_with(".webp"), "{webp}");
    }

    /// 软链逃逸（AGENTS §4.6）：`agent_space` 若是指向工作区外的软链，产物**不得**落到工作区外 ——
    /// 落盘走 `write_bytes_under_root`（`openat2` `RESOLVE_IN_ROOT`），与 `create_file` 同口径。
    #[cfg(unix)]
    #[test]
    fn symlinked_agent_space_cannot_write_outside_workspace() {
        let ws = tempfile::tempdir().expect("ws");
        let outside = tempfile::tempdir().expect("outside");
        std::os::unix::fs::symlink(outside.path(), ws.path().join("agent_space")).expect("symlink");
        if let Ok(rel) = persist_mcp_image(ws.path(), "image/png", &b64(PNG_1X1)) {
            assert!(
                ws.path().join(&rel).is_file(),
                "返回 Ok 就必须落在工作区内：{rel}"
            );
        }
        let escaped = outside.path().join("mcp_images");
        assert!(!escaped.exists(), "软链把产物写出了工作区：{escaped:?}");
    }
}
