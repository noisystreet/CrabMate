use futures_util::stream::{self, StreamExt};
use log::{info, warn};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tracing::Instrument;

use crate::agent::agent_turn::execute::{ParallelPrefetchParams, ToolExecutionHost};
use crate::agent::agent_turn::policy::{ToolPolicyEarlyDenyParams, tool_policy_early_deny_message};

use crate::agent::agent_turn::{CrabmateParallelToolDispatch, ParallelHttpFetchParams};
use crate::cm_tool_result::error_text;
use crate::config::AgentConfig;
use crate::memory::long_term_memory::LongTermMemoryRuntime;
use crate::tool_registry;
use crate::tool_registry::{HandlerId, HandlerLookupTable, ToolRunOutcome, ToolRuntime};
use crate::types::{Message, ToolCall};
use crate::workspace::changelist::WorkspaceChangelist;

use super::batch_dispatch::emit_tool_batch_result;
use super::{
    ExecuteToolsBatchOutcome, ExecuteToolsCommonCtx, PARALLEL_READONLY_TOOL_BATCH_SEQ,
    abort_tool_batch_if_sse_closed, dedup_readonly_tool_calls_count, emit_timeline_log_sse,
    emit_tool_call_summary_sse, trace_parallel_tool_child_span,
};

/// 只读并行路径独有字段（与 [`ExecuteToolsCommonCtx`] 对齐切片）。
struct ParallelUniqueBatchParts<'a> {
    tool_calls: &'a [ToolCall],
    cfg: &'a Arc<AgentConfig>,
    effective_working_dir: &'a std::path::Path,
    read_file_turn_cache: Option<Arc<crate::read_file_turn_cache::ReadFileTurnCache>>,
    workspace_changelist: Option<&'a Arc<WorkspaceChangelist>>,
    web_tool_ctx: Option<&'a dyn crate::cm_approval::ApprovalBroker>,
    step_executor_constraint: Option<crate::agent::plan_artifact::PlanStepExecutorKind>,
    tools_defs_hint: Arc<Vec<crate::types::Tool>>,
    turn_allow: Option<&'a HashSet<String>>,
    /// 本回合权限能力快照（early-deny 用）；`None` 不额外限制。
    permission: Option<&'a dyn crate::cm_agent::permission::PolicyEngine>,
    long_term_memory: Option<Arc<LongTermMemoryRuntime>>,
    long_term_memory_scope_id: Option<String>,
    tracing_chat_turn: Option<Arc<crate::observability::TracingChatTurn>>,
    handler_lookup: HandlerLookupTable,
    sync_default_sandbox_backend: Arc<dyn crate::tool_sandbox::SyncDefaultSandboxBackend>,
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
}

fn parallel_readonly_log_batch_start(
    tool_calls: &[ToolCall],
    dedup_count: usize,
    parallel_max: usize,
) {
    info!(
        target: super::LOG_TARGET,
        "并行执行工具批 count={} unique={} max_parallel={}（只读 SyncDefault + http_fetch + web_search；构建锁类除外）",
        tool_calls.len(),
        dedup_count,
        parallel_max
    );
}

fn parallel_readonly_turn_replay_batch(
    tool_calls: &[ToolCall],
    parallel_batch_id: &str,
    dedup_count: usize,
    parallel_max: usize,
) {
    crate::turn_replay_dump::append_turn_replay_event_json_if_configured(
        "tool_batch_started",
        "parallel_readonly_batch",
        Some(&serde_json::json!({
            "phase": "tool_execution",
            "execution_mode": "parallel_readonly_batch",
            "parallel_batch_id": parallel_batch_id,
            "tool_call_count": tool_calls.len(),
            "dedup_count": dedup_count,
            "parallel_max": parallel_max,
        })),
    );
}

async fn parallel_prefetch_approval_failures(
    tool_calls: &[ToolCall],
    cfg: &Arc<AgentConfig>,
    web_tool_ctx: Option<&dyn crate::cm_approval::ApprovalBroker>,
    handler_lookup: &HandlerLookupTable,
    permission: Option<&dyn crate::cm_agent::permission::PolicyEngine>,
) -> HashMap<(String, String), String> {
    let host = CrabmateParallelToolDispatch;
    host.prefetch_parallel_approval_failures(ParallelPrefetchParams {
        tool_calls,
        cfg,
        web_tool_ctx,
        handler_lookup,
        permission,
    })
    .await
}

/// 并行只读批里哪个执行通道要单独走 `dispatch_parallel_http_fetch` 预取路径。
///
/// 只有 `HttpFetch` 需要：它的审批 / 前缀闸门得在并发之前**预取**，其余通道一律走通用
/// `dispatch_tool_call`。判定写成穷尽 `match`（**刻意不用 `_`**）：新增 `HandlerId` 变体时
/// 这里编译失败，强制作者显式决定它走预取还是通用路径，而不是被兜底臂静默吞掉。
fn parallel_dispatch_needs_http_prefetch(id: HandlerId) -> bool {
    match id {
        HandlerId::HttpFetch => true,
        HandlerId::Workflow
        | HandlerId::Delegate
        | HandlerId::RunCommand
        | HandlerId::TerminalSession
        | HandlerId::WebSearch
        | HandlerId::HttpRequest
        | HandlerId::SyncDefault => false,
    }
}

async fn parallel_collect_unique_results(
    parts: ParallelUniqueBatchParts<'_>,
    prefetch_failures: HashMap<(String, String), String>,
    parallel_max: usize,
) -> HashMap<(String, String), ToolRunOutcome> {
    let ParallelUniqueBatchParts {
        tool_calls,
        cfg,
        effective_working_dir,
        read_file_turn_cache,
        workspace_changelist,
        web_tool_ctx,
        step_executor_constraint,
        tools_defs_hint,
        turn_allow,
        permission,
        long_term_memory,
        long_term_memory_scope_id,
        tracing_chat_turn,
        handler_lookup,
        sync_default_sandbox_backend,
        cancel,
    } = parts;

    let wd_root = effective_working_dir.to_path_buf();
    let mut seen_keys: HashSet<(String, String)> = HashSet::with_capacity(tool_calls.len());
    let mut unique_futs = Vec::new();
    for tc in tool_calls {
        let key = (tc.function.name.clone(), tc.function.arguments.clone());
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        let wd = wd_root.clone();
        let prefetch_err = prefetch_failures.get(&key).cloned();
        let cfg = Arc::clone(cfg);
        let tools_defs_hint = Arc::clone(&tools_defs_hint);
        let rfc = read_file_turn_cache.clone();
        let wcl = workspace_changelist.cloned();
        let ltm = long_term_memory.clone();
        let ltm_scope = long_term_memory_scope_id.clone();
        let name = tc.function.name.clone();
        let args = tc.function.arguments.clone();
        let tc_owned = tc.clone();
        let tool_call_id_for_trace = tc.id.clone();
        let tracing_turn_parallel = tracing_chat_turn.clone();
        let hl = handler_lookup.clone();
        let sb = Arc::clone(&sync_default_sandbox_backend);
        let cancel_flag = cancel.clone();
        let handler_id = hl.id_for(name.as_str());
        let constraint = step_executor_constraint;
        unique_futs.push(async move {
            if let Some(err) = prefetch_err {
                return (name, args, ToolRunOutcome::failed(err, None));
            }
            if let Some(denied) = tool_policy_early_deny_message(&ToolPolicyEarlyDenyParams {
                cfg: cfg.as_ref(),
                name: name.as_str(),
                step_executor_constraint: constraint,
                tools_defs: tools_defs_hint.as_slice(),
                turn_allow,
                permission,
            }) {
                return (name, args, ToolRunOutcome::failed(denied, None));
            }
            let wall_secs =
                crate::tool_registry::parallel_tool_wall_timeout_secs(cfg.as_ref(), name.as_str());
            let name_timeout = name.clone();
            let args_timeout = args.clone();
            let name_for_log = name.clone();
            let args_for_log = args.clone();
            let name_for_return = name.clone();
            let args_for_return = args.clone();
            let parallel_span = trace_parallel_tool_child_span(
                tracing_turn_parallel.as_ref(),
                &tool_call_id_for_trace,
            );
            let span_for_enter = parallel_span.clone();
            let work = async move {
                let _parallel_guard = span_for_enter.enter();
                info!(
                    target: super::LOG_TARGET,
                    "并行工具开始 tool={} args_preview={}",
                    name_for_log,
                    crate::redact::tool_arguments_preview_for_log(&args_for_log)
                );
                let t_tool = Instant::now();
                let outcome = if parallel_dispatch_needs_http_prefetch(handler_id) {
                    CrabmateParallelToolDispatch::dispatch_parallel_http_fetch(
                        ParallelHttpFetchParams {
                            cfg: &cfg,
                            args: &args,
                            effective_working_dir: wd.as_path(),
                            read_file_turn_cache: rfc.clone(),
                            workspace_changelist: wcl.clone(),
                            long_term_memory: ltm.clone(),
                            long_term_memory_scope_id: ltm_scope.clone(),
                        },
                    )
                    .await
                } else {
                    let mut workspace_changed_local = false;
                    let runtime = ToolRuntime {
                        workspace_changed: &mut workspace_changed_local,
                        ctx: web_tool_ctx,
                    };
                    let mut host = CrabmateParallelToolDispatch;
                    host.dispatch_tool_call(
                        name.as_str(),
                        tool_registry::DispatchToolParams {
                            // 并行只读批：子 Agent 委托**永久拒绝**（子回合不是无副作用操作）。
                            delegation: Default::default(),
                            runtime,
                            call: tool_registry::DispatchToolCall {
                                name: &name,
                                args: &args,
                                tc: &tc_owned,
                            },
                            workspace: tool_registry::DispatchToolWorkspace {
                                effective_working_dir: wd.as_path(),
                                workspace_is_set: true,
                                workspace_changelist: wcl.clone(),
                            },
                            policy: tool_registry::DispatchToolPolicy {
                                cfg: &cfg,
                                turn_allow,
                                handler_lookup: &hl,
                                sync_default_sandbox_backend: &sb,
                                permission,
                            },
                            obs: tool_registry::DispatchToolObs {
                                sse_out_tx: None,
                                sse_control_mirror: None,
                                cancel: cancel_flag,
                                // 并行只读批不含 `run_command`；后台任务仅串行路径开放。
                                tool_jobs: None,
                            },
                            memory: tool_registry::DispatchToolMemory {
                                read_file_turn_cache: rfc.clone(),
                                long_term_memory: ltm.clone(),
                                long_term_memory_scope_id: ltm_scope.clone(),
                                mcp_turn: None,
                            },
                        },
                    )
                    .await
                };
                info!(
                    target: super::LOG_TARGET,
                    "并行工具完成 tool={} args_preview={} elapsed_ms={}",
                    name_for_log,
                    crate::redact::tool_arguments_preview_for_log(&args_for_return),
                    t_tool.elapsed().as_millis()
                );
                (name_for_return, args_for_return, outcome)
            }
            .instrument(parallel_span);
            match tokio::time::timeout(Duration::from_secs(wall_secs), work).await {
                Ok(triple) => triple,
                Err(_) => {
                    warn!(
                        target: super::LOG_TARGET,
                        "并行工具墙上时钟超时 tool={} args_preview={} wall_secs={}",
                        name_timeout,
                        crate::redact::tool_arguments_preview_for_log(&args_timeout),
                        wall_secs
                    );
                    (
                        name_timeout,
                        args_timeout,
                        parallel_tool_timeout_outcome(wall_secs),
                    )
                }
            }
        });
    }
    let unique_outcomes: Vec<(String, String, ToolRunOutcome)> = stream::iter(unique_futs)
        .buffer_unordered(parallel_max)
        .collect()
        .await;
    unique_outcomes
        .into_iter()
        .map(|(n, a, r)| ((n, a), r))
        .collect()
}

/// 并行只读批墙钟超时的结构化结论。
///
/// 正文与 `dispatch.rs` 的墙钟超时**逐字同形**（都带 `错误：` 前缀）。这不是风格问题：
/// ④ 级收紧成「只认前缀」后，不带前缀的裸正文会被判**成功**（`run_command.rs` 里
/// 「已知残余漏判」那条测试讲的正是这一类）。故正文与结构化结论同时给，
/// 任一条路径单独生效都不会误判。
fn parallel_tool_timeout_outcome(wall_secs: u64) -> ToolRunOutcome {
    ToolRunOutcome::failed(
        format!(
            "{}：工具执行超时（{} 秒）",
            error_text::ERROR_PREFIX,
            wall_secs
        ),
        Some("timeout".to_string()),
    )
}

struct ParallelEmitOrderedParams<'a> {
    tool_calls: &'a [ToolCall],
    result_by_name_args: &'a HashMap<(String, String), ToolRunOutcome>,
    parallel_batch_id_ref: &'a str,
    per_coord: &'a mut crate::agent::per_coord::PerCoordinator,
    messages: &'a mut Vec<Message>,
    cfg: &'a Arc<AgentConfig>,
    tool_outcome_recorder: &'a Arc<crate::tool_stats::ToolOutcomeRecorder>,
    control: crate::agent::agent_turn::TurnControlSink<'a>,
}

async fn parallel_emit_tool_starts(
    tool_calls: &[ToolCall],
    cfg: &AgentConfig,
    messages: &[Message],
    control: &crate::agent::agent_turn::TurnControlSink<'_>,
    permission: Option<&dyn crate::cm_agent::permission::PolicyEngine>,
) -> ExecuteToolsBatchOutcome {
    let out = control.out;
    let sse_mirror_ref = control.sse_control_mirror.as_ref();
    let sse_encoder = control.sse_encoder.as_ref();

    for tc in tool_calls {
        if abort_tool_batch_if_sse_closed(
            out,
            "SSE sender closed before parallel tool batch, aborting execution",
            sse_encoder,
        )
        .await
        {
            return ExecuteToolsBatchOutcome::AbortedSse;
        }
        emit_tool_call_summary_sse(
            out,
            sse_mirror_ref,
            cfg,
            tc.id.as_str(),
            &tc.function.name,
            &tc.function.arguments,
            messages,
            sse_encoder,
            permission,
        )
        .await;
        emit_timeline_log_sse(
            out,
            sse_mirror_ref,
            "tool_step_started",
            tc.function.name.clone(),
            Some(format!(
                "args={}",
                crate::redact::tool_arguments_preview_for_sse(&tc.function.arguments)
            )),
            "execute_tools::timeline tool_step_started",
            sse_encoder,
        )
        .await;
    }
    ExecuteToolsBatchOutcome::Finished
}

async fn parallel_emit_ordered_tool_results(
    p: ParallelEmitOrderedParams<'_>,
) -> ExecuteToolsBatchOutcome {
    let ParallelEmitOrderedParams {
        tool_calls,
        result_by_name_args,
        parallel_batch_id_ref,
        per_coord,
        messages,
        cfg,
        tool_outcome_recorder,
        control,
    } = p;

    let out = control.out;
    let sse_encoder = control.sse_encoder.as_ref();

    for tc in tool_calls {
        if abort_tool_batch_if_sse_closed(
            out,
            "SSE sender closed during parallel tool batch, aborting remainder",
            sse_encoder,
        )
        .await
        {
            return ExecuteToolsBatchOutcome::AbortedSse;
        }
        let key = (tc.function.name.clone(), tc.function.arguments.clone());
        // 去重表里没有该键（理论上不会发生）时退回空正文 + 未知成败，与接线前一致。
        let (cached, cached_facts) = match result_by_name_args.get(&key) {
            Some(o) => (o.output.clone(), o.facts()),
            None => (
                String::new(),
                crate::cm_tool_result::ToolOutcomeFacts::unknown(),
            ),
        };
        emit_tool_batch_result(
            super::batch_dispatch::EmitToolBatchResultParams {
                messages,
                per_coord,
                cfg,
                tool_outcome_recorder,
                control: control.clone(),
                name: &tc.function.name,
                args: &tc.function.arguments,
                id: &tc.id,
                result: cached,
                facts: cached_facts,
                reflection_inject: None,
                execution_mode: "parallel_readonly_batch",
                parallel_batch_id: Some(parallel_batch_id_ref),
            },
            sse_encoder,
        )
        .await;
    }
    ExecuteToolsBatchOutcome::Finished
}

/// 只读可并行批：去重后 `spawn_blocking` + 限并发，再按原 `tool_calls` 顺序回写 SSE / messages。
pub(super) async fn execute_tools_parallel(
    ctx: ExecuteToolsCommonCtx<'_>,
) -> ExecuteToolsBatchOutcome {
    let ExecuteToolsCommonCtx {
        tool_calls,
        per_coord,
        messages,
        env,
        read_file_turn_cache,
        workspace_changelist,
        control,
        cancel,
        web_tool_ctx,
        mcp_turn: _,
        request_chrome_trace: _,
        step_executor_constraint,
        turn_allow,
        long_term_memory,
        long_term_memory_scope_id,
        tracing_chat_turn,
        request_audit: _,
        tool_outcome_recorder,
        handler_lookup,
        sync_default_sandbox_backend,
        readonly_tool_ttl_cache: _,
        tool_job_registry: _,
        permission,
    } = ctx;

    let sandbox_backend = Arc::clone(&sync_default_sandbox_backend);

    let tools_defs_hint = Arc::new(env.tools_defs.to_vec());

    let dedup_count = dedup_readonly_tool_calls_count(tool_calls);
    let parallel_max = env.cfg.chat_queues_cache.parallel_readonly_tools_max.max(1);
    parallel_readonly_log_batch_start(tool_calls, dedup_count, parallel_max);

    let parallel_batch_id = format!(
        "prb-{}",
        PARALLEL_READONLY_TOOL_BATCH_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    parallel_readonly_turn_replay_batch(
        tool_calls,
        parallel_batch_id.as_str(),
        dedup_count,
        parallel_max,
    );
    let parallel_batch_id_ref = parallel_batch_id.as_str();

    if matches!(
        parallel_emit_tool_starts(
            tool_calls,
            env.cfg.as_ref(),
            messages,
            &control,
            Some(permission)
        )
        .await,
        ExecuteToolsBatchOutcome::AbortedSse
    ) {
        return ExecuteToolsBatchOutcome::AbortedSse;
    }

    let prefetch_failures = parallel_prefetch_approval_failures(
        tool_calls,
        env.cfg,
        web_tool_ctx,
        &handler_lookup,
        Some(permission),
    )
    .await;

    let result_by_name_args = parallel_collect_unique_results(
        ParallelUniqueBatchParts {
            tool_calls,
            cfg: env.cfg,
            effective_working_dir: env.effective_working_dir,
            read_file_turn_cache,
            workspace_changelist,
            web_tool_ctx,
            step_executor_constraint,
            tools_defs_hint,
            turn_allow,
            permission: Some(permission),
            long_term_memory,
            long_term_memory_scope_id,
            tracing_chat_turn,
            handler_lookup,
            sync_default_sandbox_backend: sandbox_backend.clone(),
            cancel,
        },
        prefetch_failures,
        parallel_max,
    )
    .await;

    parallel_emit_ordered_tool_results(ParallelEmitOrderedParams {
        tool_calls,
        result_by_name_args: &result_by_name_args,
        parallel_batch_id_ref,
        per_coord,
        messages,
        cfg: env.cfg,
        tool_outcome_recorder: &tool_outcome_recorder,
        control,
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FunctionCall;

    /// 并行批墙钟超时：结构化判失败，且正文带 `错误：` 前缀（文本反推也判失败）。
    ///
    /// 接线前这条正文是裸「工具执行超时（N 秒）」，④ 级收紧后会被判**成功**——
    /// 于是超时的并行工具在 SSE / stats / replay 里全记成 ok。本测试同时钉住两条路。
    #[test]
    fn parallel_tool_timeout_fails_by_both_sources() {
        let outcome = parallel_tool_timeout_outcome(7);
        assert!(!outcome.ok, "超时必须判失败");
        assert_eq!(outcome.error_code.as_deref(), Some("timeout"));
        assert!(
            outcome.output.starts_with(error_text::ERROR_PREFIX),
            "正文需带 `错误：` 前缀：{}",
            outcome.output
        );
        let reparsed = crate::cm_tool_result::parse_tool_output("read_file", &outcome.output);
        assert!(!reparsed.ok, "退化为文本反推时也必须判失败");
        assert_eq!(reparsed.error_code.as_deref(), Some("timeout"));
    }

    /// 「哪些执行通道走并行预取」的判定要覆盖 `HandlerId` 的每个变体。
    ///
    /// 新变体的**编译期**兜底在 `parallel_dispatch_needs_http_prefetch` 的穷尽 `match` 里；
    /// 本用例再钉住期望值，防止判定被改成 `matches!(..)` 或语义反转而无人察觉——
    /// 两条 dispatch 分支本身要真发 HTTP、难以单测，把判定与执行分离才可测。
    #[test]
    fn only_http_fetch_uses_the_parallel_prefetch_path() {
        let cases = [
            (HandlerId::HttpFetch, true),
            (HandlerId::WebSearch, false),
            (HandlerId::SyncDefault, false),
            (HandlerId::Workflow, false),
            (HandlerId::Delegate, false),
            (HandlerId::RunCommand, false),
            (HandlerId::TerminalSession, false),
            (HandlerId::HttpRequest, false),
        ];
        for (id, want) in cases {
            assert_eq!(
                parallel_dispatch_needs_http_prefetch(id),
                want,
                "通道 {id:?} 的并行预取判定不符"
            );
        }
    }

    fn tool_call(id: &str, name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            typ: "function".to_string(),
            function: FunctionCall {
                name: name.to_string(),
                arguments: arguments.to_string(),
            },
        }
    }

    #[tokio::test]
    async fn parallel_batch_emits_all_tool_starts_before_result_collection() {
        let cfg = crate::config::load_config(None).expect("embedded default config");
        let calls = vec![
            tool_call("tc-a", "read_file", r#"{"path":"a.txt"}"#),
            tool_call("tc-b", "list_dir", r#"{"path":"."}"#),
        ];
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let control = crate::agent::agent_turn::TurnControlSink {
            out: Some(&tx),
            sse_encoder: crate::sse::default_encoder(),
            sse_control_mirror: None,
        };

        let outcome = parallel_emit_tool_starts(&calls, &cfg, &[], &control, None).await;

        assert_eq!(outcome, ExecuteToolsBatchOutcome::Finished);
        let mut emitted = String::new();
        while let Ok(line) = rx.try_recv() {
            emitted.push_str(&line);
            emitted.push('\n');
        }
        let first = emitted
            .find(r#""toolCallId":"tc-a""#)
            .expect("first tool declaration");
        let second = emitted
            .find(r#""toolCallId":"tc-b""#)
            .expect("second tool declaration");
        assert!(first < second);
        assert!(emitted.contains(r#""type":"TOOL_CALL_START""#));
        assert!(!emitted.contains(r#""type":"TOOL_CALL_RESULT""#));
    }
}
