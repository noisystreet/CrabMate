//! `cm_llm::outbound_images` 的单元测试。
//!
//! 单独成文件：`outbound_images.rs` 逼近 920 行上限（`scripts/fn_nloc_rust_metrics.py`），
//! 拆测试是保持该上限的手段；测试路径仍是 `cm_llm::outbound_images::tests`。

use super::*;
use base64::Engine;

const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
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
    let t = text_of(&msgs[0]);
    assert!(t.contains("@shot.png"), "原文本里的路径要留着：{t}");
    assert!(
        t.contains("工具输出了图片"),
        "非视觉网关下要有工具口径的说明（`#1683` 验收第 1 条）：{t}"
    );
    assert!(
        !t.contains("用户发送了图片"),
        "给用户发言写的占位不该套到工具输出上：{t}"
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

/// 消息里的 `image_url` part 数 / 全部文本拼接（占位文本可能落在任一 part 里）。
fn image_parts_in(msg: &Message) -> usize {
    match msg.content.as_ref() {
        Some(MessageContent::Parts(parts)) => parts
            .iter()
            .filter(|p| p.get("type").and_then(|v| v.as_str()) == Some("image_url"))
            .count(),
        _ => 0,
    }
}

fn text_of(msg: &Message) -> String {
    match msg.content.as_ref() {
        Some(MessageContent::Text(t)) => t.clone(),
        Some(MessageContent::Parts(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        None => String::new(),
    }
}

/// 往临时工作区写 `n` 张 1x1 PNG（`shot0.png` …）。
fn ws_with_shots(n: usize) -> tempfile::TempDir {
    let ws = tempfile::tempdir().expect("tmp");
    for i in 0..n {
        std::fs::write(ws.path().join(format!("shot{i}.png")), PNG_1X1).expect("write");
    }
    ws
}

fn rewrite_history(msgs: &mut Vec<Message>, ws: &Path) {
    rewrite_messages_for_vendor(
        msgs,
        "deepseek-v4-flash-vision-exp",
        "https://api.deepseek.com/v1",
        None,
        Some(ws),
    );
}

/// `#1683` Q5：跨回合「只保留最近 N 张」—— 超出 N 的历史图**降级成带路径的占位文本**
/// （不读盘、不占字节预算），最近 N 张照给 `image_url`。
#[test]
fn history_images_beyond_n_are_downgraded_to_placeholders() {
    let ws = ws_with_shots(6);
    let mut msgs: Vec<Message> = (0..6)
        .map(|i| Message::user_only(format!("第 {i} 张 @shot{i}.png")))
        .collect();
    rewrite_history(&mut msgs, ws.path());
    // N = 4：最近 4 条（shot2…shot5）内联，最早 2 条（shot0/shot1）降级。
    for (i, msg) in msgs.iter().enumerate().take(2) {
        assert_eq!(image_parts_in(msg), 0, "shot{i} 应被降级");
        let t = text_of(msg);
        assert!(t.contains("历史图片已省略"), "{i}: {t}");
        assert!(t.contains(&format!("@shot{i}.png")), "占位要留路径：{t}");
    }
    for (i, msg) in msgs.iter().enumerate().skip(2) {
        assert_eq!(image_parts_in(msg), 1, "shot{i} 应内联");
        assert!(!text_of(msg).contains("历史图片已省略"), "{i}");
    }
}

/// 最新那条消息的图**不计入 N**：一条带 5 张图的消息在 N = 4 下也要全给
/// （否则「整条降级」会把用户刚发的图丢光）。
#[test]
fn newest_message_keeps_all_its_images_even_over_n() {
    let ws = ws_with_shots(5);
    let refs: Vec<String> = (0..5).map(|i| format!("@shot{i}.png")).collect();
    let mut msgs = vec![Message::user_only(format!("五张：{}", refs.join(" ")))];
    rewrite_history(&mut msgs, ws.path());
    assert_eq!(image_parts_in(&msgs[0]), 5, "最新一条的 5 张图都要内联");
    assert!(!text_of(&msgs[0]).contains("历史图片已省略"));
}

/// 旧的 **tool 消息**里的图同样降级：占位文本就地附在本条 tool 消息里，**不**插那条合成
/// `user` 图片消息（它的提示语说的是「附图」，这里并没有图）。
#[test]
fn old_tool_image_is_downgraded_without_synthetic_user_message() {
    let ws = ws_with_shots(6);
    let mut msgs = vec![
        Message::tool_result("call_0", "截图 @shot0.png"),
        Message::user_only("第二张 @shot1.png".to_string()),
    ];
    msgs.extend((2..6).map(|i| Message::user_only(format!("第 {i} 张 @shot{i}.png"))));
    rewrite_history(&mut msgs, ws.path());
    assert_eq!(msgs.len(), 6, "降级分支不得插合成 user 图片消息");
    assert_eq!(image_parts_in(&msgs[0]), 0);
    assert!(
        text_of(&msgs[0]).contains("历史图片已省略"),
        "{}",
        text_of(&msgs[0])
    );
    for (i, msg) in msgs.iter().enumerate().skip(2) {
        assert_eq!(image_parts_in(msg), 1, "shot{i} 应内联");
    }
}

/// 降级的旧消息**不进 `seen`**：它的图键若在更新的消息里还有引用，那张图仍要被内联
/// （否则「只保留最近 N 张」会把本来可以免费复用的图一起掐掉 —— `seen` 只让同路径内联一次）。
#[test]
fn dropped_old_message_does_not_poison_seen_for_newer_refs() {
    let ws = ws_with_shots(5);
    let mut msgs = vec![
        Message::user_only("最早两张 @shot0.png @shot1.png".to_string()),
        Message::user_only("第二张 @shot2.png".to_string()),
        Message::user_only("第三张 @shot3.png".to_string()),
        Message::user_only("第四张 @shot4.png".to_string()),
        Message::user_only("回头再看 @shot0.png".to_string()),
    ];
    rewrite_history(&mut msgs, ws.path());
    // 5 张不同的图、N = 4：m0 整条降级（它的 shot0 已在末尾算过、只有 shot1 越界），
    // 末尾重新引用 shot0 的那条**仍要**内联。
    assert_eq!(image_parts_in(&msgs[0]), 0, "最早的整条降级");
    assert!(text_of(&msgs[0]).contains("历史图片已省略"));
    for (i, msg) in msgs.iter().enumerate().skip(1) {
        assert_eq!(image_parts_in(msg), 1, "m{i} 应内联");
    }
}

/// `history_image_cutoff`：按**不同**图片键计数（`seen` 让同图只内联一次 ⇒ 「N 张」也是不同图）；
/// `keep = 0` 是关闸；空历史 / 无图消息 / 别的角色的 `@路径` 都不该算进 N。
#[test]
fn history_cutoff_counts_distinct_image_keys() {
    assert_eq!(history_image_cutoff(&[], 4), 0);
    let plain = vec![Message::user_only("无图".to_string())];
    assert_eq!(history_image_cutoff(&plain, 4), 0);

    // 同一张图在多条消息里反复提到：只算一张 ⇒ 不该被 N 误伤。
    let repeats: Vec<Message> = (0..6)
        .map(|i| Message::user_only(format!("第 {i} 次提到 @a.png")))
        .collect();
    assert_eq!(history_image_cutoff(&repeats, 2), 0, "同图重复不该撑爆 N");

    // 5 张不同图：keep = 2 ⇒ 只有最新 2 条算「最近」，更早的整条降级。
    let distinct: Vec<Message> = (0..5)
        .map(|i| Message::user_only(format!("图{i} @p{i}.png")))
        .collect();
    assert_eq!(history_image_cutoff(&distinct, 2), 3);
    assert_eq!(history_image_cutoff(&distinct, 4), 1);
    assert_eq!(history_image_cutoff(&distinct, 0), 0, "keep=0 ⇒ 不截断");

    // `assistant` 的 `@路径` 根本不会被内联（`attach_workspace_image_refs` 按角色早退），
    // 所以它**不**该算进 N。
    let mut with_assistant = distinct;
    with_assistant.push(Message::assistant_only("图在 @ghost.png"));
    assert_eq!(
        history_image_cutoff(&with_assistant, 2),
        3,
        "assistant 的 @ 引用不算图片位"
    );
}
