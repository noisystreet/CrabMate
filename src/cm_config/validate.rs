//! 在 [`super::finalize::finalize`] 前对 `ConfigBuilder` 做显式数值范围校验。
//! 与 `finalize` 中的 `clamp` 区分：**越界则报错**，避免静默截断导致与运维预期不符。

use super::builder::ConfigBuilder;

type U64RangeRow = (&'static str, fn(&ConfigBuilder) -> Option<u64>, u64, u64);
type F64RangeRow = (&'static str, fn(&ConfigBuilder) -> Option<f64>, f64, f64);

fn err_out_of_range(
    key: &str,
    v: impl std::fmt::Display,
    min: impl std::fmt::Display,
    max: impl std::fmt::Display,
) -> String {
    format!(
        "配置错误：{key}={v} 超出允许范围 [{min}, {max}]（请修正 TOML 或对应 CM_* 环境变量；不再静默截断）"
    )
}

/// 闭区间校验；`None` 视为未配置（跳过）。
///
/// 原先是 `check_u64_inclusive` / `check_i64_inclusive` 两份字节级相同的实现（`#1247` 合并）。
/// `check_f64_inclusive` **未并入**：它多一道 `is_finite` 检查，语义不同。
fn check_inclusive<T: PartialOrd + Copy + std::fmt::Display>(
    key: &str,
    v: Option<T>,
    min: T,
    max: T,
) -> Result<(), String> {
    let Some(n) = v else {
        return Ok(());
    };
    if n < min || n > max {
        return Err(err_out_of_range(key, n, min, max));
    }
    Ok(())
}

fn check_f64_inclusive(key: &str, v: Option<f64>, min: f64, max: f64) -> Result<(), String> {
    let Some(n) = v else {
        return Ok(());
    };
    if !n.is_finite() {
        return Err(format!(
            "配置错误：{key}={n} 不是有限浮点数（请修正 TOML 或 CM_TEMPERATURE）"
        ));
    }
    if n < min || n > max {
        return Err(err_out_of_range(key, n, min, max));
    }
    Ok(())
}

/// 拆成多段静态表，降低单函数 `nloc`（`fn-nloc` 棘轮）。
fn u64_range_rows_a1() -> &'static [U64RangeRow] {
    &[
        (
            "max_message_history",
            |b| b.session_ui.max_message_history,
            1,
            // 上界与自检共用一处常量：改上限不会出现「告警建议值被校验拒绝」（#1342）。
            super::context_gates::MAX_MESSAGE_HISTORY_LIMIT,
        ),
        (
            "command_timeout_secs",
            |b| b.command_exec.command_timeout_secs,
            1,
            u64::MAX,
        ),
        (
            "command_max_output_len",
            |b| b.command_exec.command_max_output_len,
            1024,
            8 * 1024 * 1024,
        ),
        ("max_tokens", |b| b.llm_sampling.max_tokens, 256, 32_768),
        (
            "llm_context_tokens",
            |b| b.llm_sampling.llm_context_tokens,
            0,
            10_000_000,
        ),
        (
            "api_timeout_secs",
            |b| b.llm_http_retry.api_timeout_secs,
            1,
            u64::MAX,
        ),
        (
            "api_max_retries",
            |b| b.llm_http_retry.api_max_retries,
            0,
            10,
        ),
        (
            "api_retry_delay_secs",
            |b| b.llm_http_retry.api_retry_delay_secs,
            1,
            u64::MAX,
        ),
        (
            "web_search_timeout_secs",
            |b| b.web_search.web_search_timeout_secs,
            1,
            u64::MAX,
        ),
        (
            "web_search_max_results",
            |b| b.web_search.web_search_max_results,
            1,
            20,
        ),
        (
            "http_fetch_timeout_secs",
            |b| b.http_fetch.http_fetch_timeout_secs,
            1,
            u64::MAX,
        ),
        (
            "http_fetch_max_response_bytes",
            |b| b.http_fetch.http_fetch_max_response_bytes,
            1024,
            4_194_304,
        ),
        (
            "reflection_default_max_rounds",
            |b| b.per_plan_policy.reflection_default_max_rounds,
            1,
            u64::MAX,
        ),
        (
            "plan_rewrite_max_attempts",
            |b| b.per_plan_policy.plan_rewrite_max_attempts,
            1,
            20,
        ),
        (
            "final_plan_semantic_check_max_non_readonly_tools",
            |b| {
                b.per_plan_policy
                    .final_plan_semantic_check_max_non_readonly_tools
            },
            0,
            32,
        ),
        (
            "final_plan_semantic_check_max_tokens",
            |b| b.per_plan_policy.final_plan_semantic_check_max_tokens,
            32,
            1024,
        ),
        (
            "agents_md_max_chars",
            |b| b.agents_md.agents_md_max_chars,
            1024,
            1_000_000,
        ),
        (
            "skills_max_chars",
            |b| b.skills.skills_max_chars,
            1024,
            1_000_000,
        ),
        (
            "tool_message_max_chars",
            |b| b.tool_transcript.tool_message_max_chars,
            1024,
            1_048_576,
        ),
        (
            "agent_tool_stats_window_events",
            |b| b.agent_tool_stats.agent_tool_stats_window_events,
            16,
            65_536,
        ),
        (
            "agent_tool_stats_min_samples",
            |b| b.agent_tool_stats.agent_tool_stats_min_samples,
            1,
            10_000,
        ),
        (
            "agent_tool_stats_max_chars",
            |b| b.agent_tool_stats.agent_tool_stats_max_chars,
            64,
            32_768,
        ),
    ]
}

fn u64_range_rows_a2() -> &'static [U64RangeRow] {
    &[
        (
            "context_char_budget",
            |b| b.context_pipeline.context_char_budget,
            0,
            50_000_000,
        ),
        (
            "context_min_messages_after_system",
            |b| b.context_pipeline.context_min_messages_after_system,
            1,
            128,
        ),
        (
            "context_token_trigger_percent",
            |b| b.context_pipeline.context_token_trigger_percent,
            50,
            95,
        ),
        (
            "context_token_target_percent",
            |b| b.context_pipeline.context_token_target_percent,
            30,
            90,
        ),
        (
            "context_token_safety_margin_tokens",
            |b| b.context_pipeline.context_token_safety_margin_tokens,
            128,
            65_536,
        ),
        (
            "context_summary_trigger_chars",
            |b| b.context_pipeline.context_summary_trigger_chars,
            0,
            50_000_000,
        ),
        (
            "context_summary_tail_messages",
            |b| b.context_pipeline.context_summary_tail_messages,
            4,
            64,
        ),
        (
            "context_summary_max_tokens",
            |b| b.context_pipeline.context_summary_max_tokens,
            256,
            8192,
        ),
        (
            "context_summary_transcript_max_chars",
            |b| b.context_pipeline.context_summary_transcript_max_chars,
            10_000,
            2_000_000,
        ),
        (
            "context_archive_max_rows_per_conversation",
            |b| {
                b.conversation_persistence
                    .context_archive_max_rows_per_conversation
            },
            0,
            10_000_000,
        ),
        (
            "context_archive_codec_min_bytes",
            |b| b.conversation_persistence.context_archive_codec_min_bytes,
            0,
            4_194_304,
        ),
        (
            "health_llm_models_probe_cache_secs",
            |b| b.web_api.health_llm_models_probe_cache_secs,
            5,
            86_400,
        ),
        (
            "web_chat_rate_limit_per_minute",
            |b| b.web_api.web_chat_rate_limit_per_minute,
            0,
            100_000,
        ),
        (
            "web_chat_rate_limit_burst",
            |b| b.web_api.web_chat_rate_limit_burst,
            0,
            100_000,
        ),
        (
            "chat_queue_max_concurrent",
            |b| b.chat_queues_cache.chat_queue_max_concurrent,
            1,
            256,
        ),
        (
            "chat_queue_max_pending",
            |b| b.chat_queues_cache.chat_queue_max_pending,
            1,
            8192,
        ),
        (
            "parallel_readonly_tools_max",
            |b| b.chat_queues_cache.parallel_readonly_tools_max,
            1,
            256,
        ),
        (
            "read_file_turn_cache_max_entries",
            |b| b.chat_queues_cache.read_file_turn_cache_max_entries,
            0,
            4096,
        ),
        (
            "readonly_tool_ttl_cache_secs",
            |b| b.chat_queues_cache.readonly_tool_ttl_cache_secs,
            0,
            3600,
        ),
        (
            "readonly_tool_ttl_cache_max_entries",
            |b| b.chat_queues_cache.readonly_tool_ttl_cache_max_entries,
            1,
            4096,
        ),
        (
            "test_result_cache_max_entries",
            |b| b.chat_queues_cache.test_result_cache_max_entries,
            1,
            512,
        ),
        (
            "session_workspace_changelist_max_chars",
            |b| {
                b.session_workspace_changelist
                    .session_workspace_changelist_max_chars
            },
            0,
            500_000,
        ),
        (
            "sync_default_tool_sandbox_docker_timeout_secs",
            |b| {
                b.sync_tool_sandbox
                    .sync_default_tool_sandbox_docker_timeout_secs
            },
            1,
            u64::MAX,
        ),
        (
            "agent_memory_file_max_chars",
            |b| b.context_bootstrap_inject.agent_memory_file_max_chars,
            256,
            500_000,
        ),
        (
            "living_docs_inject_max_chars",
            |b| b.context_bootstrap_inject.living_docs_inject_max_chars,
            0,
            500_000,
        ),
        (
            "living_docs_file_max_each_chars",
            |b| b.context_bootstrap_inject.living_docs_file_max_each_chars,
            0,
            500_000,
        ),
        (
            "project_profile_inject_max_chars",
            |b| b.context_bootstrap_inject.project_profile_inject_max_chars,
            0,
            500_000,
        ),
        (
            "project_dependency_brief_inject_max_chars",
            |b| {
                b.context_bootstrap_inject
                    .project_dependency_brief_inject_max_chars
            },
            0,
            500_000,
        ),
        (
            "tool_call_explain_min_chars",
            |b| b.tool_call_explain.tool_call_explain_min_chars,
            1,
            256,
        ),
        (
            "tool_call_explain_max_chars",
            |b| b.tool_call_explain.tool_call_explain_max_chars,
            1,
            4000,
        ),
    ]
}

fn u64_range_rows_b() -> &'static [U64RangeRow] {
    &[
        (
            "long_term_memory_max_entries",
            |b| b.long_term_memory.long_term_memory_max_entries,
            1,
            100_000,
        ),
        (
            "long_term_memory_inject_max_chars",
            |b| b.long_term_memory.long_term_memory_inject_max_chars,
            256,
            500_000,
        ),
        (
            "long_term_memory_top_k",
            |b| b.long_term_memory.long_term_memory_top_k,
            1,
            64,
        ),
        (
            "long_term_memory_max_chars_per_chunk",
            |b| b.long_term_memory.long_term_memory_max_chars_per_chunk,
            256,
            32_000,
        ),
        (
            "long_term_memory_min_chars_to_index",
            |b| b.long_term_memory.long_term_memory_min_chars_to_index,
            0,
            4096,
        ),
        (
            "long_term_memory_default_ttl_secs",
            |b| b.long_term_memory.long_term_memory_default_ttl_secs,
            0,
            365 * 86400 * 10,
        ),
        (
            "mcp_tool_timeout_secs",
            |b| b.mcp_client.mcp_tool_timeout_secs,
            1,
            u64::MAX,
        ),
        (
            "codebase_semantic_max_file_bytes",
            |b| b.codebase_semantic.codebase_semantic_max_file_bytes,
            4096,
            4 * 1024 * 1024,
        ),
        (
            "codebase_semantic_chunk_max_chars",
            |b| b.codebase_semantic.codebase_semantic_chunk_max_chars,
            256,
            16_000,
        ),
        (
            "codebase_semantic_top_k",
            |b| b.codebase_semantic.codebase_semantic_top_k,
            1,
            64,
        ),
        (
            "codebase_semantic_query_max_chunks",
            |b| b.codebase_semantic.codebase_semantic_query_max_chunks,
            0,
            2_000_000,
        ),
        (
            "codebase_semantic_rebuild_max_files",
            |b| b.codebase_semantic.codebase_semantic_rebuild_max_files,
            1,
            100_000,
        ),
        (
            "codebase_semantic_fts_top_n",
            |b| b.codebase_semantic.codebase_semantic_fts_top_n,
            1,
            10_000,
        ),
        (
            "codebase_semantic_hybrid_semantic_pool",
            |b| b.codebase_semantic.codebase_semantic_hybrid_semantic_pool,
            1,
            10_000,
        ),
        (
            "tool_registry_http_fetch_wall_timeout_secs",
            |b| {
                b.tool_registry_policy
                    .tool_registry_http_fetch_wall_timeout_secs
            },
            1,
            86_400,
        ),
        (
            "tool_registry_http_request_wall_timeout_secs",
            |b| {
                b.tool_registry_policy
                    .tool_registry_http_request_wall_timeout_secs
            },
            1,
            86_400,
        ),
    ]
}

fn validate_u64_table(b: &ConfigBuilder) -> Result<(), String> {
    for &(key, get, lo, hi) in u64_range_rows_a1() {
        check_inclusive(key, get(b), lo, hi)?;
    }
    for &(key, get, lo, hi) in u64_range_rows_a2() {
        check_inclusive(key, get(b), lo, hi)?;
    }
    for &(key, get, lo, hi) in u64_range_rows_b() {
        check_inclusive(key, get(b), lo, hi)?;
    }
    Ok(())
}

fn validate_f64_table(b: &ConfigBuilder) -> Result<(), String> {
    const ROWS: &[F64RangeRow] = &[
        ("temperature", |b| b.llm_sampling.temperature, 0.0, 2.0),
        (
            "agent_tool_stats_warn_below_success_ratio",
            |b| b.agent_tool_stats.agent_tool_stats_warn_below_success_ratio,
            0.0,
            1.0,
        ),
        (
            "codebase_semantic_hybrid_alpha",
            |b| b.codebase_semantic.codebase_semantic_hybrid_alpha,
            0.0,
            1.0,
        ),
    ];
    for &(key, get, lo, hi) in ROWS {
        check_f64_inclusive(key, get(b), lo, hi)?;
    }
    Ok(())
}

fn validate_parallel_wall_timeouts(b: &ConfigBuilder) -> Result<(), String> {
    for (k, v) in &b
        .tool_registry_policy
        .tool_registry_parallel_wall_timeout_secs
    {
        if *v < 1 || *v > 86_400 {
            return Err(err_out_of_range(
                &format!("tool_registry.parallel_wall_timeout_secs[{k}]"),
                *v,
                1,
                86_400,
            ));
        }
    }
    Ok(())
}

fn validate_tool_call_explain_char_range(b: &ConfigBuilder) -> Result<(), String> {
    if let Some(ref min_c) = b.tool_call_explain.tool_call_explain_min_chars
        && let Some(ref max_c) = b.tool_call_explain.tool_call_explain_max_chars
        && max_c < min_c
    {
        return Err(format!(
            "配置错误：tool_call_explain_max_chars({max_c}) 小于 tool_call_explain_min_chars({min_c})"
        ));
    }
    Ok(())
}

/// 对 `finalize` 中会 `clamp` 的字段做前置校验；`None` 表示使用默认，跳过。
pub(super) fn validate_builder_numeric_ranges(b: &ConfigBuilder) -> Result<(), String> {
    validate_u64_table(b)?;
    check_inclusive("llm_seed", b.llm_sampling.llm_seed, i64::MIN, i64::MAX)?;
    validate_f64_table(b)?;
    validate_parallel_wall_timeouts(b)?;
    validate_background_job_ranges(b)?;
    validate_tool_retry_ranges(b)?;
    validate_tool_call_explain_char_range(b)?;
    Ok(())
}

/// 工具失败透明重试数值范围（与 `finalize.rs` 的 clamp 一致，越界直接报错而非静默钳制）。
fn validate_tool_retry_ranges(b: &ConfigBuilder) -> Result<(), String> {
    let p = &b.tool_registry_policy;
    let entries: [(&str, Option<u64>, std::ops::RangeInclusive<u64>); 2] = [
        (
            "tool_retry_max_attempts",
            p.tool_registry_tool_retry_max_attempts,
            1..=5,
        ),
        (
            "tool_retry_backoff_ms",
            p.tool_registry_tool_retry_backoff_ms,
            0..=10_000,
        ),
    ];
    for (key, value, range) in entries {
        if let Some(v) = value
            && !range.contains(&v)
        {
            return Err(err_out_of_range(
                &format!("tool_registry.{key}"),
                v,
                *range.start(),
                *range.end(),
            ));
        }
    }
    Ok(())
}

/// 后台工具任务数值范围（与 `finalize.rs` 的 clamp 一致，越界直接报错而非静默钳制）。
fn validate_background_job_ranges(b: &ConfigBuilder) -> Result<(), String> {
    let p = &b.tool_registry_policy;
    let entries: [(&str, Option<u64>, std::ops::RangeInclusive<u64>); 6] = [
        (
            "background_job_max_concurrent",
            p.tool_registry_background_job_max_concurrent,
            1..=256,
        ),
        (
            "background_job_max_queued",
            p.tool_registry_background_job_max_queued,
            0..=10_000,
        ),
        (
            "background_job_ttl_secs",
            p.tool_registry_background_job_ttl_secs,
            1..=604_800,
        ),
        (
            "background_job_result_grace_secs",
            p.tool_registry_background_job_result_grace_secs,
            0..=86_400,
        ),
        (
            "background_job_max_entries",
            p.tool_registry_background_job_max_entries,
            1..=10_000,
        ),
        (
            "background_job_output_buffer_bytes",
            p.tool_registry_background_job_output_buffer_bytes,
            4096..=16_777_216,
        ),
    ];
    for (key, value, range) in entries {
        if let Some(v) = value
            && !range.contains(&v)
        {
            return Err(err_out_of_range(
                &format!("tool_registry.{key}"),
                v,
                *range.start(),
                *range.end(),
            ));
        }
    }
    Ok(())
}
