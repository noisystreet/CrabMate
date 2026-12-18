//! Web `POST /chat` JSON 队列任务执行体（从 `worker/mod.rs` 拆出以降低单文件行数）。

use std::sync::Arc;

use log::{debug, error, info};
use tokio::sync::oneshot;

use crate::agent::agent_turn::AgentTurnJobOutcomeKind;
use crate::types::Message;

use super::super::stream_finish::{
    PostTurnWebPrepareParams, load_saved_revision, post_turn_web_prepare_and_save,
};
use super::super::{ChatJsonJobFailure, WebChatJobEnvelope};
use super::JobOutcome;
use super::prelude::{PreparedTurnParams, prepare_queued_turn};
use crate::chat_job_queue::auto_resume::{
    AutoResumeCtx, auto_resume_switched_on, maybe_auto_resume_next_turn,
};

/// `run_json_queued_job` 入参（[`WebChatJobEnvelope`] + JSON oneshot）。
pub(super) struct JsonQueuedJobParams {
    pub(super) envelope: WebChatJobEnvelope,
    pub(super) reply_tx: oneshot::Sender<Result<Vec<Message>, ChatJsonJobFailure>>,
}

pub(super) async fn run_json_queued_job(p: JsonQueuedJobParams) -> JobOutcome {
    let JsonQueuedJobParams { envelope, reply_tx } = p;
    let job_id = envelope.job_id;
    info!(
        target: "crabmate",
        "chat json 任务开始执行 job_id={}",
        job_id
    );
    debug!(
        target: "crabmate",
        "chat json 执行上下文 job_id={} message_count={} last_user_preview={}",
        job_id,
        envelope.messages.len(),
        crate::redact::last_user_message_preview_for_log(&envelope.messages)
    );

    // 前置解析（配置 / 角色 / 工具 / 权限 / executor / per-flight）与 SSE 路径共用同一份。
    let prepared = prepare_queued_turn(PreparedTurnParams {
        envelope: &envelope,
        queue_deps: envelope.queue_deps.as_ref(),
    })
    .await;

    let WebChatJobEnvelope {
        queue_deps,
        app,
        conversation_id,
        mut messages,
        expected_revision,
        request_agent_role,
        request_session_mode,
        request_permission_level,
        work_dir,
        workspace_is_set,
        temperature_override,
        seed_override,
        llm_override,
        executor_llm_override,
        readonly_tool_ttl_cache_secs,
        github_token,
        client_sse_protocol,
        request_audit,
        request_id,
        ..
    } = envelope;

    // `#1386` L2 C 步：本回合是否由**自动续跑**发起。必须在 `request_audit` 被 move 进
    // `TurnRequest` 之前取（续跑入队时把 source 设成 `auto_resume`）。
    let from_auto_resume = request_audit.is_auto_resume();
    // `#1386` L2 C 步：暂停信号回传口。**JSON 路径也必须接**——续跑回合本身就走 JSON 队列
    // （`auto_resume::submit_resumed_turn` → `try_submit_json`），不接的话第二跳的触发点不存在，
    // 链条只能续一跳，`autonomy_max_autonomous_turns > 1` 永不生效。
    let paused_reason_sink: std::sync::Arc<
        std::sync::Mutex<Option<crate::cm_agent::task_state::TaskPauseReason>>,
    > = std::sync::Arc::new(std::sync::Mutex::new(None));

    let r = queue_deps
        .turn_runner
        .run(crate::TurnRequest::web(
            crate::RunAgentTurnSharedInputs {
                client: &queue_deps.client,
                api_key: prepared.api_key_turn.as_str(),
                cfg: &prepared.cfg_turn,
                tools: prepared.tools_for_job.as_slice(),
            },
            crate::RunAgentTurnSession {
                messages: &mut messages,
                effective_working_dir: &work_dir,
                workspace_is_set,
            },
            crate::AgentTurnLlmOverrides {
                temperature_override,
                model_override: prepared.client_model_override,
                use_executor_model: false,
                executor_model_override: prepared.executor_model_override,
                executor_api_base: prepared.executor_api_base,
                executor_api_key: prepared.executor_api_key,
                seed_override,
            },
            // 留一份强引用：它让条目在 `/status` 里活到收尾结束（#1380）。
            Arc::clone(&prepared.flight),
            crate::WebTurnInputs {
                job_id,
                conversation_id: conversation_id.as_str(),
                request_id,
                request_audit: std::sync::Arc::new(request_audit),
                process_handles: Arc::clone(&app.process_handles),
                permission: prepared.permission,
                long_term_memory: queue_deps.long_term_memory.clone(),
                turn_allowed_tool_names: prepared.turn_allow,
                tool_job_registry: Some(std::sync::Arc::clone(&app.tool_job_registry)),
                endpoint: crate::WebTurnEndpoint::Json {
                    paused_reason_sink: Some(std::sync::Arc::clone(&paused_reason_sink)),
                },
            },
        ))
        .await;
    let fin = finish_json_queued_job_after_turn(
        r,
        JsonTurnFinishParams {
            reply_tx,
            job_id,
            app: &app,
            queue_deps: queue_deps.as_ref(),
            cfg_snap: &prepared.cfg_snap,
            conversation_id: &conversation_id,
            messages: &mut messages,
            expected_revision,
            request_agent_role: request_agent_role.as_deref(),
            request_session_mode: request_session_mode.as_deref(),
            request_permission_level: request_permission_level.as_deref(),
        },
    )
    .await;

    // `#1455` C 步：预算暂停后的自动续跑。与流式收尾同一时序（判据 5：状态定稿之后才排后续动作）——
    // `saved_revision` 是**写回后**的 revision，续跑入队的 `expected_revision` 因此必然命中 CAS；
    // 预算暂停走 `Err` 时它是 `None`，由 `maybe_auto_resume_next_turn` 补一次部分落盘。
    let paused_reason = paused_reason_sink.lock().ok().and_then(|g| *g);
    maybe_auto_resume_next_turn(AutoResumeCtx {
        queue_deps: &queue_deps,
        app: &app,
        cfg_snap: &prepared.cfg_snap,
        conversation_id: conversation_id.as_str(),
        paused_reason,
        saved_revision: fin.saved_revision,
        cancelled: fin.cancelled,
        messages: &mut messages,
        expected_revision,
        job_id,
        from_auto_resume,
        request_agent_role: request_agent_role.as_deref(),
        request_session_mode: request_session_mode.as_deref(),
        request_permission_level: request_permission_level.as_deref(),
        work_dir: work_dir.as_path(),
        workspace_is_set,
        temperature_override,
        seed_override,
        llm_override,
        executor_llm_override,
        readonly_tool_ttl_cache_secs,
        github_token,
        client_sse_protocol,
    })
    .await;

    JobOutcome::Json {
        ok: fin.ok,
        cancelled: fin.cancelled,
        err: fin.err,
    }
}

struct JsonTurnFinishParams<'a> {
    reply_tx: oneshot::Sender<Result<Vec<Message>, ChatJsonJobFailure>>,
    job_id: u64,
    app: &'a crate::context::web_state_facet::WebChatJobAppFacet,
    queue_deps: &'a super::super::WebChatQueueDeps,
    cfg_snap: &'a Arc<crate::config::AgentConfig>,
    conversation_id: &'a str,
    messages: &'a mut Vec<Message>,
    expected_revision: Option<u64>,
    request_agent_role: Option<&'a str>,
    request_session_mode: Option<&'a str>,
    request_permission_level: Option<&'a str>,
}

/// [`finish_json_queued_job_after_turn`] 的结果（含续跑入队要用的新 revision）。
struct JsonTurnFinishOutcome {
    ok: bool,
    cancelled: bool,
    err: Option<String>,
    /// `#1386` L2 C 步：落盘成功后的**新** revision（入队续跑必须用它，否则一开跑就
    /// `CONVERSATION_CONFLICT`）。回合失败 / 落盘冲突恒 `None`。
    saved_revision: Option<u64>,
}

async fn finish_json_queued_job_after_turn(
    r: Result<crate::turn_runner::TurnOutcome, crate::agent::agent_turn::RunAgentTurnError>,
    p: JsonTurnFinishParams<'_>,
) -> JsonTurnFinishOutcome {
    match r {
        Ok(outcome) => match post_turn_web_prepare_and_save(PostTurnWebPrepareParams {
            app: p.app,
            queue_deps: p.queue_deps,
            cfg_snap: p.cfg_snap,
            conversation_id: p.conversation_id,
            messages: p.messages,
            expected_revision: p.expected_revision,
            request_agent_role: p.request_agent_role,
            request_session_mode: p.request_session_mode,
            request_permission_level: p.request_permission_level,
            structural_commit: outcome.commit,
        })
        .await
        {
            crate::SaveConversationOutcome::Saved => {
                // `#1455` C 步：写回后的 revision 交给收尾方（与流式收尾同一口径）——
                // 续跑入队的 `expected_revision` 用它才命中 CAS。
                // **只在两层开关都开时读**：`load_saved_revision` 会整段读会话
                // （`load_seed` 含 messages），默认配置（`autonomy_enabled = false`）不该付。
                let saved_revision = if auto_resume_switched_on(p.cfg_snap) {
                    load_saved_revision(p.app, p.conversation_id).await
                } else {
                    None
                };
                if p.reply_tx.send(Ok(std::mem::take(p.messages))).is_err() {
                    debug!(
                        target: "crabmate::sse_mpsc",
                        "chat json oneshot reply failed (Ok): job_id={} receiver dropped",
                        p.job_id
                    );
                }
                JsonTurnFinishOutcome {
                    ok: true,
                    cancelled: false,
                    err: None,
                    saved_revision,
                }
            }
            crate::SaveConversationOutcome::Conflict => {
                if p.reply_tx
                    .send(Err(ChatJsonJobFailure::ConversationConflict))
                    .is_err()
                {
                    debug!(
                        target: "crabmate::sse_mpsc",
                        "chat json oneshot reply failed (CONVERSATION_CONFLICT): job_id={} receiver dropped",
                        p.job_id
                    );
                }
                JsonTurnFinishOutcome {
                    ok: false,
                    cancelled: false,
                    err: Some("conversation_conflict".to_string()),
                    saved_revision: None,
                }
            }
        },
        Err(e) => {
            let jq_outcome = e.job_queue_json_outcome_kind();
            let cancelled = matches!(jq_outcome, AgentTurnJobOutcomeKind::UserCancelled);
            match jq_outcome {
                AgentTurnJobOutcomeKind::UserCancelled => {
                    info!(
                        target: "crabmate",
                        "chat json 任务已取消 job_id={} err_kind=cancelled {}",
                        p.job_id,
                        e.diag_log_kv(),
                    );
                }
                AgentTurnJobOutcomeKind::FailureEmitSseError => {
                    error!(
                        target: "crabmate",
                        "chat json 任务失败 job_id={} err_kind=agent_turn {}",
                        p.job_id,
                        e.diag_log_kv(),
                    );
                }
            }
            let prev = e.short_detail_for_job_log();
            if p.reply_tx.send(Err(ChatJsonJobFailure::Agent(e))).is_err() {
                debug!(
                    target: "crabmate::sse_mpsc",
                    "chat json oneshot reply failed (Err): job_id={} receiver dropped",
                    p.job_id
                );
            }
            JsonTurnFinishOutcome {
                ok: false,
                cancelled,
                err: prev,
                saved_revision: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_agent::run_epoch::RunEpoch;
    use crate::cm_agent::task_state::TaskPauseReason;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 假 `TurnEngine`：**按真实形态**模拟「预算耗尽」——写暂停回传口 → 往 `messages` 追加
    /// 本轮可见输出（真实 `run_agent_turn` 的 Err 收尾也做这件事）→ 返回
    /// `Err(TurnBudgetExhausted)`。
    ///
    /// 三者缺一不可：只写 sink 却返回 `Ok`，测的就是一条**生产上不存在**的路径（成功分支落盘
    /// ⇒ `saved_revision` Some），会漏掉「暂停走 Err、收尾不落盘 ⇒ `Skip(NotSaved)`」这个真 bug。
    ///
    /// 用假 LLM 换掉纯时间开销，不是「真机 e2e」——但它跑的是**真实的 JSON 队列执行体**
    /// （`try_submit_json` → dispatcher → `run_json_queued_job`），证明「收尾处真的把下一回合
    /// 排上了」这条接线。
    struct PausingEngine {
        calls: Arc<AtomicUsize>,
        saw_resume_instruction: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl crate::turn_runner::TurnEngine for PausingEngine {
        async fn run(
            &self,
            params: crate::TurnRequest<'_>,
        ) -> Result<crate::turn_runner::TurnOutcome, crate::agent::agent_turn::RunAgentTurnError>
        {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if params
                .session
                .messages
                .iter()
                .any(crate::cm_types::is_auto_resume_injection)
            {
                self.saw_resume_instruction.fetch_add(1, Ordering::SeqCst);
            }
            if let Some(sink) = params.obs.paused_reason_sink.as_ref()
                && let Ok(mut slot) = sink.lock()
            {
                *slot = Some(TaskPauseReason::BudgetTokens);
            }
            // 本轮已产出可见输出（真实 Err 收尾会把它写回 `messages`）——没有它，
            // 部分落盘会因「无可见助手输出」而跳过，续跑照样不会发生。
            params
                .session
                .messages
                .push(Message::assistant_only("已跑完第一步"));
            Err(
                crate::agent::agent_turn::RunAgentTurnError::TurnBudgetExhausted {
                    phase: crate::agent::agent_turn::AgentTurnSubPhase::Planner,
                    deny: crate::cm_agent::turn_budget::TurnBudgetDeny::Tokens,
                    message: "budget".to_string(),
                },
            )
        }
    }

    /// 函数级 e2e：JSON 队列收尾也触发自动续跑，且能**连跳两跳**直到轮数硬闸。
    ///
    /// 桩按**真实暂停形态**（`Err(TurnBudgetExhausted)`）返回，所以这条链同时钉住
    /// 「暂停路径的部分落盘 → 拿写回后的 revision → 续跑」。旧实现下 `autonomy_max_autonomous_turns > 1`
    /// 永不生效（续跑回合本身就跑在 JSON 队列上，跑完没有第二跳的触发点）。三条断言：
    /// 1. `calls == 3`：用户回合 + 2 次自动续跑（硬闸 = 2），第 3 次被硬闸拦下；
    /// 2. `saw_resume_instruction == 2`：两次续跑回合的消息里都带续跑指令；
    /// 3. `run_epoch.resumed_turns == 2`：硬闸确实记账。
    #[tokio::test]
    async fn json_queue_finish_chains_auto_resume_until_hard_gate() {
        let mut fixed = crate::config::load_config(None).expect("cfg");
        fixed.autonomy.enabled = true;
        fixed.autonomy.auto_resume = true;
        fixed.autonomy.max_autonomous_turns = 2;
        let agent_cfg: Arc<crate::config::AgentConfig> = Arc::new(fixed);
        let shared_cfg: crate::cm_config::SharedAgentConfig =
            Arc::new(tokio::sync::RwLock::new((*agent_cfg).clone()));

        let calls = Arc::new(AtomicUsize::new(0));
        let saw = Arc::new(AtomicUsize::new(0));
        let chat_queue = crate::chat_job_queue::ChatJobQueue::new(1, 8);
        let queue_deps = Arc::new(crate::chat_job_queue::WebChatQueueDeps {
            cfg: Arc::clone(&shared_cfg),
            api_key: String::new(),
            client: reqwest::Client::new(),
            tools: crate::build_tools(),
            chat_queue: chat_queue.clone(),
            long_term_memory: None,
            sse_stream_hub: Arc::new(crate::chat_job_queue::SseStreamHub::new()),
            llm_backend: None,
            turn_runner: Arc::new(PausingEngine {
                calls: Arc::clone(&calls),
                saw_resume_instruction: Arc::clone(&saw),
            }),
        });

        let app = crate::context::web_state_facet::WebChatJobAppFacet {
            conversation: crate::context::web_state_facet::AppStateConversationRuntime {
                conversation_backing: Arc::new(tokio::sync::RwLock::new(
                    crate::cm_session_store::ConversationBacking::memory_default(),
                )),
                conversation_id_counter: Arc::new(std::sync::atomic::AtomicU64::new(1)),
                cfg: Arc::clone(&shared_cfg),
            },
            run_epoch: Arc::new(std::sync::Mutex::new(RunEpoch::new())),
            process_handles: crate::process_handles::TurnProcessHandles::default_arc(),
            approval_sessions: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            tool_job_registry: crate::jobs::tool_jobs::registry_from_config(&agent_cfg),
        };

        // 先落一条会话：JSON 路径收尾要按 revision CAS 落盘。
        let saved = app
            .conversation
            .save_conversation_messages_if_revision(
                "conv-json-resume".to_string(),
                vec![Message::user_only("跑个任务")],
                None,
                None,
                None,
                None,
                Vec::new(),
            )
            .await;
        assert_eq!(
            saved,
            crate::conversation_store::SaveConversationOutcome::Saved
        );
        let rev = app
            .conversation
            .load_conversation_seed("conv-json-resume")
            .await
            .and_then(|s| s.expected_revision);

        let (tx, rx) = oneshot::channel();
        chat_queue
            .try_submit_json(crate::chat_job_queue::JsonSubmitParams {
                envelope: WebChatJobEnvelope {
                    job_id: chat_queue.next_job_id(),
                    queue_deps: Arc::clone(&queue_deps),
                    app: app.clone(),
                    conversation_id: "conv-json-resume".to_string(),
                    messages: vec![Message::user_only("跑个任务")],
                    expected_revision: rev,
                    request_agent_role: None,
                    persisted_active_agent_role: None,
                    request_session_mode: None,
                    persisted_active_session_mode: None,
                    request_permission_level: None,
                    persisted_active_permission_level: None,
                    work_dir: std::path::PathBuf::from("."),
                    workspace_is_set: true,
                    temperature_override: None,
                    seed_override: crate::types::LlmSeedOverride::default(),
                    llm_override: None,
                    executor_llm_override: None,
                    readonly_tool_ttl_cache_secs: None,
                    request_audit: crate::request_audit::WebRequestAudit {
                        peer_ip: std::net::IpAddr::from([127, 0, 0, 1]),
                        client_ip: "test".to_string(),
                        bearer_fp: None,
                        source: "http",
                    },
                    request_id: None,
                    github_token: None,
                    client_sse_protocol: None,
                },
                reply_tx: tx,
            })
            .expect("enqueue json job");
        // 预算暂停走 `Err` 分支（`ChatJsonJobFailure::Agent`）——真实形态如此。
        assert!(rx.await.expect("oneshot reply").is_err());

        // 续跑是异步的（提交成功后由 dispatcher 起下一回合）：等硬闸把它拦在 3 次调用。
        for _ in 0..200 {
            if calls.load(Ordering::SeqCst) >= 3 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "用户回合 + 2 次自动续跑（硬闸 2）；JSON 路径不接暂停信号时只会有 1 次"
        );
        assert_eq!(
            saw.load(Ordering::SeqCst),
            2,
            "两次续跑回合的消息里都必须带续跑指令"
        );
        assert_eq!(
            app.run_epoch
                .lock()
                .expect("epoch")
                .snapshot("conv-json-resume")
                .resumed_turns,
            2,
            "硬闸记账应到 2 轮"
        );
        // 暂停路径的部分落盘确实写进去了（没有它，续跑拿不到 revision，上面的 calls 就到不了 3）。
        let seed = app
            .conversation
            .load_conversation_seed("conv-json-resume")
            .await
            .expect("seed");
        assert!(
            seed.expected_revision.unwrap_or(0) > rev.unwrap_or(0),
            "预算暂停的部分输出应已落盘并推进 revision"
        );
    }
}
