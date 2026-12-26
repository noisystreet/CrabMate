//! CrabMate **`POST /chat/stream`** 控制面 JSON 的**协议版本**常量、SSE 帧层工具函数与运行时。
//!
//! - **`SSE_PROTOCOL_VERSION`**：与 `docs/SSE协议.md` 中的 **`v`** / `sse_capabilities.supported_sse_v` 一致。
//! - **`sse`**：控制面 JSON 协议与编码器；**`server` feature** 才含广播中枢、mpsc 桥与审批桥。
//! - WASM / 外仓分类器：`--no-default-features --features protocol`（不要 `tokio`）。
//!
//! 与 Cargo semver、发版标签的关系：见 **`docs/design/client_contract_versioning.md`**。
//! 单包 crates.io：见 **`docs/design/crates_io_single_package.md`**。

mod ag_ui_classify;
mod control_classify;
pub mod sse;
mod sse_frame;
mod stream_end_reason;
mod terminal_order;

pub use ag_ui_classify::{AgUiParseDispatch, classify_ag_ui_sse_data};
pub use control_classify::{classify_sse_control_outcome, key_present_non_null};
// AG-UI `command_approval` data 公开解析类型（issue #939 B.2；camel 键，线上 JSON 1:1）。
pub use sse::CommandApprovalData;
pub use sse_frame::{
    extract_stream_ended_reason, is_sse_done_sentinel, join_sse_data_lines, parse_sse_event_id,
};
pub use stream_end_reason::StreamEndReason;
pub use terminal_order::{
    SseFrameRole, TerminalOrderObservation, TerminalOrderReport, TerminalOrderWatch,
    classify_sse_frame_role,
};

/// 当前控制面版本：信封顶层 **`v`**，以及首帧 **`sse_capabilities.supported_sse_v`**。
pub const SSE_PROTOCOL_VERSION: u8 = 2;

/// `POST /chat/stream` 的**空闲心跳帧**（#1620）。
///
/// AG-UI `CUSTOM` 形状，**不是 SSE 注释帧**：axum `Sse::keep_alive(KeepAlive::default())` 发的
/// `:\n\n` 只是注释，消费者的「多久没有 `data:` 负载」类判据看不到它（Client 的
/// `SSE_NO_TERMINAL_PAYLOAD_CEILING_MS`，见 #780），长工具静默时仍会被当成断流。
///
/// 未登记的 `customType` 在两端都落到「忽略」：[`classify_ag_ui_sse_data`] 认 `type == "CUSTOM"`
/// 即 `Handled`（不校验 `customType`）；Client `ag_ui_parser::dispatch_custom` 末尾是 `_ => {}`。
///
/// **不带 `id:`、不进 [`sse::stream_hub`]**：心跳由 SSE 响应层的 keep-alive 发出，不占 `id` /
/// 重连环形缓冲槽位，也不参与 `stream_resume` 回放（见 `docs/SSE协议.md`「传输与分帧」）。
pub const SSE_HEARTBEAT_FRAME: &str =
    r#"{"type":"CUSTOM","customType":"stream_heartbeat","data":{}}"#;

#[cfg(test)]
mod tests {
    use super::SSE_PROTOCOL_VERSION;
    use std::path::PathBuf;

    /// 心跳必须是**两端都能忽略的 `CUSTOM`**：被判成 `Plain` 就会被当正文增量渲染（#1620）。
    #[test]
    fn heartbeat_frame_is_custom_and_classifies_as_handled() {
        use super::{AgUiParseDispatch, SSE_HEARTBEAT_FRAME, classify_ag_ui_sse_data};

        assert_eq!(
            classify_ag_ui_sse_data(SSE_HEARTBEAT_FRAME),
            AgUiParseDispatch::Handled,
            "心跳被判成 plain 就会被渲染成助手正文"
        );
        let v: serde_json::Value =
            serde_json::from_str(SSE_HEARTBEAT_FRAME).expect("心跳帧须是合法 JSON");
        assert_eq!(v.get("type").and_then(|t| t.as_str()), Some("CUSTOM"));
        assert_eq!(
            v.get("customType").and_then(|t| t.as_str()),
            Some("stream_heartbeat"),
            "customType 是 Client `dispatch_custom` 的忽略分支所依赖的键"
        );
    }

    /// 文档中的「当前版本」须与本常量一致（bump 版本时同步改 `docs/SSE协议.md` / `docs/en/SSE_PROTOCOL.md`）。
    #[test]
    fn sse_protocol_md_lists_current_version() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let zh = root.join("docs/SSE协议.md");
        let en = root.join("docs/en/SSE_PROTOCOL.md");
        let zh_s =
            std::fs::read_to_string(&zh).unwrap_or_else(|e| panic!("read {}: {e}", zh.display()));
        let en_s =
            std::fs::read_to_string(&en).unwrap_or_else(|e| panic!("read {}: {e}", en.display()));
        let needle = format!("**`{SSE_PROTOCOL_VERSION}`**");
        assert!(
            zh_s.contains(&needle),
            "{} must contain current version marker {needle}",
            zh.display()
        );
        assert!(
            en_s.contains(&needle),
            "{} must contain current version marker {needle}",
            en.display()
        );
    }
}
