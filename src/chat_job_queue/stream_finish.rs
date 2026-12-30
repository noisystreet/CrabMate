//! 流式任务在 `run_agent_turn` 之后的收尾：落盘、SSE 终端帧、`final_response` 兜底等。

use std::sync::Arc;
use std::time::Instant;

use crate::cm_sse_protocol::StreamEndReason;
use log::{debug, error, info, warn};
use tokio::sync::mpsc;

use crate::agent::agent_turn::AgentTurnJobOutcomeKind;
use crate::config::AgentConfig;
use crate::context::web_state_facet::WebChatJobAppFacet;
use crate::per_turn_flight::PerTurnFlight;
use crate::types::{Message, assistant_output_kind, message_content_as_str};

use super::WebChatQueueDeps;

/// [`post_turn_web_prepare_and_save`] 入参（避免过长形参列表）。
pub(super) struct PostTurnWebPrepareParams<'a> {
    pub(super) app: &'a WebChatJobAppFacet,
    pub(super) queue_deps: &'a WebChatQueueDeps,
    pub(super) cfg_snap: &'a Arc<AgentConfig>,
    pub(super) conversation_id: &'a str,
    pub(super) messages: &'a mut Vec<Message>,
    pub(super) expected_revision: Option<u64>,
    pub(super) request_agent_role: Option<&'a str>,
    pub(super) request_session_mode: Option<&'a str>,
    /// 本请求显式申请的权限等级；`None` = 本回合没申请，落盘时该列保持原值。
    pub(super) request_permission_level: Option<&'a str>,
    /// 本轮结构性提交结果（A2/A3）：canonical 收缩区间，作为归档行落盘。
    pub(super) structural_commit: crate::agent::model_context_view::StructuralCommit,
}

/// 落盘 / 结构性提交前的注入净化链（ADR §3.7.1，必须显式复用、不得依赖隐式副作用）。
///
/// 契约：
/// - [`crate::cm_types::server_injected_user::strip_runtime_refreshed_injections`] —
///   **运行时刷新类**注入（长期记忆 / 变更集 / 暂停任务摘要）：落盘里的旧副本会与最新状态
///   各说一套，必须整体剥离。新增该类注入只需改 `is_runtime_refreshed_injection` 一处；
/// - [`crate::types::strip_orchestration_injected_users_for_conversation_store`] — 其余编排注入 user
///   （**保留**基线摘要 `CRABMATE_CONTEXT_SUMMARY_NAME` 与首轮工作区画像 `CRABMATE_FIRST_TURN_WORKSPACE_CONTEXT_NAME`）；
/// - [`crate::types::is_execution_constraint_ephemeral_system`] 的执行约束临时 system 正常由
///   `outer_loop` 每轮 retain 移出，异常残留须在此一并剔除。
pub(crate) fn strip_persist_injections(messages: &mut Vec<Message>) {
    crate::cm_types::server_injected_user::strip_runtime_refreshed_injections(messages);
    crate::types::strip_orchestration_injected_users_for_conversation_store(messages);
    messages.retain(|m| !crate::types::is_execution_constraint_ephemeral_system(m));
}

/// Web 队列：`run_agent_turn` 成功后的 LTM 异步索引、剥离注入与会话按 revision 落盘。
pub(super) async fn post_turn_web_prepare_and_save(
    p: PostTurnWebPrepareParams<'_>,
) -> crate::SaveConversationOutcome {
    let PostTurnWebPrepareParams {
        app,
        queue_deps,
        cfg_snap,
        conversation_id,
        messages,
        expected_revision,
        request_agent_role,
        request_session_mode,
        request_permission_level,
        structural_commit,
    } = p;
    let scope = conversation_id.to_string();
    let to_index = messages.clone();
    if let (Some(ltm), true) = (
        queue_deps.long_term_memory.as_ref(),
        cfg_snap.long_term_memory.long_term_memory_enabled,
    ) {
        ltm.clone()
            .spawn_turn_memory_postprocess(Arc::clone(cfg_snap), scope, to_index);
    }
    strip_persist_injections(messages);
    // 只回写**本请求显式申请**的意图：`None` 在 store 里表示「该列保持原值」。
    // 回合开始时读到的 `persisted_active_*` 不能拿来回写——期间 `POST /conversation/state`
    // 可能已经改过它，用旧快照写回去等于把用户的切换悄悄撤掉。
    let active_save = request_agent_role;
    let mode_save = request_session_mode;
    // 只存**意图**：生效值每回合按 min 链重算（运维调低上限后旧会话才会跟着降级）。
    let level_save = request_permission_level;
    let archive_rows =
        crate::conversation_store::archive_rows_from_structural_commit(&structural_commit);
    app.conversation
        .save_conversation_messages_if_revision(
            conversation_id.to_string(),
            messages.clone(),
            active_save,
            mode_save,
            level_save,
            expected_revision,
            archive_rows,
        )
        .await
}

/// 落盘成功后的**新** revision（`#1455` C 步自动续跑入队必须用它）。
///
/// `SaveConversationOutcome` 只给 `Saved`/`Conflict`、不带 revision；入队续跑若用旧值，
/// 一开跑就 `CONVERSATION_CONFLICT`。流式与 JSON 两个 worker 的收尾共用这一口径，故收在此处。
pub(super) async fn load_saved_revision(
    app: &WebChatJobAppFacet,
    conversation_id: &str,
) -> Option<u64> {
    app.conversation
        .load_conversation_seed(conversation_id)
        .await
        .and_then(|s| s.expected_revision)
}

/// 「部分回合」落盘入参（**取消**与**预算暂停**共用，避免过长形参列表）。
pub(super) struct PartialTurnSaveParams<'a> {
    pub(super) app: &'a WebChatJobAppFacet,
    pub(super) conversation_id: &'a str,
    pub(super) messages: &'a mut Vec<Message>,
    pub(super) expected_revision: Option<u64>,
    pub(super) request_agent_role: Option<&'a str>,
    pub(super) request_session_mode: Option<&'a str>,
    /// 本请求显式申请的权限等级；`None` = 本回合没申请，落盘时该列保持原值。
    pub(super) request_permission_level: Option<&'a str>,
    pub(super) job_id: u64,
    /// 归档行：`Ok(commit)` 取消分支须传结构性提交的归档行（本轮若发生压缩，canonical 已收缩，
    /// 归档行丢了就是数据丢失）；`Err` 取消分支只做仅追加写回，传空。
    pub(super) archive_rows: Vec<crate::conversation_store::ArchiveRow>,
}

/// 「部分回合」的**尽力落盘**（取消 / 预算暂停）：把本轮已产出的部分输出写入会话 store，
/// 使下一轮模型上下文包含「我已产出这些、被中断 / 超预算」。
///
/// **返回写回后的新 revision**（`Saved` 且读得到时 `Some`）。`#1455` C 步的预算暂停靠它：
/// 预算耗尽走 `Err(TurnBudgetExhausted)`，而 `post_turn_web_prepare_and_save` 只在成功分支
/// 落盘 ⇒ 不在这里补一次，`plan_auto_resume` 永远 `Skip(NotSaved)`，自动续跑一次也不会发生。
///
/// 与 [`post_turn_web_prepare_and_save`] 的刻意差异：
/// - **跳过** LTM 异步索引（本轮未正常完成，不索引半成品）；
/// - **不**发 `conversation_saved` / state snapshot / `stream_draining`——取消路径的 SSE 语义保持
///   不变（worker 随后只补 `STREAM_CANCELLED`）；
/// - 本轮无可见助手输出时**不落盘**（空回合不写 store）；可见性按**结构修复前**的形态
///   判定，因此「只有半截 `tool_calls`、没有正文」的取消回合仍会落盘（用户消息得以保留）；
/// - CAS `Conflict` 仅记日志，不当成失败。
pub(super) async fn save_partial_turn_best_effort(p: PartialTurnSaveParams<'_>) -> Option<u64> {
    let PartialTurnSaveParams {
        app,
        conversation_id,
        messages,
        expected_revision,
        request_agent_role,
        request_session_mode,
        request_permission_level,
        job_id,
        archive_rows,
    } = p;
    strip_persist_injections(messages);
    // 可见性按**修复前**的形态判定：取消常停在 `assistant(tool_calls=[半截 arguments])`
    // 且本轮没有正文，修复会丢弃该残片使助手变空。若修复后再判定，这一轮（连同本轮
    // user 消息）会被整体跳过落盘，用户在服务端历史里丢失自己的输入。修复后留下的空
    // 助手出站时由 `normalize_messages_for_openai_compatible_request` 剔除，安全。
    let had_visible_output = current_turn_has_visible_assistant_output(messages);
    // 取消可能停在 `assistant(tool_calls=[A, B]) + tool(A)` 或半截 arguments 上；
    // 落盘前修复结构，避免下一轮请求被上游以「tool_calls 缺少 tool 响应」拒绝。
    let repaired =
        crate::cm_agent::message_pipeline::complete_pending_tool_responses_for_persistence(
            messages,
        );
    if repaired > 0 {
        info!(
            target: "crabmate",
            "chat 部分回合落盘前补齐缺失的 tool 响应 job_id={} added={}",
            job_id,
            repaired
        );
    }
    if !had_visible_output {
        return None;
    }
    // 与正常结束路径同规：只回写本请求显式申请的意图，`None` = 保持原列。
    let active_save = request_agent_role;
    let mode_save = request_session_mode;
    let level_save = request_permission_level;
    match app
        .conversation
        .save_conversation_messages_if_revision(
            conversation_id.to_string(),
            messages.clone(),
            active_save,
            mode_save,
            level_save,
            expected_revision,
            archive_rows,
        )
        .await
    {
        crate::SaveConversationOutcome::Saved => {
            info!(
                target: "crabmate",
                "chat 部分回合已落盘（取消 / 预算暂停）job_id={}",
                job_id
            );
            // 续跑入队要的是**写回后**的 revision（用旧值一开跑就 `CONVERSATION_CONFLICT`）。
            load_saved_revision(app, conversation_id).await
        }
        crate::SaveConversationOutcome::Conflict => {
            warn!(
                target: "crabmate",
                "chat 部分回合落盘冲突（会话已被并发更新，本轮部分输出未落盘）job_id={} conversation_id={} expected_revision={:?}",
                job_id,
                conversation_id,
                expected_revision
            );
            None
        }
    }
}

/// 流任务被取消且 **mpsc 仍有接收端** 时补发一条带 `code: STREAM_CANCELLED` 的控制面，便于前端与代理统一收尾（接收端已 drop 时仅 debug，避免误报）。
pub(crate) async fn emit_stream_cancelled_terminal(
    sse_tx: &mpsc::Sender<String>,
    job_id: u64,
    request_id: Option<String>,
) {
    if sse_tx.is_closed() {
        debug!(
            target: "crabmate",
            "stream 任务已取消且 SSE 已无接收端，跳过 STREAM_CANCELLED 帧 job_id={}",
            job_id
        );
        return;
    }
    let line = crate::sse::encode_message(crate::sse::SsePayload::Error(
        crate::sse::SseErrorBody {
            error: "流已取消".to_string(),
            code: Some(crate::types::SSE_STREAM_CANCELLED_CODE.to_string()),
            reason_code: None,
            turn_id: Some(job_id),
            sub_phase: None,
            request_id: None,
        }
        .with_request_id(request_id),
    ));
    if crate::sse::send_string_logged(
        sse_tx,
        line,
        "chat_job_queue::emit_stream_cancelled_terminal",
    )
    .await
    {
        debug!(
            target: "crabmate",
            "stream 已下发 STREAM_CANCELLED 控制帧 job_id={}",
            job_id
        );
    }
}

/// `stream_ended` 终态帧「**只能成功一次**」的守卫。
///
/// 单独成类型而不是在各处传 `&mut bool`：终态帧重复会让客户端把一次完成当两次收尾。
/// 原实现是「局部 `bool` + 每个调用点自己先检查」，属于靠调用方自觉的契约；
/// [`emit_stream_ended_once`] 是唯一入口，状态由本类型独占，外部只能读 `is_sent()`。
#[derive(Debug, Default)]
pub(super) struct StreamEndedOnce {
    sent: bool,
}

impl StreamEndedOnce {
    /// 终态帧是否已发出（供调用方决定是否还需要补发）。
    pub(super) fn is_sent(&self) -> bool {
        self.sent
    }

    fn mark_sent(&mut self) {
        self.sent = true;
    }
}

pub(crate) async fn emit_stream_ended_once(
    sse_tx: &mpsc::Sender<String>,
    job_id: u64,
    reason: StreamEndReason,
    missing: Vec<String>,
    stream_ended_sent: &mut StreamEndedOnce,
    log_context: &'static str,
    tiktoken_prompt_tokens: Option<crate::types::TiktokenPromptTokensSnapshot>,
) {
    if stream_ended_sent.is_sent() {
        return;
    }
    let end_line = crate::sse::encode_message(crate::sse::SsePayload::StreamEnded {
        ended: crate::sse::StreamEndedBody {
            job_id,
            reason,
            tiktoken_prompt_tokens,
            missing,
        },
    });
    let _ = crate::sse::send_string_logged(sse_tx, end_line, log_context).await;
    stream_ended_sent.mark_sent();
}

/// 终态帧要透出的「还差什么」（#1472）。
///
/// 只有 `partial` 才带；其余终态一律为空，`StreamEndedBody.missing` 的
/// `skip_serializing_if = "Vec::is_empty"` 会让字段在线上直接缺席。
pub(super) fn ended_missing_for(
    reason: StreamEndReason,
    verdict: Option<&crate::cm_agent::completion_judge::CompletionVerdict>,
) -> Vec<String> {
    match (reason, verdict) {
        (StreamEndReason::Partial, Some(v)) => v.missing.clone(),
        _ => Vec::new(),
    }
}

/// 非终态：模型/工具已结束、正在落盘；官方 Web 可提前进入 Draining 文案。
pub(crate) async fn emit_stream_draining(sse_tx: &mpsc::Sender<String>, job_id: u64) {
    let line = crate::sse::encode_message(crate::sse::SsePayload::StreamDraining {
        draining: crate::sse::StreamDrainingBody { job_id },
    });
    let _ = crate::sse::send_string_logged(sse_tx, line, "chat_job_queue::stream stream_draining")
        .await;
}

/// 收尾两段耗时（`docs/Turn布局设计.md` §16.6 的 `stream_draining_to_saved_ms` /
/// `conversation_saved_to_finished_ms`）。
///
/// 口径：
/// - 第一段 = `stream_draining` 入队 → `conversation_saved` 入队（含落盘本身）；
/// - 第二段 = `conversation_saved` 入队 → **终态帧入队之后**（含可选 `STATE_SNAPSHOT`）；
/// - `saved_at == None` ⇒ 本回合**没有**发 `conversation_saved`（`Conflict` / 落盘后读不到
///   revision）。此时 `saved_emitted=false` 且两个 ms 字段恒为 `0`——它们**无意义**，
///   不要当成 0ms 计入统计（否则「未落盘」会被算成「落盘极快」）。
///
/// 字段都是裸数字/布尔，`CM_LOG_JSON=1` 后可直接聚合，不需要从 `Some(12)` 里再剥一层。
///
/// 脱敏：只记会话 id 与毫秒数，不含消息正文。
fn log_finish_timing(
    job_id: u64,
    conversation_id: &str,
    draining_at: Instant,
    saved_at: Option<Instant>,
) {
    let saved_emitted = saved_at.is_some();
    let to_saved_ms = saved_at.map_or(0, |t| t.duration_since(draining_at).as_millis() as u64);
    let to_finished_ms = saved_at.map_or(0, |t| t.elapsed().as_millis() as u64);
    info!(
        target: "crabmate",
        "stream_finish_timing job_id={job_id} conversation_id={conversation_id} saved_emitted={saved_emitted} stream_draining_to_saved_ms={to_saved_ms} conversation_saved_to_finished_ms={to_finished_ms}"
    );
}

/// 负载是否为 `final_response` 时间线（V1 / V2 两种形状）。
///
/// 仅测试用：生产路径不再回读流内容去判断「本轮是否已发过终答」——那等于让 worker 去问
/// 转发层它自己发过什么，还得靠轮询等桥接追上（#1316）。
#[cfg(test)]
pub(crate) fn sse_payload_has_final_response_timeline(payload: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    // V1 格式：{"v":2,"timeline_log":{"kind":"final_response",...}}
    if v.get("timeline_log")
        .and_then(|x| x.as_object())
        .and_then(|obj| obj.get("kind"))
        .and_then(|x| x.as_str())
        .is_some_and(|k| k == "final_response")
    {
        return true;
    }
    // V2（AG-UI）格式：{"type":"CUSTOM","customType":"timeline_log","data":{"kind":"final_response",...}}
    if v.get("type").and_then(|x| x.as_str()) == Some("CUSTOM")
        && v.get("customType").and_then(|x| x.as_str()) == Some("timeline_log")
    {
        return v
            .get("data")
            .and_then(|d| d.get("kind"))
            .and_then(|x| x.as_str())
            .is_some_and(|k| k == "final_response");
    }
    false
}

/// 层 4 兜底终答取自思维链时，向用户标明来源（该文本此前已随流式思维链下发过）。
const REASONING_FALLBACK_PREFIX: &str =
    "（本轮模型未输出正文，以下为从思考内容回填的兜底内容）\n\n";
/// 层 4 兜底终答取自思维链时的字符上限，超出即截断并追加省略号（避免整段 CoT 外泄）。
const REASONING_FALLBACK_MAX_CHARS: usize = 2000;

fn reasoning_fallback_text(reasoning: &str) -> String {
    let mut out = String::from(REASONING_FALLBACK_PREFIX);
    let mut chars = reasoning.chars();
    out.extend(chars.by_ref().take(REASONING_FALLBACK_MAX_CHARS));
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// 层 4b（#1414）：本轮无可见正文、也无可回填思维链时，用**最后一次工具结果摘要**兜底。
///
/// 早停门的「终答缺失」纠偏自带注入预算（`OUTER_LOOP_MISSING_FINAL_ANSWER_FEEDBACK_MAX`），
/// 预算耗尽或模型始终不写正文时，回合仍会以「工具跑完、用户没拿到话」收场。这里给一句确定性
/// 文案 + 工具名 + 单行截断摘要，至少让消费者知道「跑了什么、结果如何」。
const TOOL_RESULT_FALLBACK_PREFIX: &str =
    "（本轮模型未输出终答，以下为最后一次工具执行的结果摘要）\n\n";
/// 兜底摘要的字符上限：单行化后截断，避免把整段工具输出（可能含路径、凭据形态串）搬进终答。
const TOOL_RESULT_FALLBACK_MAX_CHARS: usize = 800;

fn tool_result_fallback_text(messages: &[Message], range_start: usize) -> Option<String> {
    let last_tool = messages
        .iter()
        .skip(range_start)
        .rev()
        .find(|m| m.role == "tool")?;
    let raw = message_content_as_str(&last_tool.content)?;
    // 压成单行：终答是一段自然语言，多行原始输出塞进来既难读，截断点也会落在奇怪的位置。
    let one_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.is_empty() {
        return None;
    }
    let tool = last_tool.name.as_deref().unwrap_or("tool");
    let mut out = format!("{TOOL_RESULT_FALLBACK_PREFIX}工具 `{tool}`：");
    let mut chars = one_line.chars();
    out.extend(chars.by_ref().take(TOOL_RESULT_FALLBACK_MAX_CHARS));
    if chars.next().is_some() {
        out.push('…');
    }
    Some(out)
}

fn last_assistant_text_for_fallback(messages: &[Message]) -> Option<String> {
    let range_start = messages
        .iter()
        .rposition(|m| m.role == "user")
        .map(|idx| idx.saturating_add(1))
        .unwrap_or(0);
    let last = messages
        .iter()
        .skip(range_start)
        .rev()
        .find(|m| m.role == "assistant")?;
    if let Some(text) = message_content_as_str(&last.content)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(text.to_string());
    }
    // 层 4：末条助手仅有思维链（`ReasoningOnly`，无正文 / 无工具调用）时，用思维链作为兜底
    // 终答，避免「`completed` + 无 `assistant_answer_phase` + 无 `final_response`」矛盾收尾。
    // 加来源前缀并截断：思维链已随流式下发，直接复用会重复展示且外泄 CoT。
    if let Some(text) = last
        .reasoning_content
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(reasoning_fallback_text(text));
    }
    // 层 4b（#1414）：连思维链都没有时，用最后一次工具结果摘要兜底。早停门的终答纠偏有注入
    // 预算，耗尽后仍可能走到这里——收尾层必须能自己产出一段可读文本，而不是让回合静默结束。
    tool_result_fallback_text(messages, range_start)
}

fn current_turn_has_visible_assistant_output(messages: &[Message]) -> bool {
    let range_start = messages
        .iter()
        .rposition(|m| m.role == "user")
        .map(|idx| idx.saturating_add(1))
        .unwrap_or(0);
    // 层 2：与 `stream_end_reason_from_finish_and_message` 共用同一判定；仅思维链不算可见输出。
    messages
        .iter()
        .skip(range_start)
        .any(|m| assistant_output_kind(m).counts_as_visible_output())
}

/// 判定第 ② 层结论是否表示「未完成」（#1472）。
///
/// 只认模型**自己**给出的结论：
///
/// - `partial` → 未完成；
/// - `unsatisfied` → 未完成，**除非**它是锚点降级来的（`degraded`）：那说明模型本来判
///   `satisfied`，只是 `evidence_refs` 引用不合规，属格式问题而非任务没做完；
/// - `satisfied` / `None`（judge 未跑 / 开关关 / 失败 / 证据已变）→ 不算，保持 fail-open。
///
/// **为什么只对 `unsatisfied` 看 `degraded`**：`CompletionVerdict::validate_against` 开头
/// 即 `if self.status != Satisfied { return self; }`，锚点校验只降级 `satisfied`，所以
/// `degraded == true` 只会与 `unsatisfied` 同现。对 `partial` 再判一次 `degraded` 是死条件。
/// 这里改成穷举 `match` 而非 `if`/`matches!`，是为了让将来新增 `CompletionStatus` 变体时
/// 编译期就会报错，而不是静默落进「不算未完成」。
fn verdict_marks_incomplete(
    verdict: Option<&crate::cm_agent::completion_judge::CompletionVerdict>,
) -> bool {
    use crate::cm_agent::completion_judge::CompletionStatus;
    match verdict {
        Some(v) => match v.status {
            CompletionStatus::Partial => true,
            CompletionStatus::Unsatisfied => !v.degraded,
            CompletionStatus::Satisfied => false,
        },
        None => false,
    }
}

/// 层 2/4/1：一轮成功收尾时的 `stream_ended` 终态判定（单一事实来源，便于单独测试）。
///
/// - `truncated==true` → [`StreamEndReason::Truncated`]（层 1：上游 `finish_reason=="length"` 或流被切断）；
/// - `fallback_emitted==true` → [`StreamEndReason::Fallback`]（层 4 兜底已补发终答）；
/// - 完成判定第 ② 层判「未完成」→ [`StreamEndReason::Partial`]（#1472：有终答但没做完）；
/// - 否则本轮存在可见助手输出（正文或工具调用）→ [`StreamEndReason::Completed`]；
/// - 否则（仅思维链 / 空）→ [`StreamEndReason::NoOutput`]。
pub(crate) fn completed_turn_end_reason(
    fallback_emitted: bool,
    truncated: bool,
    messages: &[Message],
    verdict: Option<&crate::cm_agent::completion_judge::CompletionVerdict>,
) -> StreamEndReason {
    if truncated {
        StreamEndReason::Truncated
    } else if fallback_emitted {
        StreamEndReason::Fallback
    } else if verdict_marks_incomplete(verdict) {
        StreamEndReason::Partial
    } else if current_turn_has_visible_assistant_output(messages) {
        StreamEndReason::Completed
    } else {
        StreamEndReason::NoOutput
    }
}

/// 层 4 兜底：本轮**没有任何** `final_response` 时间线时，用末条助手文本（含仅思维链）补发
/// `final_response` + `assistant_answer_phase`，避免「`completed` + 无终答帧」的矛盾收尾。
///
/// 判定完全在本进程内完成：`final_response` 的唯一生产者就是本函数，因此不需要回读 hub 环形
/// 缓冲、也不需要轮询等桥接任务追上（那既白等 ~100ms/回合，又把「我发过什么」这个本地事实
/// 变成了跨层的远程事实，#1316）。幂等由 [`PerTurnFlight::final_response_emitted`] 的
/// `swap(true)` 保证：先占位再发，重复或并发调用只有一次能落地。
pub(crate) async fn emit_missing_final_response_fallback_if_needed(
    flight: &PerTurnFlight,
    sse_tx: &mpsc::Sender<String>,
    job_id: u64,
    messages: &[Message],
) -> bool {
    let Some(final_text) = last_assistant_text_for_fallback(messages) else {
        return false;
    };
    if flight
        .final_response_emitted
        .swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        return false;
    }
    debug!(
        target: "crabmate",
        "stream compatibility fallback: missing final_response timeline, emit synthesized terminal frame job_id={}",
        job_id
    );
    let message_id = "msg-fallback";
    // 关闭 reasoning 生命周期，开启 text 生命周期
    crate::sse::send_reasoning_message_end_sse(sse_tx, "reasoning").await;
    crate::sse::send_text_message_start_sse(sse_tx, message_id, "assistant").await;
    crate::sse::send_final_response_timeline_then_answer_phase(
        sse_tx,
        final_text,
        "chat_job_queue::stream final_response_fallback",
        "chat_job_queue::stream answer_phase_fallback",
    )
    .await;
    crate::sse::send_text_message_end_sse(sse_tx, message_id).await;
    true
}

/// `run_agent_turn` 之后的流式任务收尾：落盘、SSE 错误/冲突、`stream_ended` 等。
pub(super) struct StreamJobOutcomeCtx<'a> {
    pub(super) r:
        Result<crate::turn_runner::TurnOutcome, crate::agent::agent_turn::RunAgentTurnError>,
    pub(super) cancelled_by_signal: bool,
    /// 层 1：本轮最后一次 assistant 输出是否被截断（来自 [`crate::per_turn_flight::PerTurnFlight`]）。
    pub(super) truncated: bool,
    pub(super) queue_deps: &'a WebChatQueueDeps,
    pub(super) sse_tx: &'a mpsc::Sender<String>,
    /// 本回合的飞行状态：兜底补发终答时间线前用它占位，保证同一回合只发一次
    /// （不回读 hub 环形缓冲，见 #1316）。
    pub(super) flight: &'a PerTurnFlight,
    pub(super) job_id: u64,
    pub(super) request_id: Option<String>,
    pub(super) messages: &'a mut Vec<Message>,
    pub(super) cfg_snap: &'a Arc<AgentConfig>,
    pub(super) app: &'a WebChatJobAppFacet,
    pub(super) conversation_id: &'a str,
    pub(super) expected_revision: Option<u64>,
    pub(super) request_agent_role: Option<&'a str>,
    pub(super) request_session_mode: Option<&'a str>,
    /// 本请求显式申请的权限等级；`None` = 本回合没申请，落盘时该列保持原值。
    pub(super) request_permission_level: Option<&'a str>,
    pub(super) stream_ended_sent: &'a mut StreamEndedOnce,
    /// `#1455` C 步：落盘成功后的**新** revision 回传口（`None` = 调用方不关心）。
    ///
    /// 入队续跑必须用这个值：`SaveConversationOutcome` 只给 `Saved`/`Conflict`、不带 revision，
    /// 而 `expected_revision` 用旧值会让续跑一开跑就 `CONVERSATION_CONFLICT`。
    pub(super) saved_revision_sink: Option<&'a std::sync::Arc<std::sync::Mutex<Option<u64>>>>,
}

pub(crate) async fn stream_job_outcome_after_agent_turn(
    ctx: StreamJobOutcomeCtx<'_>,
) -> (bool, bool, Option<String>, StreamEndReason) {
    let StreamJobOutcomeCtx {
        r,
        cancelled_by_signal,
        truncated,
        queue_deps,
        sse_tx,
        flight,
        job_id,
        request_id,
        messages,
        cfg_snap,
        app,
        conversation_id,
        expected_revision,
        request_agent_role,
        request_session_mode,
        request_permission_level,
        stream_ended_sent,
        saved_revision_sink,
    } = ctx;
    match r {
        Ok(outcome) if cancelled_by_signal => {
            info!(target: "crabmate", "chat stream 任务已取消 job_id={}", job_id);
            // 本轮 partial 输出已在 `messages`（agent 已 push + 提交视图）；落盘使下一轮上下文可见。
            let _ = save_partial_turn_best_effort(PartialTurnSaveParams {
                app,
                conversation_id,
                messages,
                expected_revision,
                request_agent_role,
                request_session_mode,
                request_permission_level,
                job_id,
                archive_rows: crate::conversation_store::archive_rows_from_structural_commit(
                    &outcome.commit,
                ),
            })
            .await;
            (false, true, None, StreamEndReason::Cancelled)
        }
        Ok(outcome) => {
            let fallback_emitted =
                emit_missing_final_response_fallback_if_needed(flight, sse_tx, job_id, messages)
                    .await;
            // #1472：verdict 先绑成变量，终态帧要用它的 `missing`。
            let verdict = flight.completion_verdict();
            let end_reason =
                completed_turn_end_reason(fallback_emitted, truncated, messages, verdict.as_ref());
            let ended_missing = ended_missing_for(end_reason, verdict.as_ref());
            let tiktoken_prompt_tokens =
                crate::agent::tiktoken_prompt_tokens::prompt_token_count_vendor_shaped_for_session(
                    cfg_snap, messages,
                );
            // Phase E1：先发非终态 `stream_draining`（解除「模型生成中」），再落盘 →
            // `conversation_saved` → 可选 snapshot → **最后** `RUN_FINISHED`。
            emit_stream_draining(sse_tx, job_id).await;
            // 计时起点取在 `stream_draining` **入队之后**，与 §16.6 的口径一致
            // （第一段 = draining 入队 → saved 入队）。
            let draining_at = Instant::now();
            match post_turn_web_prepare_and_save(PostTurnWebPrepareParams {
                app,
                queue_deps,
                cfg_snap,
                conversation_id,
                messages,
                expected_revision,
                request_agent_role,
                request_session_mode,
                request_permission_level,
                structural_commit: outcome.commit,
            })
            .await
            {
                crate::SaveConversationOutcome::Saved => {
                    let mut saved_at: Option<Instant> = None;
                    if let Some(new_rev) = load_saved_revision(app, conversation_id).await {
                        // `#1455` C 步：把「写回后的 revision」交给收尾方（入队续跑用）。
                        if let Some(sink) = saved_revision_sink
                            && let Ok(mut slot) = sink.lock()
                        {
                            *slot = Some(new_rev);
                        }
                        let line =
                            crate::sse::encode_message(crate::sse::SsePayload::ConversationSaved {
                                saved: crate::sse::ConversationSavedBody {
                                    revision: new_rev,
                                    tiktoken_prompt_tokens: tiktoken_prompt_tokens.clone(),
                                },
                            });
                        let _ = crate::sse::send_string_logged(
                            sse_tx,
                            line,
                            "chat_job_queue::stream conversation_saved",
                        )
                        .await;
                        saved_at = Some(Instant::now());
                        super::plan_artifact_sse::emit_if_any(flight, messages, new_rev, sse_tx)
                            .await;
                    }
                    // 落盘之后：已 strip 注入，形状贴近会话 store（非流式中途视图）。
                    let snapshot_state = serde_json::json!({
                        "phase": "stream_ended",
                        "messages": messages.iter().map(|m| {
                            serde_json::json!({
                                "role": m.role,
                                "content": crate::types::message_content_as_str(&m.content),
                                "reasoning": m.reasoning_content,
                                "tool_calls": m.tool_calls,
                            })
                        }).collect::<Vec<_>>(),
                    });
                    crate::sse::send_state_snapshot_sse(sse_tx, snapshot_state).await;
                    emit_stream_ended_once(
                        sse_tx,
                        job_id,
                        end_reason,
                        ended_missing,
                        stream_ended_sent,
                        "chat_job_queue::stream stream_ended",
                        tiktoken_prompt_tokens.clone(),
                    )
                    .await;
                    log_finish_timing(job_id, conversation_id, draining_at, saved_at);
                    (true, false, None, end_reason)
                }
                crate::SaveConversationOutcome::Conflict => {
                    // 勿先发成功终态：冲突错误在前，worker 再发 `RUN_FINISHED`(conflict)。
                    let err_line = crate::conversation_conflict_sse_line(request_id.clone());
                    let _ = crate::sse::send_string_logged(
                        sse_tx,
                        err_line,
                        "chat_job_queue::stream conversation_conflict",
                    )
                    .await;
                    (
                        false,
                        false,
                        Some("conversation_conflict".to_string()),
                        StreamEndReason::Conflict,
                    )
                }
            }
        }
        Err(e) => {
            let e_text = e.to_string();
            match e.job_queue_stream_outcome_kind(cancelled_by_signal) {
                AgentTurnJobOutcomeKind::UserCancelled => {
                    info!(
                        target: "crabmate",
                        "chat stream 任务已取消 job_id={} reason={}",
                        job_id,
                        e_text
                    );
                    // `run_agent_turn` 已在 Err 中断路径把本轮部分输出**仅追加**写回 `messages`
                    // （无压缩 ⇒ 无归档行）；此处落盘使下一轮上下文可见。
                    let _ = save_partial_turn_best_effort(PartialTurnSaveParams {
                        app,
                        conversation_id,
                        messages,
                        expected_revision,
                        request_agent_role,
                        request_session_mode,
                        request_permission_level,
                        job_id,
                        archive_rows: Vec::new(),
                    })
                    .await;
                    (false, true, None, StreamEndReason::Cancelled)
                }
                AgentTurnJobOutcomeKind::FailureEmitSseError => {
                    error!(
                        target: "crabmate",
                        "chat stream 任务失败 job_id={} err_kind=agent_turn {}",
                        job_id,
                        e.diag_log_kv(),
                    );
                    let err_body =
                        e.sse_error_payload_with_request_id(Some(job_id), request_id.clone());
                    let err_line =
                        crate::sse::encode_message(crate::sse::SsePayload::Error(err_body));
                    let _ = crate::sse::send_string_logged(
                        sse_tx,
                        err_line,
                        "chat_job_queue::stream agent_turn_error",
                    )
                    .await;
                    (
                        false,
                        false,
                        e.short_detail_for_job_log(),
                        StreamEndReason::NoOutput,
                    )
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{current_turn_has_visible_assistant_output, strip_persist_injections};
    use crate::types::{
        CRABMATE_CONTEXT_SUMMARY_NAME, CRABMATE_FIRST_TURN_WORKSPACE_CONTEXT_NAME,
        CRABMATE_LONG_TERM_MEMORY_NAME, CRABMATE_PLANNER_TOOL_CALL_REJECT_NAME,
        CRABMATE_WORKSPACE_CHANGELIST_NAME, FunctionCall, Message, ToolCall,
    };

    /// ADR §3.7.1：净化链**保留**基线摘要与首轮工作区画像，**剔除**其余注入。
    #[test]
    fn strip_persist_injections_keeps_summary_and_profile_drops_rest() {
        let mut messages = vec![
            Message::user_only("真实问题"),
            Message::user_server_injection(CRABMATE_LONG_TERM_MEMORY_NAME, "长期记忆注入"),
            Message::user_server_injection(CRABMATE_WORKSPACE_CHANGELIST_NAME, "变更集注入"),
            Message::user_server_injection(
                CRABMATE_PLANNER_TOOL_CALL_REJECT_NAME,
                "规划轮拒绝重写",
            ),
            Message::user_context_summary_injection("基线摘要"),
            Message::user_first_turn_workspace_context("首轮工作区画像"),
            Message::system_execution_constraint_hint("执行约束临时 system"),
        ];
        strip_persist_injections(&mut messages);
        let names: Vec<Option<String>> = messages.iter().map(|m| m.name.clone()).collect();
        assert_eq!(
            names,
            vec![
                None,
                Some(CRABMATE_CONTEXT_SUMMARY_NAME.to_string()),
                Some(CRABMATE_FIRST_TURN_WORKSPACE_CONTEXT_NAME.to_string()),
            ]
        );
    }

    /// 中断回落时 `messages` 尾部可能残留注入的 `role==user` 消息（编排 / LTM / 变更集）；
    /// 可见性判定必须在 strip **之后**进行，否则 `rposition(role=="user")` 的锚点会落到尾部注入上，
    /// 令本轮真正的助手部分输出被判为「非本轮」而静默跳过落盘。
    #[test]
    fn visibility_check_after_strip_keeps_interrupted_partial_output() {
        let mut messages = vec![
            Message::user_only("真实问题"),
            Message::assistant_only("被中断前的部分输出"),
            Message::user_server_injection(CRABMATE_LONG_TERM_MEMORY_NAME, "尾部注入"),
        ];
        // strip 前：锚点被尾部注入顶走，助手输出被判为非本轮。
        assert!(
            !current_turn_has_visible_assistant_output(&messages),
            "strip 前应因注入锚点错位而判定为无可见输出"
        );
        strip_persist_injections(&mut messages);
        assert!(
            current_turn_has_visible_assistant_output(&messages),
            "strip 后应识别到本轮被中断的部分助手输出"
        );
    }

    /// 取消常停在 `assistant(tool_calls=[半截 arguments])` 且本轮没有正文：结构修复会丢弃该残片，
    /// 使助手变成空消息。可见性必须在修复**之前**取快照，否则这一轮（连同本轮 user 消息）
    /// 会被整体跳过落盘，用户在服务端历史里丢失自己的输入。
    #[test]
    fn visibility_snapshot_before_tool_call_repair_keeps_cancelled_turn() {
        let mut messages = vec![
            Message::user_only("继续"),
            Message {
                role: "assistant".to_string(),
                content: None,
                reasoning_content: None,
                reasoning_details: None,
                tool_calls: Some(vec![ToolCall {
                    id: "call_truncated".to_string(),
                    typ: "function".to_string(),
                    function: FunctionCall {
                        name: "run_command".to_string(),
                        arguments: "{\"command\":\"sleep\"".to_string(),
                    },
                }]),
                name: None,
                tool_call_id: None,
            },
        ];
        assert!(
            current_turn_has_visible_assistant_output(&messages),
            "半截 tool_calls 在修复前应算作可见输出"
        );
        let repaired =
            crate::cm_agent::message_pipeline::complete_pending_tool_responses_for_persistence(
                &mut messages,
            );
        assert_eq!(repaired, 0, "非法 arguments 的残片应被丢弃而不是补占位");
        assert!(messages[1].tool_calls.is_none(), "残片应已丢弃");
        assert!(
            !current_turn_has_visible_assistant_output(&messages),
            "修复后助手为空；因此调用方必须使用修复前的快照判定可见性"
        );
    }
}
