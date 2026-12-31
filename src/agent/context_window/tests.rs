use super::*;

/// 验收辅助：摘要正文是否覆盖给定锚点（路径/错误串等）。
fn context_summary_covers_anchors(summary: &str, anchors: &[&str]) -> bool {
    anchors
        .iter()
        .all(|a| !a.is_empty() && summary.contains(*a))
}

/// 探针（`#1386` L2 出站修复的配套）：**摘要 transcript 不得包含尾部注入**。
///
/// 出站侧自 `is_excluded_from_vendor_body` 起会放行暂停任务摘要与续跑指令，因此必须确认
/// 它们不会被摘要请求“抄进”长期摘要文本。安全性来自两点，本用例一起钉住：
/// ① [`build_transcript_middle`] 只取 `messages[1..len-tail]`，而注入位于尾部；
/// ② 调用方 `requested_tail` 经 `clamp(4, 64)` 并对齐完整回合组 ⇒ 尾部至少保留 4 条。
///
/// 若将来把注入挪到中段、或把 tail 放宽到 0，本用例会红。
#[test]
fn summary_transcript_excludes_tail_injections() {
    let mut messages = vec![Message::system_only("s")];
    for i in 0..8 {
        messages.push(Message::user_only(format!("u{i}")));
    }
    // 真实 prepare 也是「retain 旧条 + push 新条」⇒ 注入位于最末。
    messages.push(Message::user_server_injection(
        crate::cm_types::CRABMATE_PAUSED_TASK_NAME,
        "PAUSED_TASK_SECRET_MARKER",
    ));

    let transcript =
        build_transcript_middle(&messages, 4, 100_000).expect("消息足够多时应产出 transcript");
    assert!(
        !transcript.contains("PAUSED_TASK_SECRET_MARKER"),
        "尾部注入不得进入摘要 transcript：{transcript}"
    );
    // 反向断言：中段真实内容确实被纳入，否则上一条是空转
    assert!(
        transcript.contains("u3"),
        "中段真实消息应在 transcript 内：{transcript}"
    );
}

#[test]
fn budget_pressure_tightens_sync_pipeline_char_budget() {
    let mut cfg = crate::config::load_config(None).expect("embed default");
    cfg.context_pipeline.context_char_budget = 20_000;
    cfg.session_ui.max_message_history = 100;
    cfg.tool_transcript.tool_message_max_chars = 1_000_000;
    cfg.llm_sampling.llm_context_tokens = 0;
    cfg.turn_budget.max_turn_tokens = 100;

    let budget = crate::agent::turn_budget::TurnBudgetCounter::new_shared();
    budget.record_estimated_tokens(75);

    let mut loose = vec![Message::system_only("s")];
    let mut tight = loose.clone();
    for i in 0..30 {
        let m = Message::user_only(format!("u{i}: {}", "x".repeat(800)));
        loose.push(m.clone());
        tight.push(m);
    }
    prepare_messages_before_model_call_sync(&mut loose, &cfg);
    prepare_messages_before_model_call_sync_with_budget(&mut tight, &cfg, Some(&budget));
    assert!(
        tight.len() <= loose.len(),
        "budget pressure should trim at least as aggressively"
    );
}

/// 只读 dry-run 入口（旁路提问）：把输入 token 收敛到窗口内，但**不**触发 LLM 摘要，
/// 也不写 canonical / 归档 / artifact（该入口无 store 参数，落盘由调用方另择，属结构性保证）。
#[tokio::test]
async fn readonly_entry_bounds_tokens_without_summary_or_persistence() {
    let mut cfg = crate::config::load_config(None).expect("embed default");
    cfg.llm_sampling.llm_context_tokens = 4_096;
    cfg.llm_sampling.max_tokens = 512;
    // 让同步字符/条数裁剪不先行兜底，从而真实检验「token 预算压缩」路径。
    cfg.session_ui.max_message_history = 1_000;
    cfg.context_pipeline.context_char_budget = 1_000_000;
    cfg.tool_transcript.tool_message_max_chars = 1_000_000;
    cfg.context_pipeline.context_summary_trigger_chars = 0;

    let mut messages = vec![Message::system_only("sys")];
    for turn in 0..30 {
        messages.push(Message::user_only(format!(
            "u{turn}: {}",
            "x".repeat(1_500)
        )));
        messages.push(Message::assistant_only(format!("a{turn}")));
    }
    let budget = crate::agent::context_compaction::ContextTokenBudget::from_config(&cfg)
        .expect("token budget enabled");
    let before =
        crate::agent::context_compaction::estimate_final_request_tokens(&cfg, &messages, &[], None);
    assert!(before.used_input_tokens > budget.trigger_tokens);

    let delta = prepare_readonly_model_messages(&cfg, &mut messages, &[], None, None)
        .await
        .expect("readonly entry");

    assert!(!delta.summarized, "只读入口不得触发 LLM 摘要");
    assert!(delta.summary_tail_kept.is_none());
    assert_eq!(delta.summary_removed_prefix.removed, 0);
    assert!(delta.compaction.token_triggered);
    assert!(delta.compaction.removed_turn_groups > 0);
    assert!(
        delta.compaction.after.used_input_tokens < before.used_input_tokens,
        "只读入口应实际收缩输入: before={} after={}",
        before.used_input_tokens,
        delta.compaction.after.used_input_tokens
    );
    assert!(
        delta.compaction.after.used_input_tokens <= budget.max_input_tokens,
        "只读入口必须把输入 token 收敛到窗口内: after={} max_input={}",
        delta.compaction.after.used_input_tokens,
        budget.max_input_tokens
    );
}

/// ADR §9.2 item7：`/btw` 只读入口**默认不触发 LLM 摘要**——`context_btw_summary_enabled`
/// 内嵌默认关闭；「端到端不落盘」由入口签名结构性保证（无 store 参数，操作的是调用方克隆）。
#[test]
fn btw_readonly_summary_flag_defaults_off() {
    let cfg = crate::config::load_config(None).expect("embed default");
    assert!(
        !cfg.context_pipeline.context_btw_summary_enabled,
        "context_btw_summary_enabled 默认必须为 false（btw 默认不触发摘要）"
    );
}

#[test]
fn summary_tail_starts_at_complete_turn_group_boundary() {
    let mut messages = vec![Message::system_only("s")];
    for turn in 0..4 {
        messages.push(Message::user_only(format!("u{turn}")));
        messages.push(Message::assistant_only(format!("a{turn}")));
        messages.push(Message::assistant_only(format!("done{turn}")));
    }
    let tail = complete_turn_group_tail_len(&messages, 4).expect("four complete groups");
    let start = messages.len() - tail;
    assert_eq!(messages[start].role, "user");
    assert_eq!(
        crate::types::message_content_as_str(&messages[start].content),
        Some("u2")
    );
}

#[test]
fn format_context_summary_user_replaces_placeholders() {
    let out = format_context_summary_user(
        "上限 {max_tokens}\n---\n{transcript}\n---",
        512,
        "user: 修 src/foo.rs\nerror: E0308",
    );
    assert!(out.contains("512"));
    assert!(out.contains("src/foo.rs"));
    assert!(out.contains("E0308"));
    assert!(!out.contains("{max_tokens}"));
    assert!(!out.contains("{transcript}"));
}

#[test]
fn format_context_summary_user_accepts_max_chars_alias() {
    let out = format_context_summary_user("n={max_chars}\n{transcript}", 256, "path.rs");
    assert!(out.contains("n=256"));
    assert!(out.contains("path.rs"));
}

#[test]
fn format_context_summary_user_appends_when_transcript_placeholder_missing() {
    let out = format_context_summary_user("只有骨架无占位", 128, "crates/demo/src/path_bug.rs");
    assert!(out.contains("只有骨架无占位"));
    assert!(out.contains("crates/demo/src/path_bug.rs"));
    assert!(out.contains("对话记录："));
}

#[test]
fn loaded_summary_prompts_require_retention_and_structure() {
    let cfg = crate::config::load_config(None).expect("embed default");
    let sys = &cfg.context_pipeline.context_summary_system;
    for needle in ["必须保留", "禁止编造", "关键路径", "错误信息", "未决"] {
        assert!(
            sys.contains(needle),
            "context_summary_system missing `{needle}`"
        );
    }
    let user_t = &cfg.context_pipeline.context_summary_user_template;
    for needle in [
        "## 目标",
        "## 已完成",
        "## 未决",
        "## 关键路径与错误",
        "{transcript}",
    ] {
        assert!(
            user_t.contains(needle),
            "context_summary_user_template missing `{needle}`"
        );
    }
    assert!(
        user_t.contains("{max_tokens}") || user_t.contains("{max_chars}"),
        "user template should mention a length placeholder"
    );
}

#[test]
fn side_messages_embed_fixture_transcript_anchors() {
    let cfg = crate::config::load_config(None).expect("embed default");
    let transcript = concat!(
        "user: 修复 crates/demo/src/path_bug.rs 的类型错误\n",
        "assistant: [tool_calls] read_file({\"path\":\"crates/demo/src/path_bug.rs\"})\n",
        "tool: error[E0308]: mismatched types in path_bug.rs\n",
    );
    let msgs = build_context_summary_side_messages(&cfg, transcript);
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, "system");
    assert_eq!(msgs[1].role, "user");
    let user = crate::types::message_content_as_str(&msgs[1].content).unwrap_or("");
    assert!(
        context_summary_covers_anchors(
            user,
            &[
                "crates/demo/src/path_bug.rs",
                "error[E0308]",
                "## 目标",
                "## 关键路径与错误",
            ]
        ),
        "summary side user must carry transcript anchors and skeleton; got:\n{user}"
    );
}

#[test]
fn fixture_good_summary_covers_path_and_error() {
    // 文档化验收：合格摘要须保留路径与错误锚点（供日后接 mock LLM 评测复用）。
    let good = concat!(
        "## 目标\n修复 path_bug 类型错误\n\n",
        "## 已完成\nread_file crates/demo/src/path_bug.rs\n\n",
        "## 未决\n尚未 patch\n\n",
        "## 关键路径与错误\ncrates/demo/src/path_bug.rs；error[E0308]: mismatched types\n",
    );
    assert!(context_summary_covers_anchors(
        good,
        &["crates/demo/src/path_bug.rs", "error[E0308]"]
    ));
    let bad = "## 目标\n修个文件\n\n## 关键路径与错误\n某个源码里类型不对\n";
    assert!(!context_summary_covers_anchors(
        bad,
        &["crates/demo/src/path_bug.rs", "error[E0308]"]
    ));
}

#[test]
fn apply_llm_summary_writes_named_injection_and_keeps_tail() {
    let mut messages = vec![
        Message::system_only("sys"),
        Message::user_only("old-1"),
        Message::assistant_only("a1"),
        Message::user_only("tail-user"),
        Message::assistant_only("tail-a"),
    ];
    apply_llm_summary_to_messages(&mut messages, 2, "要点：修了 path_bug");
    assert_eq!(messages[0].role, "system");
    assert!(crate::types::is_context_summary_injection(&messages[1]));
    assert_eq!(
        messages[1].name.as_deref(),
        Some(crate::types::CRABMATE_CONTEXT_SUMMARY_NAME)
    );
    assert!(!crate::types::user_message_counts_for_branch_truncation(
        &messages[1]
    ));
    assert_eq!(messages.len(), 4);
    assert_eq!(
        crate::types::message_content_as_str(&messages[2].content),
        Some("tail-user")
    );
    let snap = crate::types::filter_messages_for_web_client_snapshot(&messages);
    assert!(
        snap.iter()
            .all(|m| !crate::types::is_context_summary_injection(m))
    );
    assert!(
        snap.iter()
            .any(|m| crate::types::message_content_as_str(&m.content) == Some("tail-user"))
    );
    let vendor = crate::types::messages_for_api_stripping_reasoning_skip_ui_separators(
        &messages, false, false,
    );
    assert!(
        vendor
            .iter()
            .any(crate::types::is_context_summary_injection),
        "summary must still go to the vendor"
    );
}

#[test]
fn legacy_unnamed_summary_prefix_stays_persisted_and_hidden() {
    let legacy = Message::user_only(format!(
        "{}\n旧会话无 name",
        crate::types::CONTEXT_SUMMARY_INJECTION_CONTENT_PREFIX
    ));
    assert!(crate::types::is_context_summary_injection(&legacy));
    assert!(!crate::types::user_message_counts_for_branch_truncation(
        &legacy
    ));
    let mut v = vec![Message::user_only("真实"), legacy.clone()];
    crate::types::strip_orchestration_injected_users_for_conversation_store(&mut v);
    assert_eq!(v.len(), 2);
    assert_eq!(
        crate::types::filter_messages_for_web_client_snapshot(&v).len(),
        1
    );
}

/// §9.2 多回合夹具：真实回合计序为「先 push 本轮 user 进 canonical → derive → 同步裁剪/估算
/// → token 预算压缩 → push assistant → `commit_current_turn_to`」。无 LLM 摘要（默认 btw/同步
/// 路径），归档恒为被移出的原文前缀（§3.8）。
fn multi_turn_cfg() -> AgentConfig {
    let mut cfg = crate::config::load_config(None).expect("embed default");
    cfg.llm_sampling.llm_context_tokens = 4_096;
    cfg.llm_sampling.max_tokens = 512;
    cfg.context_pipeline.context_token_safety_margin_tokens = 128;
    cfg.context_pipeline.context_token_trigger_percent = 50;
    cfg.context_pipeline.context_token_target_percent = 40;
    // 关闭条数 / 字符裁剪，确保 token 预算压缩是唯一驱动。
    cfg.session_ui.max_message_history = 100_000;
    cfg.tool_transcript.tool_message_max_chars = 1_000_000;
    cfg.context_pipeline.context_char_budget = 0;
    cfg.context_pipeline.context_summary_trigger_chars = 0;
    cfg
}

/// 单回合步进：返回 (本轮压缩前输入 token, 被移出 canonical 的归档前缀)。
fn run_multi_turn_once(
    cfg: &AgentConfig,
    canonical: &mut Vec<Message>,
    turn: usize,
) -> (u32, Vec<Message>) {
    canonical.push(Message::user_only(format!(
        "u{turn}: {}",
        "x".repeat(2_000)
    )));
    let mut view = crate::agent::model_context_view::ModelContextView::derive(canonical);
    let len_before = view.messages().len();
    let (_pipeline, before) =
        sync_trim_and_estimate_before(cfg, view.messages_mut(), &[], None, None);
    let report = finalize_token_budget_compaction(
        cfg,
        view.messages_mut(),
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: false,
            summary_tail_kept: None,
        },
    );
    view.shift_turn_added_start_after_compaction(len_before);
    view.messages_mut()
        .push(Message::assistant_only(format!("a{turn}")));
    let commit = view.commit_current_turn_to(canonical);
    assert!(commit.archived_artifacts.is_empty());
    (report.before.used_input_tokens, commit.archived_prefix)
}

/// §9.2 item1：跨回合收敛 —— 持续触发压缩后，`before_tokens` 不随回合数无界回升。
#[test]
fn multi_turn_compaction_converges_before_tokens() {
    let cfg = multi_turn_cfg();
    let budget =
        crate::agent::context_compaction::ContextTokenBudget::from_config(&cfg).expect("budget");
    let turns = 12usize;
    let mut canonical = vec![Message::system_only("sys")];
    let mut before_tokens: Vec<u32> = Vec::new();
    for turn in 0..turns {
        let (before, _archived) = run_multi_turn_once(&cfg, &mut canonical, turn);
        before_tokens.push(before);
    }
    assert!(
        before_tokens.iter().any(|&t| t > budget.trigger_tokens),
        "夹具应至少触发一次压缩: {before_tokens:?}"
    );
    let per_turn = before_tokens[1].saturating_sub(before_tokens[0]);
    assert!(per_turn > 0, "单回合自然增量应为正: {before_tokens:?}");
    let cap = budget.trigger_tokens + 2 * per_turn;
    for (turn, &before) in before_tokens.iter().enumerate() {
        assert!(
            before <= cap,
            "回合 {turn} 的 before_tokens={before} 超过收敛上界 {cap}（trigger={}, per_turn={per_turn}）: {before_tokens:?}",
            budget.trigger_tokens
        );
    }
}

/// §9.2 item2：canonical 封顶 —— 长会话（≥50 回合）后 canonical 条数稳定在阈值量级，不再单调增长。
#[test]
fn multi_turn_compaction_caps_canonical_length() {
    let cfg = multi_turn_cfg();
    let turns = 60usize;
    let mut canonical = vec![Message::system_only("sys")];
    let mut canonical_lens: Vec<usize> = Vec::new();
    for turn in 0..turns {
        let (_before, _archived) = run_multi_turn_once(&cfg, &mut canonical, turn);
        canonical_lens.push(canonical.len());
    }
    // 未压缩时 canonical.len() == 1 + 2*turns；压缩后应远小于该量级。
    let uncompressed = 1 + 2 * turns;
    let peak = *canonical_lens.iter().max().expect("non-empty");
    assert!(
        peak < turns,
        "canonical 峰值 {peak} 应远小于未压缩规模 {uncompressed}: {canonical_lens:?}"
    );
    // 后半程不再单调增长（稳定在阈值量级）。
    let mid = canonical_lens[turns / 2];
    assert!(
        canonical_lens[turns - 1] <= mid + 4,
        "canonical 后段应稳定: mid={mid} last={}: {canonical_lens:?}",
        canonical_lens[turns - 1]
    );
}

/// §9.2 item10：结构性不变式 —— 「归档 ∪ canonical 原文 = 完整原始历史」逐字成立。
#[test]
fn archive_union_canonical_preserves_full_original_history() {
    let cfg = multi_turn_cfg();
    let turns = 20usize;
    let mut canonical = vec![Message::system_only("sys")];
    let mut archive: Vec<Message> = Vec::new();
    let mut pushed: Vec<Message> = Vec::new();
    for turn in 0..turns {
        let user = Message::user_only(format!("u{turn}: {}", "x".repeat(2_000)));
        let (before, archived) = run_multi_turn_once(&cfg, &mut canonical, turn);
        pushed.push(user);
        // run_multi_turn_once 内部已追加本轮 assistant；此处补记原文序列。
        pushed.push(Message::assistant_only(format!("a{turn}")));
        let _ = before;
        archive.extend(archived);
    }
    assert!(
        !archive.is_empty(),
        "长会话应产生归档前缀: canonical.len()={}",
        canonical.len()
    );
    assert_eq!(canonical[0].role, "system");
    let mut combined = archive;
    combined.extend_from_slice(&canonical[1..]);
    assert_eq!(
        combined, pushed,
        "归档 ∪ canonical[1..] 应与完整原始历史逐字一致"
    );
}

/// 尾部底线取「摘要**实际**保留条数」而非配置值：实际更大时不许删到配置值。
///
/// 夹具须落在「保护后剩余仍在输入硬上限内」的窄区间，否则第 2 级会放开尾部保护、
/// 两种 tail 都被删到最近两整组，就没有可比性了。
#[test]
fn finalize_uses_actual_summary_tail_as_group_removal_floor() {
    let mut cfg = crate::config::load_config(None).expect("embed default");
    cfg.llm_sampling.llm_context_tokens = 32_768;
    cfg.llm_sampling.max_tokens = 512;
    cfg.context_pipeline.context_token_safety_margin_tokens = 2_048;
    cfg.context_pipeline.context_summary_tail_messages = 4;
    let bulky = |tag: &str| -> String {
        (0..350)
            .map(|i| format!("第{i}行 {tag} 内容 value_{i}\n"))
            .collect()
    };
    let build = || {
        let mut messages = vec![Message::system_only("system")];
        for turn in 0..8 {
            messages.push(Message::user_only(bulky(&format!("turn{turn}"))));
            messages.push(Message::assistant_only("answer"));
        }
        messages
    };

    let mut with_actual_tail = build();
    let before = crate::agent::context_compaction::estimate_final_request_tokens(
        &cfg,
        &with_actual_tail,
        &[],
        None,
    );
    let actual_tail = finalize_token_budget_compaction(
        &cfg,
        &mut with_actual_tail,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: false,
            summary_tail_kept: Some(12),
        },
    );

    let mut with_config_tail = build();
    let before = crate::agent::context_compaction::estimate_final_request_tokens(
        &cfg,
        &with_config_tail,
        &[],
        None,
    );
    let config_tail = finalize_token_budget_compaction(
        &cfg,
        &mut with_config_tail,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: false,
            summary_tail_kept: Some(4),
        },
    );

    assert!(
        config_tail.removed_turn_groups > actual_tail.removed_turn_groups,
        "实际尾部更大时应删得更少: actual={} config={}",
        actual_tail.removed_turn_groups,
        config_tail.removed_turn_groups
    );
    assert!(
        with_actual_tail.len() >= 12,
        "摘要实际保留的 12 条不应被删: {}",
        with_actual_tail.len()
    );
}

/// #1327：同步管道保留最近组的完整 `tool` 正文——即使它远超 `tool_message_max_chars`。
#[test]
fn sync_pipeline_keeps_newest_tool_group_body() {
    let mut cfg = multi_turn_cfg();
    cfg.tool_transcript.tool_message_max_chars = 4_096;
    let huge = "y".repeat(200_000);
    // `tool` 必须紧跟 `assistant(tool_calls)`，否则会被管道的孤立剔除先删掉。
    let mut messages = vec![
        Message::system_only("sys"),
        Message::user_only("u0"),
        Message::assistant_tool_calls(vec![crate::cm_types::ToolCall::function(
            "c1".to_string(),
            "run_command".to_string(),
            "{}".to_string(),
        )]),
        Message::tool_result("c1", huge.clone()),
    ];
    let _ = sync_trim_and_estimate_before(&cfg, &mut messages, &[], None, None);
    let kept = crate::cm_types::message_content_as_str(&messages[3].content)
        .map(|s| s.chars().count())
        .unwrap_or(0);
    assert_eq!(kept, huge.chars().count(), "最新组正文应保持完整");
}

/// #1327 兜底：已删到最近组仍超硬上限时，才允许压最近组。
#[test]
fn newest_tool_group_is_compressed_only_as_last_resort() {
    let mut cfg = multi_turn_cfg();
    cfg.tool_transcript.tool_message_max_chars = 4_096;
    let huge = "y".repeat(200_000);
    // `tool` 必须紧跟 `assistant(tool_calls)`，否则会被管道的孤立剔除先删掉。
    let mut messages = vec![
        Message::system_only("sys"),
        Message::user_only("u0"),
        Message::assistant_tool_calls(vec![crate::cm_types::ToolCall::function(
            "c1".to_string(),
            "run_command".to_string(),
            "{}".to_string(),
        )]),
        Message::tool_result("c1", huge.clone()),
    ];
    let (_pipeline, before) = sync_trim_and_estimate_before(&cfg, &mut messages, &[], None, None);
    let report = finalize_token_budget_compaction(
        &cfg,
        &mut messages,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: false,
            summary_tail_kept: None,
        },
    );
    let kept = crate::cm_types::message_content_as_str(&messages[3].content)
        .map(|s| s.chars().count())
        .unwrap_or(0);
    assert!(kept < huge.chars().count(), "超硬上限时应兜底压缩最近组");
    let budget =
        crate::agent::context_compaction::ContextTokenBudget::from_config(&cfg).expect("budget");
    assert!(
        report.after.used_input_tokens <= budget.max_input_tokens,
        "兜底后应回到硬上限内：{} > {}",
        report.after.used_input_tokens,
        budget.max_input_tokens
    );
}

/// #1347 S2：只读旁路与主路径的压缩**决策**来自同一个 policy。
///
/// 两入口本来就共用执行体（`compact_messages_to_token_budget` → `finalize_token_budget_compaction`），
/// 这条断言把「决策同源」钉成可执行的形式：同输入下动作序列一致、删组数与删条数逐项相同，
/// 且报告的 `token_triggered` 就来自 policy（没有任何一处再自己算一遍）。
#[tokio::test]
async fn readonly_entry_uses_the_same_compaction_plan_as_main_path() {
    let mut cfg = crate::config::load_config(None).expect("embed default");
    cfg.llm_sampling.llm_context_tokens = 4_096;
    cfg.llm_sampling.max_tokens = 512;
    cfg.session_ui.max_message_history = 1_000;
    cfg.context_pipeline.context_char_budget = 1_000_000;
    cfg.tool_transcript.tool_message_max_chars = 1_000_000;
    cfg.context_pipeline.context_summary_trigger_chars = 0;

    let build = || {
        let mut messages = vec![Message::system_only("sys")];
        for turn in 0..30 {
            messages.push(Message::user_only(format!(
                "u{turn}: {}",
                "x".repeat(1_500)
            )));
            messages.push(Message::assistant_only(format!("a{turn}")));
        }
        messages
    };

    let mut readonly = build();
    let before =
        crate::agent::context_compaction::estimate_final_request_tokens(&cfg, &readonly, &[], None);
    let plan = crate::agent::context_compaction::policy::plan_compaction(
        &crate::agent::context_compaction::policy::CompactionProbe {
            budget: crate::agent::context_compaction::ContextTokenBudget::from_config(&cfg),
            before,
            current: before,
            min_tail_messages: 0,
        },
    );
    assert_eq!(
        plan.kinds(),
        vec!["degrade_old_tool_bodies", "trim_turn_groups_to"],
        "该夹具应触发两级释放"
    );

    let delta = prepare_readonly_model_messages(&cfg, &mut readonly, &[], None, None)
        .await
        .expect("readonly entry");
    assert_eq!(delta.compaction.token_triggered, plan.token_triggered);

    // 主路径同输入：走 `finalize_token_budget_compaction`，决策与结果必须与只读入口一致。
    let mut main = build();
    let main_before =
        crate::agent::context_compaction::estimate_final_request_tokens(&cfg, &main, &[], None);
    let report = finalize_token_budget_compaction(
        &cfg,
        &mut main,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before: main_before,
            summarized_for_token_budget: false,
            summary_tail_kept: None,
        },
    );
    assert_eq!(report.token_triggered, plan.token_triggered);
    assert_eq!(
        report.removed_turn_groups, delta.compaction.removed_turn_groups,
        "同输入下两入口的删组数必须相同"
    );
    assert_eq!(
        report.removed_messages, delta.compaction.removed_messages,
        "同输入下两入口的删条数必须相同"
    );
    assert_eq!(main, readonly, "压完之后的模型视图也应逐条相同");
}

/// #1233 v3：纯删组（未做 LLM 摘要）时注入一条临时 `system`；摘要路径与无事件都不注入。
#[test]
fn context_notice_reports_group_removal_but_not_summary_path() {
    let mut cfg = crate::config::load_config(None).expect("embed default");
    cfg.llm_sampling.llm_context_tokens = 4_096;
    cfg.llm_sampling.max_tokens = 512;
    // 让同步字符 / 条数裁剪不先行兜底，真实走 token 预算的删组路径。
    cfg.session_ui.max_message_history = 1_000;
    cfg.context_pipeline.context_char_budget = 1_000_000;
    cfg.tool_transcript.tool_message_max_chars = 1_000_000;
    cfg.context_pipeline.context_summary_trigger_chars = 0;

    let build = || {
        let mut messages = vec![Message::system_only("sys")];
        for turn in 0..30 {
            messages.push(Message::user_only(format!(
                "u{turn}: {}",
                "x".repeat(1_500)
            )));
            messages.push(Message::assistant_only(format!("a{turn}")));
        }
        messages
    };
    let system_text = |m: &[Message]| -> String {
        m.iter()
            .find(|x| x.role == "system")
            .and_then(|x| match &x.content {
                Some(crate::cm_types::MessageContent::Text(t)) => Some(t.clone()),
                _ => None,
            })
            .unwrap_or_default()
    };

    // ① 纯删组 → 注入一条，且 `system.name` 可识别
    let mut messages = build();
    let before =
        crate::agent::context_compaction::estimate_final_request_tokens(&cfg, &messages, &[], None);
    let report = finalize_token_budget_compaction(
        &cfg,
        &mut messages,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: false,
            summary_tail_kept: None,
        },
    );
    assert!(report.removed_turn_groups > 0, "夹具应触发删组");
    let body = system_text(&messages);
    assert!(
        body.contains("已压缩"),
        "纯删组应在 system 留一行提示：{body}"
    );
    assert!(
        body.contains(&report.removed_turn_groups.to_string()),
        "{body}"
    );
    // 提示写进已有 system，**不新增消息**：视图必须仍是「canonical 的删减」
    assert_eq!(
        messages.iter().filter(|m| m.role == "system").count(),
        1,
        "不得新增 system 消息"
    );

    // ② 幂等：再压一轮，旧提示被剔除，不累积
    let before =
        crate::agent::context_compaction::estimate_final_request_tokens(&cfg, &messages, &[], None);
    finalize_token_budget_compaction(
        &cfg,
        &mut messages,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: false,
            summary_tail_kept: None,
        },
    );
    assert_eq!(
        system_text(&messages).matches("context: 已压缩").count(),
        1,
        "提示不得跨轮累积：{}",
        system_text(&messages)
    );

    // ③ 摘要路径不重复提示：`[较早对话已摘要…]` 已经告诉过模型
    let mut summarized = build();
    let before = crate::agent::context_compaction::estimate_final_request_tokens(
        &cfg,
        &summarized,
        &[],
        None,
    );
    let report = finalize_token_budget_compaction(
        &cfg,
        &mut summarized,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: true,
            summary_tail_kept: None,
        },
    );
    assert!(report.removed_turn_groups > 0, "夹具应触发删组");
    assert!(
        !system_text(&summarized).contains("已压缩"),
        "摘要路径不应再注入提示：{}",
        system_text(&summarized)
    );

    // ④ 无事件 → 什么都不注入（否则每轮改 system 会废前缀缓存）
    let mut small = vec![Message::system_only("sys"), Message::user_only("u")];
    let before =
        crate::agent::context_compaction::estimate_final_request_tokens(&cfg, &small, &[], None);
    let report = finalize_token_budget_compaction(
        &cfg,
        &mut small,
        FinalizeTokenBudgetCompactionParams {
            tools: &[],
            model_override: None,
            before,
            summarized_for_token_budget: false,
            summary_tail_kept: None,
        },
    );
    assert_eq!(report.removed_turn_groups, 0, "小上下文不该删组");
    assert_eq!(small.len(), 2, "无压缩时不得注入任何消息");
}

/// #1686 P0-2（决策 D2）：删组提示的措辞**由能力派生**——当前没有回灌工具，就不得承诺「可回灌」。
///
/// 将来补了回灌工具（follow-up）时，把 [`ARCHIVE_RECALL_TOOL`] 改成 `Some("工具名")`，
/// 这里的断言会一起提醒你把工具名与措辞对齐。
#[test]
fn removed_groups_notice_derives_from_recall_capability() {
    let without = removed_groups_notice(None, 3, 1_000, 400);
    // 字节级钉住生产文案：`format!` 里的续行（`\` + 换行）若哪天多/少一个空格，这里立刻红。
    assert_eq!(
        without,
        "context: 已压缩 3 组历史（before 1000 → after 400 tokens）；被移出的原文已不在当前上下文里",
    );
    assert!(
        !without.contains("回灌") && !without.contains("取回") && !without.contains("可用"),
        "没有回灌能力时不得承诺：{without}"
    );

    let with = removed_groups_notice(Some("context_recall"), 3, 1_000, 400);
    assert!(
        with.contains("context_recall") && with.contains("取回"),
        "有能力时要指向工具名：{with}"
    );
    // 生产路径用的就是这个判据：它若是 `Some(…)`，上面「不得承诺」的断言会先红，
    // 提醒你把这条测试与 `docs/design/context_trimming_scheme.md` §5.2 一起改。
    assert_eq!(
        removed_groups_notice(ARCHIVE_RECALL_TOOL, 3, 1_000, 400),
        without,
        "生产文案应等于「无回灌能力」这一支"
    );
}

/// 预算提示只在**跨档**那一次出现（70% → 90%），同档内不重复。
#[test]
fn budget_notice_tier_fires_only_on_crossing() {
    let mut cfg = crate::config::load_config(None).expect("embed default");
    cfg.turn_budget.max_turn_tokens = 100;
    let budget = crate::agent::turn_budget::TurnBudgetCounter::new_shared();

    budget.record_estimated_tokens(50);
    assert_eq!(
        budget.claim_budget_notice_tier(&cfg.turn_budget),
        None,
        "50% 不该提示"
    );
    budget.record_estimated_tokens(25); // 75%
    assert_eq!(
        budget.claim_budget_notice_tier(&cfg.turn_budget),
        Some(70),
        "跨 70% 应提示一次"
    );
    assert_eq!(
        budget.claim_budget_notice_tier(&cfg.turn_budget),
        None,
        "同档内不重复提示"
    );
    budget.record_estimated_tokens(20); // 95%
    assert_eq!(
        budget.claim_budget_notice_tier(&cfg.turn_budget),
        Some(90),
        "跨 90% 应再提示一次"
    );
    assert_eq!(
        budget.claim_budget_notice_tier(&cfg.turn_budget),
        None,
        "90% 档内不重复"
    );
}

/// #1233 v3 一致性地板：提示行写完后，`after` 仍是「本回合用了多少」的唯一来源
/// （`ContextCompactionReport::input_usage().estimated` 取的就是它，`context_trim` 与
/// `GET /status` 同源），且必须等于对注入后 `messages` 的重新估算——否则用量会与实际请求脱节。
#[test]
fn notice_keeps_turn_input_usage_as_the_single_source() {
    let cfg = crate::config::load_config(None).expect("embed default");
    let mut messages = vec![Message::system_only("sys"), Message::user_only("u")];
    let mut compaction = crate::agent::context_compaction::ContextCompactionReport {
        after: crate::agent::context_compaction::estimate_final_request_tokens(
            &cfg,
            &messages,
            &[],
            None,
        ),
        ..Default::default()
    };
    let before_notice = compaction.after.used_input_tokens;

    append_context_notice_line(
        &cfg,
        &mut messages,
        &mut compaction,
        &[],
        None,
        "context: 测试提示行（仅占位）",
    );

    assert_eq!(
        compaction.after,
        crate::agent::context_compaction::estimate_final_request_tokens(&cfg, &messages, &[], None),
        "注入后 after 必须等于对注入后 messages 的重新估算，否则 context_trim 会偏小"
    );
    assert_eq!(
        compaction.after,
        compaction.input_usage().estimated,
        "TurnInputUsage.estimated 必须直接取自 after（单一来源，不得各自重算）"
    );
    assert!(
        compaction.after.used_input_tokens >= before_notice,
        "提示行本身占 token，after 不应变小：{before_notice} → {}",
        compaction.after.used_input_tokens
    );
}
