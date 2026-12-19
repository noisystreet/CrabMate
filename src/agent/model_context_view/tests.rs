use super::*;

/// 摘要与删组同时发生时，被删组区间必须落在摘要折叠区间**之后**。
///
/// 摘要把中间段折叠成一条注入行后，视图只剩「摘要 + 尾部」，删组删的是尾部旧组；
/// 若仍从 prefix 头部取最旧 N 组，区间会与摘要区间重叠，回放拼出错位原文。
#[test]
fn summary_plus_group_removal_binds_ranges_after_summary() {
    let mut canonical = vec![Message::system_only("system")];
    for turn in 0..3 {
        canonical.push(Message::user_only(format!("u{turn}")));
        canonical.push(Message::assistant_only(format!("a{turn}")));
    }
    let prefix_len = canonical.len(); // system + 3 组 = 7 条
    let mut artifact = ModelContextArtifact::capture(
        1,
        prefix_len,
        &canonical,
        ContextCompactionReport {
            removed_turn_groups: 1,
            ..ContextCompactionReport::default()
        },
        Some(4), // 摘要保留尾部 u1,a1,u2,a2
    );
    artifact.bind_canonical_ranges(&canonical);

    let summary_range = artifact.summarized_canonical_range.expect("summary range");
    assert_eq!(summary_range, CanonicalMessageRange { start: 1, end: 3 });
    assert_eq!(
        artifact.removed_turn_group_ranges,
        vec![CanonicalMessageRange { start: 3, end: 5 }],
        "被删组须从摘要折叠点之后开始，不能落在 prefix 头部"
    );
}

#[test]
fn view_compaction_archives_removed_prefix_and_keeps_canonical_tail() {
    let mut canonical = vec![
        Message::system_only("system"),
        Message::user_only("old user"),
        Message::assistant_only("old answer"),
        Message::user_only("current user"),
    ];
    let original = canonical.clone();
    let mut view = ModelContextView::derive(&canonical);
    let len_before = view.messages().len();
    view.messages_mut().drain(1..3);
    view.shift_turn_added_start_after_compaction(len_before);
    view.messages_mut()
        .push(Message::assistant_only("current answer"));

    assert_eq!(canonical, original);
    let commit = view.commit_current_turn_to(&mut canonical);
    assert_eq!(commit.appended, 1);
    assert!(!commit.prefix_summarized);
    assert_eq!(commit.archived_prefix, original[1..3].to_vec());
    assert_eq!(commit.range_start, 1);
    assert_eq!(commit.range_end, 3);
    // 被移出的原文前缀内容仍在归档候选里，可从 canonical 之外无损取回。
    assert!(commit.archived_prefix.iter().any(|message| {
        crate::types::message_content_as_str(&message.content) == Some("old answer")
    }));
}

#[test]
fn artifact_roundtrips_as_hidden_system_marker() {
    let artifact = ModelContextArtifact::capture(
        1,
        4,
        &[Message::user_context_summary_injection("summary")],
        ContextCompactionReport::default(),
        Some(2),
    );
    let marker = artifact.clone().into_marker().expect("serialize artifact");
    assert_eq!(
        marker.name.as_deref(),
        Some(CRABMATE_MODEL_CONTEXT_ARTIFACT_NAME)
    );
    let raw = crate::types::message_content_as_str(&marker.content).expect("marker text");
    let decoded: ModelContextArtifact = serde_json::from_str(raw).expect("decode artifact");
    assert_eq!(decoded, artifact);
}

#[test]
fn artifact_replays_removed_canonical_turn_group() {
    let canonical = vec![
        Message::system_only("system"),
        Message::user_only("old user"),
        Message::assistant_only("old answer"),
        Message::user_only("current user"),
    ];
    let report = ContextCompactionReport {
        removed_turn_groups: 1,
        removed_messages: 2,
        ..Default::default()
    };
    let mut artifact =
        ModelContextArtifact::capture(1, canonical.len(), &canonical[3..], report, None);
    artifact.bind_canonical_ranges(&canonical);
    let replay = artifact.replay_removed_messages(&canonical);
    assert_eq!(replay, canonical[1..3]);
}

#[test]
fn artifact_current_turn_omits_ephemeral_server_injections() {
    let mut memory = Message::user_only("private memory");
    memory.name = Some(crate::types::CRABMATE_LONG_TERM_MEMORY_NAME.to_string());
    let messages = vec![
        Message::user_only("current"),
        memory,
        Message::assistant_only("answer"),
    ];
    let artifact =
        ModelContextArtifact::capture(1, 1, &messages, ContextCompactionReport::default(), None);
    assert_eq!(artifact.current_turn_messages.len(), 2);
    assert!(
        artifact
            .current_turn_messages
            .iter()
            .all(|message| !crate::types::is_server_injected_user_message(message))
    );
}

#[test]
fn commit_does_not_duplicate_parked_sidecars_from_old_turns() {
    let old_timeline = Message {
        role: "system".to_string(),
        content: Some(MessageContent::Text(
            r#"{"kind":"context_trim","title":"old"}"#.to_string(),
        )),
        reasoning_content: None,
        reasoning_details: None,
        tool_calls: None,
        name: Some("crabmate_timeline".to_string()),
        tool_call_id: None,
    };
    let mut canonical = vec![
        Message::system_only("system"),
        Message::user_only("old"),
        old_timeline.clone(),
        Message::assistant_only("old answer"),
        Message::user_only("current"),
    ];
    let mut view = ModelContextView::derive(&canonical);
    let len_before = view.messages().len();
    view.messages_mut()
        .retain(|message| message != &old_timeline);
    view.shift_turn_added_start_after_compaction(len_before);
    view.messages_mut()
        .push(Message::assistant_only("new answer"));
    view.messages_mut().push(old_timeline.clone());

    assert_eq!(view.commit_current_turn_to(&mut canonical).appended, 2);
    assert_eq!(
        canonical
            .iter()
            .filter(|message| *message == &old_timeline)
            .count(),
        1
    );
}

#[test]
fn append_current_turn_to_adds_new_messages_and_keeps_prefix_verbatim() {
    let canonical = vec![
        Message::system_only("system"),
        Message::user_only("old user"),
        Message::assistant_only("old answer"),
        Message::user_only("current user"),
    ];
    let mut view = ModelContextView::derive(&canonical);
    // 视图中压缩掉旧前缀 —— 仅追加路径**不得**回写这个结构变化（否则前缀被移出却无归档行）。
    let len_before = view.messages().len();
    view.messages_mut().drain(1..3);
    view.shift_turn_added_start_after_compaction(len_before);
    view.messages_mut()
        .push(Message::assistant_only("partial answer"));

    let mut target = canonical.clone();
    let appended = view.append_current_turn_to(&mut target);

    assert_eq!(appended, 1);
    assert_eq!(&target[..canonical.len()], canonical.as_slice());
    assert_eq!(
        crate::types::message_content_as_str(&target.last().unwrap().content),
        Some("partial answer")
    );
}

#[test]
fn append_current_turn_to_returns_zero_without_anchor_or_additions() {
    let mut empty: Vec<Message> = Vec::new();
    assert_eq!(
        ModelContextView::derive(&[Message::system_only("system")])
            .append_current_turn_to(&mut empty),
        0
    );
    assert!(empty.is_empty());

    let canonical = vec![
        Message::system_only("system"),
        Message::user_only("current user"),
    ];
    let mut target = canonical.clone();
    assert_eq!(
        ModelContextView::derive(&canonical).append_current_turn_to(&mut target),
        0
    );
    assert_eq!(target, canonical);
}

#[test]
fn commit_replaces_prefix_with_summary_and_archives_original_prefix() {
    let mut canonical = vec![
        Message::system_only("system"),
        Message::user_only("old user"),
        Message::assistant_only("old answer"),
        Message::user_only("current user"),
    ];
    let original = canonical.clone();
    let mut view = ModelContextView::derive(&canonical);
    let len_before = view.messages().len();
    view.messages_mut().drain(1..3);
    view.messages_mut()
        .insert(1, Message::user_context_summary_injection("summary"));
    view.shift_turn_added_start_after_compaction(len_before);
    view.messages_mut()
        .push(Message::assistant_only("current answer"));

    let commit = view.commit_current_turn_to(&mut canonical);
    assert!(commit.prefix_summarized);
    assert_eq!(commit.appended, 1);
    assert_eq!(commit.archived_prefix, original[1..3].to_vec());
    assert_eq!(canonical.len(), 4);
    assert_eq!(canonical[0], original[0]);
    assert_eq!(
        canonical[1].name.as_deref(),
        Some(CRABMATE_CONTEXT_SUMMARY_NAME)
    );
    assert_eq!(canonical[2], original[3]);
}

#[test]
fn commit_does_not_archive_stale_summary_injection_as_original_prefix() {
    // canonical 已含一条旧基线摘要；新摘要替换它时，旧摘要注入条**不得**混入归档候选
    // （归档恒为原文前缀，见 §3.8；否则 re-expand 会出现「旧摘要 + 原文」重复）。
    let old_summary = Message::user_context_summary_injection("old summary");
    let mut canonical = vec![
        Message::system_only("system"),
        old_summary.clone(),
        Message::user_only("u0"),
        Message::assistant_only("a0"),
        Message::user_only("u1"),
    ];
    let original = canonical.clone();
    let mut view = ModelContextView::derive(&canonical);
    let len_before = view.messages().len();
    view.messages_mut().drain(1..4);
    view.messages_mut()
        .insert(1, Message::user_context_summary_injection("new summary"));
    view.shift_turn_added_start_after_compaction(len_before);
    view.messages_mut().push(Message::assistant_only("a1"));

    let commit = view.commit_current_turn_to(&mut canonical);
    assert!(commit.prefix_summarized);
    assert_eq!(commit.archived_prefix, original[2..4].to_vec());
    assert!(
        commit
            .archived_prefix
            .iter()
            .all(|message| !crate::types::is_context_summary_injection(message))
    );
    assert_eq!(commit.range_start, 2);
    assert_eq!(commit.range_end, 4);
    assert_eq!(canonical.len(), 4);
    assert_eq!(
        canonical[1].name.as_deref(),
        Some(CRABMATE_CONTEXT_SUMMARY_NAME)
    );
}

#[test]
fn commit_recycles_old_context_artifacts_beyond_single_canonical_marker() {
    let artifact_a =
        ModelContextArtifact::capture(1, 0, &[], ContextCompactionReport::default(), None)
            .into_marker()
            .expect("marker a");
    let artifact_b =
        ModelContextArtifact::capture(2, 0, &[], ContextCompactionReport::default(), None)
            .into_marker()
            .expect("marker b");
    let mut canonical = vec![
        Message::system_only("system"),
        artifact_a.clone(),
        artifact_b.clone(),
        Message::user_only("current user"),
    ];
    let mut view = ModelContextView::derive(&canonical);
    view.messages_mut()
        .push(Message::assistant_only("current answer"));

    let commit = view.commit_current_turn_to(&mut canonical);
    assert_eq!(commit.archived_artifacts, vec![artifact_a]);
    assert_eq!(
        canonical
            .iter()
            .filter(|message| crate::types::is_model_context_artifact_marker(message))
            .count(),
        1
    );
}

/// 续跑回合（**无新真实 user 发言**）的仅追加写回不得把历史当新增重放。
///
/// 回归：`conv-autonomy-e2e-*` 的同一 `tool_call` id 在落盘会话里出现 4 次——旧实现按
/// 「视图里最后一条真实 user 消息」定锚点，续跑回合（只有 `crabmate_auto_resume` 注入，
/// 不算真实 user）锚点退到最初那条提问，于是「锚点之后」= 整段历史，被再次追加。
#[test]
fn append_current_turn_to_on_resume_turn_does_not_replay_history() {
    let mut canonical = vec![
        Message::system_only("system"),
        Message::user_only("请读 README"),
    ];
    // 回合 1（真实 user）：本轮新增一条 assistant，预算暂停 → 仅追加写回。
    let mut view = ModelContextView::derive(&canonical);
    view.messages_mut()
        .push(Message::assistant_only("已读第一步"));
    assert_eq!(view.append_current_turn_to(&mut canonical), 1);
    assert_eq!(canonical.len(), 3);

    // 回合 2（auto-resume）：seed = canonical + 续跑指令（server 注入，不算真实 user）。
    let mut resumed_seed = canonical.clone();
    resumed_seed.push(Message::user_server_injection(
        crate::types::CRABMATE_AUTO_RESUME_NAME,
        "继续",
    ));
    let mut resumed = ModelContextView::derive(&resumed_seed);
    resumed
        .messages_mut()
        .push(Message::assistant_only("继续读"));
    assert_eq!(resumed.append_current_turn_to(&mut canonical), 1);
    assert_eq!(canonical.len(), 4);
    assert_eq!(
        canonical
            .iter()
            .filter(|m| crate::types::message_content_as_str(&m.content) == Some("已读第一步"))
            .count(),
        1,
        "上一回合的新增不得被再次追加"
    );
}

/// 同一场景走成功收尾（`commit_current_turn_to`）：`commit` 与 `append` 共用同一锚点，
/// 只修 append 会在「续跑回合直接跑完」时复发。
#[test]
fn commit_on_resume_turn_without_new_real_user_does_not_replay_history() {
    let mut canonical = vec![
        Message::system_only("system"),
        Message::user_only("请读 README"),
        Message::assistant_only("已读第一步"),
    ];
    let mut resumed_seed = canonical.clone();
    resumed_seed.push(Message::user_server_injection(
        crate::types::CRABMATE_AUTO_RESUME_NAME,
        "继续",
    ));
    let mut resumed = ModelContextView::derive(&resumed_seed);
    resumed
        .messages_mut()
        .push(Message::assistant_only("继续读"));

    let commit = resumed.commit_current_turn_to(&mut canonical);
    assert_eq!(commit.appended, 1);
    assert!(commit.archived_prefix.is_empty());
    assert_eq!(canonical.len(), 4);
    assert_eq!(
        canonical
            .iter()
            .filter(|m| crate::types::message_content_as_str(&m.content) == Some("已读第一步"))
            .count(),
        1,
        "上一回合的新增不得被再次追加"
    );
}

fn tool_call_message(id: &str) -> Message {
    Message {
        role: "assistant".to_string(),
        content: None,
        reasoning_content: None,
        reasoning_details: None,
        tool_calls: Some(vec![crate::types::ToolCall {
            id: id.to_string(),
            typ: "function".to_string(),
            function: crate::types::FunctionCall {
                name: "read_file".to_string(),
                arguments: "{}".to_string(),
            },
        }]),
        name: None,
        tool_call_id: None,
    }
}

fn tool_result_message(id: &str) -> Message {
    Message {
        role: "tool".to_string(),
        content: Some("ok".to_string().into()),
        reasoning_content: None,
        reasoning_details: None,
        tool_calls: None,
        name: None,
        tool_call_id: Some(id.to_string()),
    }
}

/// 平移越界（压缩吃到了本轮新增段 ⇒ 契约被破坏）时**不得**把边界降到 `0`
/// ——`0` = 「整段历史都是本轮新增」，正是重放故障的形态。
#[test]
fn shift_turn_added_start_guards_against_overrun() {
    // 正常：4 条压缩成 2 条，起点 4 → 2。
    assert_eq!(shift_turn_added_start(4, 4, 2), 2);
    // 无压缩：原样。
    assert_eq!(shift_turn_added_start(3, 3, 3), 3);
    // 越界：按「本轮无新增」（= 压缩后长度）处理，而不是 0。
    assert_eq!(shift_turn_added_start(6, 3, 1), 1);
    assert_eq!(shift_turn_added_start(1, 10, 1), 1);
}

/// 幂等守卫：即便边界被算错（这里故意设到历史中间 = 旧锚点失效的形态），
/// 已写进 canonical 的工具调用也不会被写第二遍。
#[test]
fn turn_writeback_does_not_re_append_committed_tool_calls_when_boundary_is_wrong() {
    let base = vec![
        Message::system_only("system"),
        Message::user_only("请读 README"),
        tool_call_message("call_1"),
        tool_result_message("call_1"),
    ];

    // 仅追加路径。
    let mut canonical = base.clone();
    let mut view = ModelContextView::derive(&canonical);
    view.set_turn_added_start(2);
    assert_eq!(view.append_current_turn_to(&mut canonical), 0);
    assert_eq!(canonical, base);

    // 成功收尾路径（reconcile）。
    let mut canonical = base.clone();
    let mut view = ModelContextView::derive(&canonical);
    view.set_turn_added_start(2);
    let commit = view.commit_current_turn_to(&mut canonical);
    assert_eq!(commit.appended, 0);
    assert_eq!(
        canonical
            .iter()
            .filter(|m| m.tool_call_id.as_deref() == Some("call_1"))
            .count(),
        1
    );
}

/// 幂等守卫**不得**误杀成对的 assistant + 它的 `tool` 响应：两者本来就共享同一个 `tool_call` id
/// （assistant 的 `tool_calls[].id` == tool 的 `tool_call_id`）。回归：把两个 id 混进同一个集合时，
/// 刚写进去的 assistant 会让它自己的 tool 响应被当「重复」丢掉，落盘变成「本轮已被用户中断」占位符。
#[test]
fn turn_writeback_keeps_assistant_and_its_tool_response_with_shared_id() {
    let base = vec![
        Message::system_only("system"),
        Message::user_only("请读 README"),
    ];
    let mut canonical = base.clone();
    let mut view = ModelContextView::derive(&canonical);
    view.messages_mut().push(tool_call_message("call_1"));
    view.messages_mut().push(tool_result_message("call_1"));

    assert_eq!(view.append_current_turn_to(&mut canonical), 2);
    assert_eq!(canonical.len(), 4);
    assert_eq!(canonical[2].tool_calls.as_ref().unwrap()[0].id, "call_1");
    assert_eq!(canonical[3].tool_call_id.as_deref(), Some("call_1"));

    // commit 路径同样两件都在。
    let mut canonical = base.clone();
    let mut view = ModelContextView::derive(&canonical);
    view.messages_mut().push(tool_call_message("call_2"));
    view.messages_mut().push(tool_result_message("call_2"));
    let commit = view.commit_current_turn_to(&mut canonical);
    assert_eq!(commit.appended, 2);
    assert_eq!(canonical.len(), 4);
    assert_eq!(canonical[3].tool_call_id.as_deref(), Some("call_2"));
}
