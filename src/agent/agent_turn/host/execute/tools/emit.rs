use log::info;
use tokio::sync::mpsc;

use crate::agent::per_coord::PerCoordinator;
use crate::clarification_questionnaire_body_if_tool_ok;
use crate::cm_tool_result::parse_tool_output;
use crate::config::AgentConfig;
use crate::sse::{
    SseEncoder, SsePayload, ThinkingTraceBody, ToolCallSummary, TurnSegmentStartBody,
    send_sse_control_payload_optional,
};
use crate::types::{Message, message_content_byte_len_for_estimate};

use super::EmitToolResultParams;
use super::emit_common::{emit_sse_tool_result, summarize_tool_call_args};

fn context_snapshot_for_trace(messages: &[Message]) -> String {
    const MAX: usize = 600;
    let n = messages.len();
    let parts: Vec<String> = messages
        .iter()
        .rev()
        .take(6)
        .rev()
        .map(|m| {
            let role = m.role.as_str();
            let mut c = message_content_byte_len_for_estimate(&m.content);
            if let Some(ref r) = m.reasoning_content {
                c = c.saturating_add(r.len());
            }
            format!("{role}:~{c}b")
        })
        .collect();
    let mut s = format!("messages={n} [{}]", parts.join(", "));
    if s.len() > MAX {
        s = crate::cm_tools::tools::output_util::truncate_to_char_boundary(&s, MAX);
        s.push('…');
    }
    s
}

pub(super) async fn emit_thinking_trace_sse(
    out: Option<&mpsc::Sender<String>>,
    cfg: &AgentConfig,
    body: ThinkingTraceBody,
    encoder: &dyn SseEncoder,
) {
    if !cfg.agent_thinking_trace.agent_thinking_trace_enabled {
        return;
    }
    let Some(tx) = out else {
        return;
    };
    let _ = crate::sse::send_string_logged(
        tx,
        encoder.encode(&SsePayload::ThinkingTrace { trace: body }),
        "execute_tools::thinking_trace",
    )
    .await;
}

/// SSE：`SsePayload::ToolRunning`（`out` 为 `None` 时 no-op）。
pub(super) async fn emit_sse_tool_running(
    out: Option<&mpsc::Sender<String>>,
    tool_running: bool,
    log_label: &'static str,
    encoder: &dyn SseEncoder,
) {
    let Some(tx) = out else {
        return;
    };
    let _ = crate::sse::send_string_logged(
        tx,
        encoder.encode(&SsePayload::ToolRunning { tool_running }),
        log_label,
    )
    .await;
}

pub(super) async fn emit_timeline_log_sse(
    out: Option<&mpsc::Sender<String>>,
    sse_control_mirror: Option<&crate::sse::SseControlMirror>,
    kind: &str,
    title: String,
    detail: Option<String>,
    log_label: &'static str,
    encoder: &dyn SseEncoder,
) {
    crate::turn_replay_dump::append_turn_replay_event_if_configured(
        kind,
        title.as_str(),
        detail.as_deref(),
    );
    let payload = SsePayload::TimelineLog {
        log: crate::sse::protocol::TimelineLogBody {
            kind: kind.to_string(),
            title,
            detail,
        },
    };
    let _ = send_sse_control_payload_optional(out, sse_control_mirror, payload, log_label, encoder)
        .await;
}

pub(super) async fn emit_tool_result_sse_and_append(
    messages: &mut Vec<Message>,
    per_coord: &mut PerCoordinator,
    p: EmitToolResultParams<'_>,
    encoder: &dyn SseEncoder,
) {
    let tool_t0 = std::time::Instant::now();
    let EmitToolResultParams {
        cfg,
        tool_outcome_recorder,
        control,
        name,
        args,
        id,
        result,
        facts,
        reflection_inject,
        envelope_ctx,
    } = p;
    let out = control.out;
    let sse_control_mirror = control.sse_control_mirror;
    let tool_summary = summarize_tool_call_args(name, args);
    let mut parsed_for_timeline = parse_tool_output(name, result.as_str());
    // #1430：执行层直给的成败优先；`facts` 未知时等价于接线前（仍按正文反推）。
    parsed_for_timeline.apply_outcome_facts(&facts);

    emit_sse_tool_result(
        out,
        sse_control_mirror.as_ref(),
        name,
        result.as_str(),
        tool_summary.clone(),
        envelope_ctx,
        &facts,
        reflection_inject.as_ref(),
        encoder,
    )
    .await;

    if let Some(body) = clarification_questionnaire_body_if_tool_ok(name, args, result.as_str()) {
        let payload = SsePayload::ClarificationQuestionnaire {
            clarification_questionnaire: body,
        };
        let _ = send_sse_control_payload_optional(
            out,
            sse_control_mirror.as_ref(),
            payload,
            "clarification_questionnaire",
            encoder,
        )
        .await;
    }

    let status = if parsed_for_timeline.ok {
        "ok"
    } else {
        "failed"
    };
    let detail = tool_summary.as_ref().map(|s| {
        format!(
            "status={status}, summary={s}, exit_code={}",
            parsed_for_timeline
                .exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "-".to_string())
        )
    });
    emit_timeline_log_sse(
        out,
        sse_control_mirror.as_ref(),
        "tool_step_finished",
        name.to_string(),
        detail,
        "execute_tools::timeline tool_step_finished",
        encoder,
    )
    .await;
    crate::turn_replay_dump::append_turn_replay_event_json_if_configured(
        "tool_call_finished",
        name,
        Some(&serde_json::json!({
            "tool_call_id": id,
            "tool_name": name,
            "execution_mode": envelope_ctx.map(|e| e.execution_mode),
            "parallel_batch_id": envelope_ctx.and_then(|e| e.parallel_batch_id),
            "ok": parsed_for_timeline.ok,
            "exit_code": parsed_for_timeline.exit_code,
            "error_code": parsed_for_timeline.error_code,
            "failure_category": parsed_for_timeline
                .error_code
                .as_deref()
                .map(|c| crate::cm_tool_result::failure_category_for_error_code(c).as_str().to_string()),
            "retryable": crate::cm_tool_result::tool_error_retryable_heuristic(
                parsed_for_timeline.error_code.as_deref()
            ),
            "summary": tool_summary,
            "stdout_preview": crate::redact::preview_chars(&parsed_for_timeline.stdout, 1200),
            "stdout_preview_truncated": parsed_for_timeline.stdout.chars().count() > 1200,
            "stderr_preview": crate::redact::preview_chars(&parsed_for_timeline.stderr, 1200),
            "stderr_preview_truncated": parsed_for_timeline.stderr.chars().count() > 1200,
            "result_preview": crate::redact::single_line_preview(result.as_str(), 1200),
            "result_preview_truncated": result.chars().count() > 1200,
            "tool_elapsed_ms": tool_t0.elapsed().as_millis(),
            "phase": "tool_execution",
        })),
    );

    tool_outcome_recorder.record_tool_outcome(
        cfg.as_ref(),
        name,
        result.as_str(),
        tool_summary.clone(),
        envelope_ctx.as_ref(),
        &facts,
    );
    tool_outcome_recorder.record_tool_execution_trace(
        name,
        id,
        args,
        parsed_for_timeline.ok,
        tool_t0.elapsed().as_millis() as u64,
    );

    // `crabmate_tool` 信封恒开（#1440）：`role: tool` 只有这一种形态。
    // 复用已按执行层事实覆盖过的那份 parse，避免同一正文再解析一次。
    // 这里是写进模型历史的 `crabmate_tool.summary`（信封恒写字符串），**不是** SSE 展示面：
    // SSE `tool_call.summary` 已改为推不出来就不下发（#1604），此处保留兜底以免信封出现空字段。
    let summary_str = tool_summary
        .clone()
        .unwrap_or_else(|| format!("tool: {name}"));
    let content_for_model = crate::cm_tool_result::encode_tool_message_envelope_v1(
        name,
        summary_str,
        &parsed_for_timeline,
        &result,
        envelope_ctx.as_ref(),
    );

    PerCoordinator::append_tool_result_and_reflection(
        per_coord,
        messages,
        id.to_string(),
        content_for_model,
        reflection_inject,
    );

    emit_thinking_trace_sse(
        out,
        cfg.as_ref(),
        ThinkingTraceBody {
            op: "tool_done".into(),
            node_id: Some(format!("tool:{name}")),
            parent_id: None,
            title: Some(name.to_string()),
            chunk: None,
            context_snapshot: Some(context_snapshot_for_trace(messages)),
        },
        encoder,
    )
    .await;
}

pub(super) async fn emit_turn_segment_start_before_tool_sse(
    out: Option<&mpsc::Sender<String>>,
    sse_control_mirror: Option<&crate::sse::SseControlMirror>,
    tool_call_id: &str,
    encoder: &dyn SseEncoder,
) {
    if out.is_none() && sse_control_mirror.is_none() {
        return;
    }
    let payload = SsePayload::TurnSegmentStart {
        start: TurnSegmentStartBody {
            segment_id: format!("seg-before-{tool_call_id}"),
            kind: "commentary".to_string(),
            before_tool_call_id: Some(tool_call_id.to_string()),
        },
    };
    let _ = send_sse_control_payload_optional(
        out,
        sse_control_mirror,
        payload,
        "execute_tools::turn_segment_start",
        encoder,
    )
    .await;
}

pub(super) async fn emit_turn_tool_phase_end_sse(
    out: Option<&mpsc::Sender<String>>,
    sse_control_mirror: Option<&crate::sse::SseControlMirror>,
    encoder: &dyn SseEncoder,
) {
    if out.is_none() && sse_control_mirror.is_none() {
        return;
    }
    let payload = SsePayload::TurnToolPhaseEnd {
        turn_tool_phase_end: true,
    };
    let _ = send_sse_control_payload_optional(
        out,
        sse_control_mirror,
        payload,
        "execute_tools::turn_tool_phase_end",
        encoder,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn emit_tool_call_summary_sse(
    out: Option<&mpsc::Sender<String>>,
    sse_control_mirror: Option<&crate::sse::SseControlMirror>,
    cfg: &AgentConfig,
    tool_call_id: &str,
    name: &str,
    args: &str,
    messages: &[Message],
    encoder: &dyn SseEncoder,
    permission: Option<&dyn crate::cm_agent::permission::PolicyEngine>,
) {
    let args_preview = crate::redact::tool_arguments_preview_for_sse(args);
    // #1604：推不出来就是 `None`，SSE `tool_call` 帧里**省略** `summary` 键，不下发占位文案。
    let summary = super::batch_dispatch::tool_call_summary_from_args(name, args);
    let arguments_preview = Some(args_preview.clone());
    let arguments = cfg
        .tool_transcript
        .sse_tool_call_include_arguments
        .then(|| crate::redact::tool_arguments_redacted_for_sse(args));

    let args_for_log = crate::redact::tool_arguments_preview_for_log(args);
    info!(
        target: "crabmate::tool_call",
        "[tool_call] name={} args={}",
        name,
        args_for_log
    );
    crate::turn_replay_dump::append_turn_replay_event_json_if_configured(
        "tool_call_started",
        name,
        Some(&serde_json::json!({
            "tool_call_id": tool_call_id,
            "tool_name": name,
            "summary": summary,
            "args_preview": args_preview,
            "args_preview_truncated": args.chars().count() > 1200,
            "phase": "tool_execution",
        })),
    );

    if out.is_none() && sse_control_mirror.is_none() {
        return;
    }

    emit_turn_segment_start_before_tool_sse(out, sse_control_mirror, tool_call_id, encoder).await;

    let payload = SsePayload::ToolCall {
        tool_call: ToolCallSummary {
            name: name.to_string(),
            summary,
            goal_id: None,
            tool_call_id: Some(tool_call_id.to_string()),
            arguments_preview,
            arguments,
            // 设计 §11.3：时间线条目带上本回合等级，事后不必回翻请求/配置快照。
            permission_level: permission.map(|c| c.level().as_str().to_string()),
        },
    };
    let _ = send_sse_control_payload_optional(
        out,
        sse_control_mirror,
        payload,
        "execute_tools::tool_call summary",
        encoder,
    )
    .await;
    emit_thinking_trace_sse(
        out,
        cfg,
        ThinkingTraceBody {
            op: "tool_call".into(),
            node_id: Some(format!("tool:{name}")),
            parent_id: None,
            title: Some(name.to_string()),
            chunk: None,
            context_snapshot: Some(context_snapshot_for_trace(messages)),
        },
        encoder,
    )
    .await;
}
