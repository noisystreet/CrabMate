//! OpenAI 兼容 SSE：`data:` 行扫描、JSON delta 解析、工具调用累积与可选 `mpsc` 增量下发。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::StreamExt;
use tokio::sync::mpsc::Sender;

use crate::cm_types::{StreamChoice, StreamDelta};

use crate::cm_llm::call_error::LlmCallError;
use crate::cm_llm::stream_host::StreamChatHost;

use super::sse_turn_segment_emit::{
    IngestSseToolCallsFrame, emit_turn_segment_end_if_open, ingest_sse_tool_calls_from_delta,
};

#[inline]
async fn emit_thinking_trace_if(
    host: &dyn StreamChatHost,
    enabled: bool,
    out: Option<&Sender<String>>,
    chunk: &str,
    answer_phase: bool,
    coop_cancel: Option<&AtomicBool>,
) -> std::io::Result<()> {
    if !enabled {
        return Ok(());
    }
    let Some(tx) = out else {
        return Ok(());
    };
    let line = if answer_phase {
        host.encode_thinking_trace_answer_phase_sse()
    } else {
        host.encode_thinking_trace_reasoning_delta_sse(chunk)
    };
    let _ = sse_out_send(
        host,
        tx,
        line,
        "llm::stream_chat thinking_trace",
        coop_cancel,
    )
    .await;
    Ok(())
}

/// 将单次 `delta.reasoning_content` 转为应追加到 [`IngestSseState::reasoning_acc`] 的片段。
#[inline]
fn reasoning_content_delta_fragment<'a>(acc: &str, s: &'a str) -> &'a str {
    if s.starts_with(acc) && s.len() >= acc.len() {
        &s[acc.len()..]
    } else {
        s
    }
}

#[inline]
pub(super) async fn sse_out_send(
    host: &dyn StreamChatHost,
    tx: &Sender<String>,
    line: String,
    context: &'static str,
    coop_cancel: Option<&AtomicBool>,
) -> bool {
    host.sse_out_send(tx, line, context, coop_cancel).await
}

struct AccumulateReasoningStreamDeltaCtx<'a> {
    host: &'a dyn StreamChatHost,
    reasoning_acc: &'a mut String,
    out: Option<&'a Sender<String>>,
    coop_cancel: Option<&'a AtomicBool>,
    thinking_trace_enabled: bool,
}

async fn accumulate_reasoning_stream_delta(
    fragment: &str,
    ctx: &mut AccumulateReasoningStreamDeltaCtx<'_>,
) -> std::io::Result<()> {
    if fragment.is_empty() {
        return Ok(());
    }
    ctx.reasoning_acc.push_str(fragment);
    if let Some(tx) = ctx.out {
        let line = ctx.host.encode_reasoning_content_sse(fragment);
        let _ = sse_out_send(
            ctx.host,
            tx,
            line,
            "llm::stream_chat ingest delta (reasoning)",
            ctx.coop_cancel,
        )
        .await;
        emit_thinking_trace_if(
            ctx.host,
            ctx.thinking_trace_enabled,
            Some(tx),
            fragment,
            false,
            ctx.coop_cancel,
        )
        .await?;
    }
    Ok(())
}

struct MinimaxReasoningDetailsCtx<'a> {
    host: &'a dyn StreamChatHost,
    snaps: &'a mut Vec<String>,
    reasoning_acc: &'a mut String,
    out: Option<&'a Sender<String>>,
    coop_cancel: Option<&'a AtomicBool>,
    thinking_trace_enabled: bool,
}

async fn accumulate_minimax_reasoning_details_deltas(
    details: &[serde_json::Value],
    ctx: MinimaxReasoningDetailsCtx<'_>,
) -> std::io::Result<()> {
    let MinimaxReasoningDetailsCtx {
        host,
        snaps,
        reasoning_acc,
        out,
        coop_cancel,
        thinking_trace_enabled,
    } = ctx;
    while snaps.len() < details.len() {
        snaps.push(String::new());
    }
    for (i, d) in details.iter().enumerate() {
        let Some(obj) = d.as_object() else {
            continue;
        };
        let Some(serde_json::Value::String(t)) = obj.get("text") else {
            continue;
        };
        let snap = &mut snaps[i];
        let fragment = if t.starts_with(snap.as_str()) && t.len() >= snap.len() {
            &t[snap.len()..]
        } else {
            t.as_str()
        };
        accumulate_reasoning_stream_delta(
            fragment,
            &mut AccumulateReasoningStreamDeltaCtx {
                host,
                reasoning_acc,
                out,
                coop_cancel,
                thinking_trace_enabled,
            },
        )
        .await?;
        snap.clear();
        snap.push_str(t);
    }
    Ok(())
}

pub(super) async fn flush_sse_delta_buffer(
    host: &dyn StreamChatHost,
    pending: &mut String,
    tx: Option<&Sender<String>>,
    coop_cancel: Option<&AtomicBool>,
) {
    if let Some(t) = tx
        && !pending.is_empty()
    {
        let line = host.encode_answer_content_sse(&std::mem::take(pending));
        let _ = sse_out_send(
            host,
            t,
            line,
            "llm::stream_chat flush_sse_delta_buffer",
            coop_cancel,
        )
        .await;
    }
}

pub(super) struct IngestSseState<'a> {
    pub(super) host: &'a dyn StreamChatHost,
    pub(super) out: Option<&'a Sender<String>>,
    pub(super) pending_sse_delta: &'a mut String,
    pub(super) reasoning_acc: &'a mut String,
    pub(super) content_acc: &'a mut String,
    pub(super) finish_reason: &'a mut String,
    pub(super) tool_calls_acc: &'a mut Vec<(String, String, String, String)>,
    pub(super) parsing_tool_calls_notified: &'a mut bool,
    pub(super) turn_segment_open: &'a mut Option<String>,
    pub(super) turn_segment_emitted_ids: &'a mut HashSet<String>,
    pub(super) minimax_reasoning_snaps: &'a mut Vec<String>,
    pub(super) coop_cancel: Option<&'a AtomicBool>,
    pub(super) thinking_trace_enabled: bool,
    /// SSE 末尾帧提取的 usage。
    pub(super) usage: &'a mut Option<crate::cm_types::Usage>,
    /// 无法反序列化为 `StreamChunk` 的 data 帧计数（**兼容性观测面**）。
    ///
    /// **静默丢弃仍是行为**（不打断流：网关多给一个字段就整段失败更糟），但不该不可见：
    /// 网关少一个必填字段（如收尾帧没有 `delta`）时，症状是「回答莫名少一段」而不是报错。
    pub(super) dropped_chunks: &'a mut u32,
}

/// 取 SSE 行的 `data:` 载荷。**冒号后的单个空格是可选的**（SSE 规范如此）：有的网关发
/// `data: {…}`，有的发 `data:{…}`。
///
/// 后者原先因 `strip_prefix("data: ")` 不匹配，被当成「非 data 行」**静默忽略**——连
/// `dropped_chunks` 都进不去（那时还没走到解析）。非 data 行（`: keepalive` 注释、`event:`、
/// 空行）返回 `None`，由调用方跳过。
fn sse_data_payload(line: &str) -> Option<&str> {
    line.strip_prefix("data:").map(str::trim)
}

async fn ingest_sse_residual_buffer_if_needed(
    stream_done: bool,
    buf: &[u8],
    state: IngestSseState<'_>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if stream_done || buf.is_empty() {
        return Ok(());
    }
    let line = String::from_utf8_lossy(buf);
    let line = line.trim();
    let Some(payload) = sse_data_payload(line) else {
        return Ok(());
    };
    if payload == "[DONE]" {
        return Ok(());
    }
    ingest_sse_data_payload(payload, state)
        .await
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?;
    Ok(())
}

async fn ingest_openai_sse_trimmed_line(
    line: &str,
    state: IngestSseState<'_>,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let Some(payload) = sse_data_payload(line) else {
        return Ok(false);
    };
    if payload == "[DONE]" {
        return Ok(true);
    }
    ingest_sse_data_payload(payload, state)
        .await
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?;
    Ok(false)
}

struct IngestSseReasoningFrame<'a> {
    host: &'a dyn StreamChatHost,
    delta: &'a StreamDelta,
    reasoning_acc: &'a mut String,
    minimax_reasoning_snaps: &'a mut Vec<String>,
    out: Option<&'a Sender<String>>,
    coop_cancel: Option<&'a AtomicBool>,
    thinking_trace_enabled: bool,
}

struct IngestSseContentFrame<'a> {
    host: &'a dyn StreamChatHost,
    delta: &'a StreamDelta,
    content_acc: &'a mut String,
    pending_sse_delta: &'a mut String,
    out: Option<&'a Sender<String>>,
    coop_cancel: Option<&'a AtomicBool>,
    thinking_trace_enabled: bool,
}

#[inline]
fn ingest_sse_apply_finish_reason(finish_reason: &mut String, choice: &StreamChoice) {
    if let Some(reason) = choice.finish_reason.as_ref().filter(|r| !r.is_empty()) {
        *finish_reason = reason.clone();
    }
}

async fn ingest_sse_reasoning_from_delta(
    frame: IngestSseReasoningFrame<'_>,
) -> std::io::Result<()> {
    let IngestSseReasoningFrame {
        host,
        delta,
        reasoning_acc,
        minimax_reasoning_snaps,
        out,
        coop_cancel,
        thinking_trace_enabled,
    } = frame;
    let has_reasoning_details = delta
        .reasoning_details
        .as_ref()
        .is_some_and(|d| !d.is_empty());
    if let Some(ref s) = delta.reasoning_content
        && !s.is_empty()
        && !has_reasoning_details
    {
        let fragment = reasoning_content_delta_fragment(reasoning_acc.as_str(), s.as_str());
        if !fragment.is_empty() {
            accumulate_reasoning_stream_delta(
                fragment,
                &mut AccumulateReasoningStreamDeltaCtx {
                    host,
                    reasoning_acc,
                    out,
                    coop_cancel,
                    thinking_trace_enabled,
                },
            )
            .await?;
        }
    }
    if let Some(ref details) = delta.reasoning_details
        && !details.is_empty()
    {
        accumulate_minimax_reasoning_details_deltas(
            details,
            MinimaxReasoningDetailsCtx {
                host,
                snaps: minimax_reasoning_snaps,
                reasoning_acc,
                out,
                coop_cancel,
                thinking_trace_enabled,
            },
        )
        .await?;
    }
    Ok(())
}

async fn ingest_sse_content_from_delta(frame: IngestSseContentFrame<'_>) -> std::io::Result<()> {
    let IngestSseContentFrame {
        host,
        delta,
        content_acc,
        pending_sse_delta,
        out,
        coop_cancel,
        thinking_trace_enabled,
    } = frame;
    let Some(s) = delta.content.as_ref() else {
        return Ok(());
    };
    if s.is_empty() {
        return Ok(());
    }
    if content_acc.is_empty()
        && let Some(tx) = out
    {
        // AG-UI: 在首段终答正文前发送 TEXT_MESSAGE_START
        let msg_start = host.encode_text_message_start_sse();
        if !msg_start.is_empty() {
            let _ = sse_out_send(
                host,
                tx,
                msg_start,
                "llm::stream_chat text_message_start",
                coop_cancel,
            )
            .await;
        }
        flush_sse_delta_buffer(host, pending_sse_delta, Some(tx), coop_cancel).await;
        let _ = sse_out_send(
            host,
            tx,
            host.encode_assistant_answer_phase_sse(),
            "llm::stream_chat assistant_answer_phase",
            coop_cancel,
        )
        .await;
        emit_thinking_trace_if(
            host,
            thinking_trace_enabled,
            Some(tx),
            "",
            true,
            coop_cancel,
        )
        .await?;
    }
    content_acc.push_str(s);
    if let Some(tx) = out {
        let line = host.encode_answer_content_sse(s);
        let _ = sse_out_send(
            host,
            tx,
            line,
            "llm::stream_chat ingest delta (content)",
            coop_cancel,
        )
        .await;
    }
    Ok(())
}

pub(super) async fn ingest_sse_data_payload(
    payload: &str,
    state: IngestSseState<'_>,
) -> std::io::Result<()> {
    if payload.is_empty() {
        return Ok(());
    }
    let IngestSseState {
        host,
        out,
        pending_sse_delta,
        reasoning_acc,
        content_acc,
        finish_reason,
        tool_calls_acc,
        parsing_tool_calls_notified,
        turn_segment_open,
        turn_segment_emitted_ids,
        minimax_reasoning_snaps,
        coop_cancel,
        thinking_trace_enabled,
        usage,
        dropped_chunks,
    } = state;
    let Ok(chunk) = serde_json::from_slice::<crate::cm_types::StreamChunk>(payload.as_bytes())
    else {
        *dropped_chunks += 1;
        if *dropped_chunks == 1 {
            // 只记首条：坏流可能整段都缺同一个字段，逐帧打日志会把日志冲垮。
            log::warn!(
                target: "crate::cm_llm",
                "SSE data 帧无法解析为 StreamChunk（本条与后续同类只计数，不中断流）：preview={}",
                crate::text_util::truncate_chars(payload, 120)
            );
        }
        return Ok(());
    };
    // 提取 choices（可能有）
    if let Some(choices) = chunk.choices
        && let Some(choice) = choices.into_iter().next()
    {
        ingest_sse_apply_finish_reason(finish_reason, &choice);
        let delta = choice.delta;
        ingest_sse_reasoning_from_delta(IngestSseReasoningFrame {
            host,
            delta: &delta,
            reasoning_acc,
            minimax_reasoning_snaps,
            out,
            coop_cancel,
            thinking_trace_enabled,
        })
        .await?;
        ingest_sse_content_from_delta(IngestSseContentFrame {
            host,
            delta: &delta,
            content_acc,
            pending_sse_delta,
            out,
            coop_cancel,
            thinking_trace_enabled,
        })
        .await?;
        ingest_sse_tool_calls_from_delta(IngestSseToolCallsFrame {
            host,
            delta,
            tool_calls_acc,
            parsing_tool_calls_notified,
            turn_segment_open,
            turn_segment_emitted_ids,
            pending_sse_delta,
            out,
            coop_cancel,
        })
        .await?;
    }
    // 独立提取 usage（可能出现在无 choices 的末尾帧，也可能与 choices 同在）
    if let Some(u) = chunk.usage {
        *usage = Some(u);
    }
    Ok(())
}

pub(super) struct SseStreamAccum {
    pub(super) reasoning_acc: String,
    pub(super) content_acc: String,
    pub(super) tool_calls_acc: Vec<(String, String, String, String)>,
    pub(super) finish_reason: String,
    /// SSE 末尾帧携带的 usage（含缓存统计）。
    pub(super) usage: Option<crate::cm_types::Usage>,
    /// 层 1：是否观察到正常的 `[DONE]`/收尾帧；为 `false` 且 `finish_reason` 为空说明流被切断。
    pub(super) stream_done: bool,
    /// 无法反序列化的 data 帧条数（`> 0` 即「上游形状和我们不一致」，见 `IngestSseState`）。
    pub(super) dropped_chunks: u32,
}

pub(super) struct ConsumeSseStreamOpts<'a> {
    pub cancel: Option<&'a AtomicBool>,
    pub out: Option<&'a Sender<String>>,
    pub thinking_trace_enabled: bool,
}

struct SseConsumeScratch {
    reasoning_acc: String,
    content_acc: String,
    pending_sse_delta: String,
    tool_calls_acc: Vec<(String, String, String, String)>,
    finish_reason: String,
    parsing_tool_calls_notified: bool,
    turn_segment_open: Option<String>,
    turn_segment_emitted_ids: HashSet<String>,
    minimax_reasoning_snaps: Vec<String>,
    usage: Option<crate::cm_types::Usage>,
    stream_done: bool,
    dropped_chunks: u32,
}

impl SseConsumeScratch {
    fn new() -> Self {
        Self {
            reasoning_acc: String::new(),
            content_acc: String::new(),
            pending_sse_delta: String::new(),
            tool_calls_acc: Vec::new(),
            finish_reason: String::new(),
            parsing_tool_calls_notified: false,
            turn_segment_open: None,
            turn_segment_emitted_ids: HashSet::new(),
            minimax_reasoning_snaps: Vec::new(),
            usage: None,
            stream_done: false,
            dropped_chunks: 0,
        }
    }

    fn ingest_state<'a>(
        &'a mut self,
        host: &'a dyn StreamChatHost,
        out: Option<&'a Sender<String>>,
        cancel: Option<&'a AtomicBool>,
        thinking_trace_enabled: bool,
    ) -> IngestSseState<'a> {
        IngestSseState {
            host,
            out,
            pending_sse_delta: &mut self.pending_sse_delta,
            reasoning_acc: &mut self.reasoning_acc,
            content_acc: &mut self.content_acc,
            finish_reason: &mut self.finish_reason,
            tool_calls_acc: &mut self.tool_calls_acc,
            parsing_tool_calls_notified: &mut self.parsing_tool_calls_notified,
            turn_segment_open: &mut self.turn_segment_open,
            turn_segment_emitted_ids: &mut self.turn_segment_emitted_ids,
            minimax_reasoning_snaps: &mut self.minimax_reasoning_snaps,
            coop_cancel: cancel,
            thinking_trace_enabled,
            usage: &mut self.usage,
            dropped_chunks: &mut self.dropped_chunks,
        }
    }

    fn into_accum(self) -> SseStreamAccum {
        SseStreamAccum {
            reasoning_acc: self.reasoning_acc,
            content_acc: self.content_acc,
            tool_calls_acc: self.tool_calls_acc,
            finish_reason: self.finish_reason,
            usage: self.usage,
            stream_done: self.stream_done,
            dropped_chunks: self.dropped_chunks,
        }
    }
}

enum DrainSseLinesOutcome {
    Continue,
    StreamDone,
    Cancelled,
}

async fn drain_sse_newlines_from_buf(
    buf: &mut Vec<u8>,
    host: &dyn StreamChatHost,
    opts: &ConsumeSseStreamOpts<'_>,
    scratch: &mut SseConsumeScratch,
) -> Result<DrainSseLinesOutcome, Box<dyn std::error::Error + Send + Sync>> {
    let mut consumed = 0usize;
    while let Some(rel_pos) = buf[consumed..].iter().position(|&b| b == b'\n') {
        if opts.cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            buf.drain(..consumed);
            return Ok(DrainSseLinesOutcome::Cancelled);
        }
        let pos = consumed + rel_pos;
        let line = std::str::from_utf8(&buf[consumed..pos])
            .unwrap_or("")
            .trim();
        consumed = pos + 1;
        let done = ingest_openai_sse_trimmed_line(
            line,
            scratch.ingest_state(host, opts.out, opts.cancel, opts.thinking_trace_enabled),
        )
        .await?;
        if done {
            buf.drain(..consumed);
            return Ok(DrainSseLinesOutcome::StreamDone);
        }
    }
    if consumed > 0 {
        buf.drain(..consumed);
    }
    Ok(DrainSseLinesOutcome::Continue)
}

pub(super) async fn consume_openai_sse_byte_stream<S, B>(
    host: &dyn StreamChatHost,
    mut stream: S,
    opts: ConsumeSseStreamOpts<'_>,
) -> Result<SseStreamAccum, Box<dyn std::error::Error + Send + Sync>>
where
    S: futures_util::Stream<Item = Result<B, reqwest::Error>> + Unpin,
    B: AsRef<[u8]>,
{
    let mut buf = Vec::new();
    let mut scratch = SseConsumeScratch::new();

    while let Some(chunk) = stream.next().await {
        if opts.cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            break;
        }
        let chunk = chunk.map_err(LlmCallError::boxed_from_reqwest)?;
        buf.extend_from_slice(chunk.as_ref());

        match drain_sse_newlines_from_buf(&mut buf, host, &opts, &mut scratch).await? {
            DrainSseLinesOutcome::Continue => {}
            DrainSseLinesOutcome::StreamDone => {
                scratch.stream_done = true;
                break;
            }
            DrainSseLinesOutcome::Cancelled => break,
        }
    }

    ingest_sse_residual_buffer_if_needed(
        scratch.stream_done,
        buf.as_slice(),
        scratch.ingest_state(host, opts.out, opts.cancel, opts.thinking_trace_enabled),
    )
    .await?;

    emit_turn_segment_end_if_open(host, opts.out, opts.cancel, &mut scratch.turn_segment_open)
        .await?;

    flush_sse_delta_buffer(host, &mut scratch.pending_sse_delta, opts.out, opts.cancel).await;

    if scratch.dropped_chunks > 0 {
        log::warn!(
            target: "crate::cm_llm",
            "本次流式响应丢弃了 {} 个无法解析的 data 帧（首条已在发生时记录；请检查上游形状是否变了）",
            scratch.dropped_chunks
        );
    }

    Ok(scratch.into_accum())
}

#[cfg(test)]
mod reasoning_delta_tests {
    use super::reasoning_content_delta_fragment;

    #[test]
    fn reasoning_content_delta_empty_acc_is_whole_s() {
        assert_eq!(reasoning_content_delta_fragment("", "hello"), "hello");
    }

    #[test]
    fn reasoning_content_delta_incremental_not_prefix_extends_whole_s() {
        assert_eq!(
            reasoning_content_delta_fragment("hello", " world"),
            " world"
        );
    }

    #[test]
    fn reasoning_content_delta_cumulative_yields_suffix_only() {
        assert_eq!(
            reasoning_content_delta_fragment("The user", "The user is asking"),
            " is asking"
        );
    }

    #[test]
    fn reasoning_content_delta_duplicate_snapshot_yields_empty() {
        assert_eq!(reasoning_content_delta_fragment("same", "same"), "");
    }
}

#[cfg(test)]
mod stream_done_tests {
    use super::*;
    use crate::cm_types::{ChatRequest, Message};

    /// 最小宿主：测试仅关心 `stream_done` 置位，故除 `sse_out_send` 外均不产生副作用。
    pub(super) struct NoopHost;

    #[async_trait::async_trait]
    impl StreamChatHost for NoopHost {
        fn log_chat_request_json_preview_if_enabled(&self, _req: &ChatRequest) {}

        fn assistant_message_preview_for_log(&self, _msg: &Message) -> String {
            String::new()
        }

        fn append_stream_diagnostic_event(&self, _stream_ended: &str, _msg: &Message) {}

        fn llm_call_error_from_http_api(&self, _status_code: u16, _body: &str) -> LlmCallError {
            unreachable!("stream_done 测试不触发 HTTP 错误映射")
        }

        fn boxed_non_stream_chat_parse_error(
            &self,
            _body: &str,
            _parse_err: &serde_json::Error,
        ) -> Box<dyn std::error::Error + Send + Sync> {
            unreachable!("stream_done 测试不触发非流式解析错误")
        }

        async fn sse_out_send(
            &self,
            _tx: &Sender<String>,
            _line: String,
            _context: &'static str,
            _coop_cancel: Option<&AtomicBool>,
        ) -> bool {
            true
        }

        fn encode_assistant_answer_phase_sse(&self) -> String {
            String::new()
        }

        fn encode_parsing_tool_calls_sse(&self) -> String {
            String::new()
        }

        fn encode_turn_segment_start_sse(&self, _tool_call_id: &str) -> String {
            String::new()
        }

        fn encode_turn_segment_end_sse(&self, _segment_id: &str) -> String {
            String::new()
        }

        fn encode_thinking_trace_reasoning_delta_sse(&self, _chunk: &str) -> String {
            String::new()
        }

        fn encode_thinking_trace_answer_phase_sse(&self) -> String {
            String::new()
        }

        fn encode_reasoning_content_sse(&self, chunk: &str) -> String {
            chunk.to_string()
        }

        fn encode_answer_content_sse(&self, chunk: &str) -> String {
            chunk.to_string()
        }

        fn encode_text_message_start_sse(&self) -> String {
            String::new()
        }
    }

    async fn consume(lines: &[&str]) -> SseStreamAccum {
        let mut bytes = Vec::new();
        for line in lines {
            bytes.extend_from_slice(line.as_bytes());
            bytes.push(b'\n');
        }
        let stream = futures_util::stream::iter(vec![Ok::<Vec<u8>, reqwest::Error>(bytes)]);
        consume_openai_sse_byte_stream(
            &NoopHost,
            stream,
            ConsumeSseStreamOpts {
                cancel: None,
                out: None,
                thinking_trace_enabled: false,
            },
        )
        .await
        .expect("SSE 流消费失败")
    }

    // 层 1 回归根基：仅末尾 `[DONE]` 置 `stream_done=true`，缺失时保持 `false`，
    // 供 `streaming_chat_response` 判定「流被切断」。
    #[tokio::test]
    async fn stream_done_true_when_done_sentinel_present() {
        let acc = consume(&[
            "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}",
            "data: [DONE]",
        ])
        .await;
        assert!(acc.stream_done);
        assert!(acc.finish_reason.is_empty());
    }

    #[tokio::test]
    async fn stream_done_false_when_cut_before_done_sentinel() {
        let acc = consume(&["data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}"]).await;
        assert!(!acc.stream_done);
        assert!(acc.finish_reason.is_empty());
    }
}

#[cfg(test)]
#[path = "sse_parser_tests.rs"]
mod sse_parser_tests;
