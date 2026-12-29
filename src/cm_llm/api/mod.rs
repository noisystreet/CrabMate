//! OpenAI 兼容 **`chat/completions`** 的单次 HTTP 调用：SSE/JSON 解析（经 [`StreamChatHost`] 注入侧效应）。

mod error_handler;
mod sse_parser;
mod sse_turn_segment_emit;

use log::{debug, info};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::cm_sse_protocol::StreamEndReason;
use crate::cm_types::llm_config::LlmHttpAuthMode;
use crate::cm_types::{
    ChatRequest, FunctionCall, LLM_CANCELLED_ERROR, Message, MessageContent,
    OPENAI_CHAT_COMPLETIONS_REL_PATH, STREAM_TRUNCATED_FINISH_REASON, ToolCall,
    USER_CANCELLED_FINISH_REASON, Usage, assistant_output_kind, llm_finish_reason_is_truncation,
    merge_reasoning_details_into_reasoning_content, message_content_as_str,
    message_content_byte_len_for_estimate, prepare_tool_call_arguments_for_local_execution,
};

use crate::cm_llm::call_error::LlmCallError;
use crate::cm_llm::chat_params::StreamChatParams;
use crate::cm_llm::stream_host::StreamChatHost;
use error_handler::{
    boxed_non_stream_chat_parse_error, ensure_chat_completions_success,
    log_chat_request_json_preview_if_enabled,
};
use sse_parser::{
    ConsumeSseStreamOpts, SseStreamAccum, consume_openai_sse_byte_stream, sse_out_send,
};

fn tool_calls_from_sse_accum(
    tool_calls_acc: Vec<(String, String, String, String)>,
) -> Option<Vec<ToolCall>> {
    if tool_calls_acc.is_empty() {
        return None;
    }
    Some(
        tool_calls_acc
            .into_iter()
            .map(|(id, typ, name, arguments)| ToolCall {
                id,
                typ,
                function: FunctionCall {
                    name,
                    // 本地执行：非法 JSON 保留原文，避免洗成 `{}` 后误报 Schema 缺 path。
                    // 发往上游仍由 `conversation_messages_to_vendor_body` 做 `{}` 回退。
                    arguments: prepare_tool_call_arguments_for_local_execution(&arguments),
                },
            })
            .collect(),
    )
}

/// 记录缓存命中统计并累积到进程级单例。
///
/// `first_system_hash` 只标识**首条** `system`（见
/// [`crate::cm_llm::vendor_messages::first_system_stability_info`]）：它既是判断「前缀是否
/// 真的没变」的依据，也是把本行日志与 Web 侧 `first_system_compose path=…` 日志对起来的
/// 唯一关联键——`path` 概念只属于 Web 入口，不属共享 LLM 层，故不新增参数也不改结构（#1475）。
fn log_cache_usage(usage: Option<&Usage>, model: &str, first_system_hash: u64) {
    let Some(u) = usage else {
        return;
    };
    let hit = u.prompt_cache_hit_tokens.unwrap_or(0);
    let miss = u.prompt_cache_miss_tokens.unwrap_or(0);
    let total = hit + miss;
    let ratio = if total > 0 {
        hit as f64 / total as f64
    } else {
        0.0
    };
    log::info!(
        target: "crate::cm_llm",
        "prompt_cache model={} first_system_hash={:x} hit={} miss={} ratio={:.1}%",
        model,
        first_system_hash,
        hit,
        miss,
        ratio * 100.0
    );
    crate::cm_llm::cache_stats::LLM_CACHE_AGGREGATE.record(u);
}

/// 在序列化后的请求 JSON 中对 system 消息注入 `cache_control: {"type": "ephemeral"}`。
/// 不修改 `Message` 类型，通过 JSON 后处理实现最小侵入。
///
/// **当前没有任何供应商启用它**（`config/llm_vendors.toml` 里全为 `false`）：
///
/// - DeepSeek 的上下文缓存是**自动**的前缀缓存，官方 kv_cache 文档里没有 `cache_control`
///   字段，显式标记没有额外收益（#1475）；
/// - 若将来要支持 Anthropic 风格网关，该字段应挂在 **content block** 上而不是消息对象顶层，
///   并且需要多个断点（tools 之后、system 之后各一个）才划算。走 OpenAI 兼容
///   `chat/completions` 时 `content` 是字符串、没有 block 概念，所以这里**不应**直接启用，
///   须先在类型层解决「断点放哪」的问题。
fn inject_cache_control_json(mut body: serde_json::Value) -> serde_json::Value {
    let Some(messages) = body.get_mut("messages").and_then(|m| m.as_array_mut()) else {
        return body;
    };
    for msg in messages.iter_mut() {
        if msg.get("role").and_then(|r| r.as_str()) != Some("system") {
            continue;
        }
        if let Some(obj) = msg.as_object_mut() {
            obj.insert(
                "cache_control".to_string(),
                serde_json::json!({"type": "ephemeral"}),
            );
        }
    }
    body
}

fn message_from_sse_accum(acc: SseStreamAccum) -> Message {
    let SseStreamAccum {
        reasoning_acc,
        content_acc,
        tool_calls_acc,
        ..
    } = acc;
    Message {
        role: "assistant".to_string(),
        content: if content_acc.is_empty() {
            None
        } else {
            Some(MessageContent::Text(content_acc))
        },
        reasoning_content: if reasoning_acc.is_empty() {
            None
        } else {
            Some(reasoning_acc)
        },
        reasoning_details: None,
        tool_calls: tool_calls_from_sse_accum(tool_calls_acc),
        name: None,
        tool_call_id: None,
    }
}

fn stream_end_reason_from_finish_and_message(
    finish_reason: &str,
    msg: &Message,
) -> StreamEndReason {
    if finish_reason == USER_CANCELLED_FINISH_REASON {
        return StreamEndReason::Cancelled;
    }
    // 层 1：`finish_reason == "length"`（token 上限）或流被切断的占位，优先于「有无可见输出」判定。
    if llm_finish_reason_is_truncation(finish_reason) {
        return StreamEndReason::Truncated;
    }
    // 层 2：可见输出类别由 `assistant_output_kind` 单一判定；仅思维链不算产出，
    // 否则会与「无正文 / 无 `assistant_answer_phase`」自相矛盾地报 `completed`。
    if assistant_output_kind(msg).counts_as_visible_output() {
        StreamEndReason::Completed
    } else {
        StreamEndReason::NoOutput
    }
}

async fn non_stream_emit_sse_for_assistant(
    host: &dyn StreamChatHost,
    msg: &Message,
    tx: &tokio::sync::mpsc::Sender<String>,
    cancel: Option<&AtomicBool>,
) {
    let r = msg.reasoning_content.as_deref().unwrap_or("");
    let c = message_content_as_str(&msg.content).unwrap_or("");
    if !r.is_empty() {
        let _ = sse_out_send(
            host,
            tx,
            r.to_string(),
            "llm::stream_chat non-stream assistant reasoning",
            cancel,
        )
        .await;
    }
    if !c.is_empty() {
        let _ = sse_out_send(
            host,
            tx,
            host.encode_assistant_answer_phase_sse(),
            "llm::stream_chat non-stream assistant_answer_phase",
            cancel,
        )
        .await;
        let _ = sse_out_send(
            host,
            tx,
            c.to_string(),
            "llm::stream_chat non-stream assistant content",
            cancel,
        )
        .await;
    }
}

async fn non_stream_emit_parsing_tool_calls_if_needed(
    host: &dyn StreamChatHost,
    msg: &Message,
    tx: &tokio::sync::mpsc::Sender<String>,
    cancel: Option<&AtomicBool>,
) {
    if msg.tool_calls.as_ref().is_some_and(|t| !t.is_empty()) {
        let _ = sse_out_send(
            host,
            tx,
            host.encode_parsing_tool_calls_sse(),
            "llm::stream_chat non-stream parsing_tool_calls",
            cancel,
        )
        .await;
    }
}

async fn non_stream_chat_response(
    host: &dyn StreamChatHost,
    res: reqwest::Response,
    out: Option<&tokio::sync::mpsc::Sender<String>>,
    cancel: Option<&AtomicBool>,
    model: &str,
    first_system_hash: u64,
    provider_usage_sink: Option<&std::sync::Arc<std::sync::Mutex<Option<crate::cm_types::Usage>>>>,
) -> Result<(Message, String), Box<dyn std::error::Error + Send + Sync>> {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err(LLM_CANCELLED_ERROR.into());
    }
    let body = res.text().await.map_err(LlmCallError::boxed_from_reqwest)?;
    let parsed: crate::cm_types::ChatResponse = serde_json::from_str(&body)
        .map_err(|e| boxed_non_stream_chat_parse_error(host, &body, &e))?;
    let usage = parsed.usage;
    let choice = parsed.choices.into_iter().next().ok_or_else(
        || -> Box<dyn std::error::Error + Send + Sync> { "非流式响应 choices 为空".into() },
    )?;
    let crate::cm_types::Choice {
        message: mut msg,
        finish_reason,
    } = choice;

    merge_reasoning_details_into_reasoning_content(&mut msg);

    if let Some(tx) = out {
        non_stream_emit_sse_for_assistant(host, &msg, tx, cancel).await;
    }
    if let Some(tx) = out {
        non_stream_emit_parsing_tool_calls_if_needed(host, &msg, tx, cancel).await;
    }
    debug!(
        target: "crabmate",
        "chat completions 非流式响应 finish_reason={} content_len={} tool_calls={} assistant_preview={}",
        finish_reason,
        message_content_byte_len_for_estimate(&msg.content),
        msg.tool_calls.as_ref().map(|t| t.len()).unwrap_or(0),
        host.assistant_message_preview_for_log(&msg)
    );
    let terminal_end_reason = stream_end_reason_from_finish_and_message(&finish_reason, &msg);
    host.append_stream_diagnostic_event(terminal_end_reason.as_str(), &msg);
    log_cache_usage(usage.as_ref(), model, first_system_hash);
    record_provider_usage(provider_usage_sink, usage);
    Ok((msg, finish_reason))
}

fn record_provider_usage(
    sink: Option<&std::sync::Arc<std::sync::Mutex<Option<crate::cm_types::Usage>>>>,
    usage: Option<crate::cm_types::Usage>,
) {
    let (Some(sink), Some(usage)) = (sink, usage) else {
        return;
    };
    if let Ok(mut slot) = sink.lock() {
        *slot = Some(usage);
    }
}

async fn streaming_chat_response(
    host: &dyn StreamChatHost,
    res: reqwest::Response,
    params: &StreamChatParams<'_>,
    model: &str,
    first_system_hash: u64,
) -> Result<(Message, String), Box<dyn std::error::Error + Send + Sync>> {
    let stream = res.bytes_stream();
    let acc = consume_openai_sse_byte_stream(
        host,
        stream,
        ConsumeSseStreamOpts {
            cancel: params.cancel,
            out: params.out,
            thinking_trace_enabled: params.thinking_trace_enabled,
        },
    )
    .await?;

    let cancelled = params.cancel.is_some_and(|c| c.load(Ordering::SeqCst));
    let stream_done = acc.stream_done;
    let finish = if cancelled {
        USER_CANCELLED_FINISH_REASON.to_string()
    } else if acc.finish_reason.is_empty() && !stream_done {
        // 层 1：流在 `[DONE]` 前被切断且上游未给 `finish_reason`（如连接中断/超时）→ 用占位标记截断，
        // 避免静默按「完成」收尾。给了 `finish_reason` 的供应商（即使不发 `[DONE]`）不受影响。
        STREAM_TRUNCATED_FINISH_REASON.to_string()
    } else {
        acc.finish_reason.clone()
    };
    let usage = acc.usage;
    // 兼容性观测：这一轮有多少 data 帧**没解析成功**（形状与 `StreamChunk` 不符，见 `sse_parser`）。
    // 非 0 时循环里已打过一条 warn，这里再落进既有汇总行，便于按会话/模型回溯。
    let dropped_chunks = acc.dropped_chunks;
    let msg = message_from_sse_accum(acc);
    debug!(
        target: "crabmate",
        "chat completions 流式响应拼装完成 finish_reason={} content_len={} tool_calls={} dropped_chunks={} assistant_preview={}",
        finish,
        message_content_byte_len_for_estimate(&msg.content),
        msg.tool_calls.as_ref().map(|t| t.len()).unwrap_or(0),
        dropped_chunks,
        host.assistant_message_preview_for_log(&msg)
    );
    let terminal_end_reason = stream_end_reason_from_finish_and_message(&finish, &msg);
    host.append_stream_diagnostic_event(terminal_end_reason.as_str(), &msg);
    log_cache_usage(usage.as_ref(), model, first_system_hash);
    record_provider_usage(params.provider_usage_sink, usage);
    Ok((msg, finish))
}

/// 请求 chat/completions：`no_stream == false` 时为 SSE 流式；`true` 时为单次 JSON（`stream: false`）。
pub async fn stream_chat(
    params: &StreamChatParams<'_>,
    req: &mut ChatRequest,
) -> Result<(Message, String), Box<dyn std::error::Error + Send + Sync>> {
    let StreamChatParams {
        host,
        client,
        api_key,
        api_base,
        auth_mode,
        out,
        no_stream,
        cancel,
        fold_system_into_user,
        preserve_reasoning_on_assistant_tool_calls,
        preserve_deepseek_thinking_reasoning_roundtrip,
        ..
    } = *params;

    let url = format!(
        "{}/{}",
        api_base.trim_end_matches('/'),
        OPENAI_CHAT_COMPLETIONS_REL_PATH
    );
    info!(
        target: "crabmate",
        "发起 chat 请求 url={} model={} streaming={}",
        url,
        req.model,
        !no_stream
    );

    // #1475 观测：命中率要能归因到具体段落。这里是全仓唯一同时握有「原始 messages」与
    // 后续 usage 的位置——hash 只取**首条** system（缓存匹配面），尾部临时 system
    // （执行约束 hint 等）不参与，否则归因会被末端追加污染。
    let first_system_hash =
        crate::cm_llm::vendor_messages::first_system_stability_info(&req.messages).0;
    let taken = std::mem::take(&mut req.messages);
    req.messages = crate::cm_llm::vendor_messages::conversation_messages_to_vendor_body(
        &taken,
        fold_system_into_user,
        preserve_reasoning_on_assistant_tool_calls,
        preserve_deepseek_thinking_reasoning_roundtrip,
    );
    log_chat_request_json_preview_if_enabled(host, req);
    let model = req.model.clone();
    let api_base_owned = api_base.to_string();
    let uploads = params.chat_uploads_dir.map(std::path::Path::to_path_buf);
    let workspace = params.chat_workspace_root.map(std::path::Path::to_path_buf);
    let mut messages = std::mem::take(&mut req.messages);
    req.messages = tokio::task::spawn_blocking(move || {
        crate::cm_llm::outbound_images::rewrite_messages_for_vendor(
            &mut messages,
            &model,
            &api_base_owned,
            uploads.as_deref(),
            workspace.as_deref(),
        );
        messages
    })
    .await
    .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
    req.stream = Some(!no_stream);

    // 序列化为 JSON，条件注入 cache_control（DeepSeek 等供应商支持）
    let mut body = serde_json::to_value(&req)
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
    if crate::cm_llm::vendor_catalog::resolved_vendor_caps(&req.model, api_base)
        .explicit_cache_control
    {
        body = inject_cache_control_json(body);
    }

    let mut rb = client.post(&url).json(&body);
    if auth_mode == LlmHttpAuthMode::Bearer {
        rb = rb.header("Authorization", format!("Bearer {}", api_key));
    }
    let res = rb.send().await.map_err(LlmCallError::boxed_from_reqwest)?;
    let res = ensure_chat_completions_success(host, res)
        .await
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;

    let model = req.model.clone();
    if no_stream {
        non_stream_chat_response(
            host,
            res,
            out,
            cancel,
            &model,
            first_system_hash,
            params.provider_usage_sink,
        )
        .await
    } else {
        streaming_chat_response(host, res, params, &model, first_system_hash).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reasoning_only_message() -> Message {
        Message {
            role: "assistant".to_string(),
            content: None,
            reasoning_content: Some("先分析一下…".to_string()),
            reasoning_details: None,
            tool_calls: None,
            name: None,
            tool_call_id: None,
        }
    }

    #[test]
    fn reasoning_only_is_no_output_not_completed() {
        // 层 2 回归：仅有思维链不得判 `completed`（否则与「无 phase / 无 final_response」矛盾）。
        assert_eq!(
            stream_end_reason_from_finish_and_message("stop", &reasoning_only_message()),
            StreamEndReason::NoOutput
        );
    }

    #[test]
    fn content_and_cancellation_map_as_expected() {
        assert_eq!(
            stream_end_reason_from_finish_and_message("stop", &Message::assistant_only("终答")),
            StreamEndReason::Completed
        );
        assert_eq!(
            stream_end_reason_from_finish_and_message(
                USER_CANCELLED_FINISH_REASON,
                &Message::assistant_only("终答"),
            ),
            StreamEndReason::Cancelled
        );
        assert_eq!(
            stream_end_reason_from_finish_and_message("stop", &Message::assistant_only("")),
            StreamEndReason::NoOutput
        );
    }

    // 层 1 回归：`length`（token 上限）与流切断占位优先判为 `Truncated`，不再被误报 completed/no_output。
    #[test]
    fn truncation_finish_reasons_map_to_truncated() {
        assert_eq!(
            stream_end_reason_from_finish_and_message("length", &Message::assistant_only("半句")),
            StreamEndReason::Truncated
        );
        assert_eq!(
            stream_end_reason_from_finish_and_message(
                STREAM_TRUNCATED_FINISH_REASON,
                &reasoning_only_message(),
            ),
            StreamEndReason::Truncated
        );
    }
}
