//! LLM 流式解析路径：`tool_call.id` 出现时下发 `turn_segment_start/end`（Turn 布局 Phase 2）。

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use crate::cm_types::StreamDelta;
use tokio::sync::mpsc::Sender;

use crate::cm_llm::stream_host::StreamChatHost;

use super::sse_parser::{flush_sse_delta_buffer, sse_out_send};

fn merge_tool_call_deltas(
    tcs: Vec<crate::cm_types::StreamToolCallDelta>,
    tool_calls_acc: &mut Vec<(String, String, String, String)>,
) {
    for tc in tcs {
        let idx = tc.index;
        while tool_calls_acc.len() <= idx {
            tool_calls_acc.push((
                String::new(),
                "function".to_string(),
                String::new(),
                String::new(),
            ));
        }
        let acc = &mut tool_calls_acc[idx];
        if let Some(id) = tc.id {
            acc.0 = id;
        }
        if let Some(t) = tc.typ {
            acc.1 = t;
        }
        if let Some(f) = tc.function {
            if let Some(n) = f.name {
                acc.2 = n;
            }
            if let Some(a) = f.arguments {
                acc.3.push_str(&a);
            }
        }
    }
}

pub(super) async fn emit_turn_segment_end_if_open(
    host: &dyn StreamChatHost,
    out: Option<&Sender<String>>,
    coop_cancel: Option<&AtomicBool>,
    turn_segment_open: &mut Option<String>,
) -> std::io::Result<()> {
    let Some(segment_id) = turn_segment_open.take() else {
        return Ok(());
    };
    let Some(tx) = out else {
        return Ok(());
    };
    let _ = sse_out_send(
        host,
        tx,
        host.encode_turn_segment_end_sse(segment_id.as_str()),
        "llm::stream_chat turn_segment_end",
        coop_cancel,
    )
    .await;
    Ok(())
}

async fn emit_turn_segment_start_for_tool_call(
    host: &dyn StreamChatHost,
    out: Option<&Sender<String>>,
    coop_cancel: Option<&AtomicBool>,
    tool_call_id: &str,
    turn_segment_open: &mut Option<String>,
    turn_segment_emitted_ids: &mut HashSet<String>,
) -> std::io::Result<()> {
    if tool_call_id.is_empty() || turn_segment_emitted_ids.contains(tool_call_id) {
        return Ok(());
    }
    let Some(tx) = out else {
        turn_segment_emitted_ids.insert(tool_call_id.to_string());
        return Ok(());
    };
    emit_turn_segment_end_if_open(host, Some(tx), coop_cancel, turn_segment_open).await?;
    let _ = sse_out_send(
        host,
        tx,
        host.encode_turn_segment_start_sse(tool_call_id),
        "llm::stream_chat turn_segment_start",
        coop_cancel,
    )
    .await;
    turn_segment_emitted_ids.insert(tool_call_id.to_string());
    *turn_segment_open = Some(format!("seg-before-{tool_call_id}"));
    Ok(())
}

pub(super) struct IngestSseToolCallsFrame<'a> {
    pub host: &'a dyn StreamChatHost,
    pub delta: StreamDelta,
    pub tool_calls_acc: &'a mut Vec<(String, String, String, String)>,
    pub parsing_tool_calls_notified: &'a mut bool,
    pub turn_segment_open: &'a mut Option<String>,
    pub turn_segment_emitted_ids: &'a mut HashSet<String>,
    pub pending_sse_delta: &'a mut String,
    pub out: Option<&'a Sender<String>>,
    pub coop_cancel: Option<&'a AtomicBool>,
}

pub(super) async fn ingest_sse_tool_calls_from_delta(
    frame: IngestSseToolCallsFrame<'_>,
) -> std::io::Result<()> {
    let IngestSseToolCallsFrame {
        host,
        delta,
        tool_calls_acc,
        parsing_tool_calls_notified,
        turn_segment_open,
        turn_segment_emitted_ids,
        pending_sse_delta,
        out,
        coop_cancel,
    } = frame;
    let Some(tcs) = delta.tool_calls else {
        return Ok(());
    };
    if !*parsing_tool_calls_notified && !tcs.is_empty() {
        *parsing_tool_calls_notified = true;
        if let Some(tx) = out {
            flush_sse_delta_buffer(host, pending_sse_delta, Some(tx), coop_cancel).await;
            let _ = sse_out_send(
                host,
                tx,
                host.encode_parsing_tool_calls_sse(),
                "llm::stream_chat parsing_tool_calls notify",
                coop_cancel,
            )
            .await;
        }
    }
    let known_ids: HashSet<String> = tool_calls_acc
        .iter()
        .filter(|t| !t.0.is_empty())
        .map(|t| t.0.clone())
        .collect();
    merge_tool_call_deltas(tcs, tool_calls_acc);
    for (id, _, _, _) in tool_calls_acc.iter() {
        if id.is_empty() || known_ids.contains(id) {
            continue;
        }
        emit_turn_segment_start_for_tool_call(
            host,
            out,
            coop_cancel,
            id.as_str(),
            turn_segment_open,
            turn_segment_emitted_ids,
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::merge_tool_call_deltas;
    use crate::cm_types::{StreamFunctionDelta, StreamToolCallDelta};

    /// 累积形状：`(id, type, name, arguments)`。
    type Acc = Vec<(String, String, String, String)>;

    fn delta(
        index: usize,
        id: Option<&str>,
        name: Option<&str>,
        args: Option<&str>,
    ) -> StreamToolCallDelta {
        StreamToolCallDelta {
            index,
            id: id.map(str::to_string),
            typ: None,
            function: Some(StreamFunctionDelta {
                name: name.map(str::to_string),
                arguments: args.map(str::to_string),
            }),
        }
    }

    fn merge(deltas: Vec<StreamToolCallDelta>) -> Acc {
        let mut acc: Acc = Vec::new();
        merge_tool_call_deltas(deltas, &mut acc);
        acc
    }

    /// 一个工具调用分片到达：`id` / `name` 只在首帧，`arguments` 逐帧续接。
    /// 空串首帧（部分网关会发 `""`）也不能把后续内容吃掉。
    #[test]
    fn fragmented_arguments_concatenate_into_one_call() {
        let acc = merge(vec![
            delta(0, Some("call_1"), Some("read_file"), Some("")),
            delta(0, None, None, Some("{\"pa")),
            delta(0, None, None, Some("th\":\"a.txt\"}")),
        ]);
        assert_eq!(acc.len(), 1);
        assert_eq!(acc[0].0, "call_1");
        assert_eq!(acc[0].1, "function", "缺 typ 时默认 function");
        assert_eq!(acc[0].2, "read_file");
        assert_eq!(acc[0].3, "{\"path\":\"a.txt\"}");
    }

    /// `name` / `id` 每帧都重复发（部分网关如此）——结果必须与只发一次相同。
    #[test]
    fn repeated_id_and_name_are_idempotent() {
        let acc = merge(vec![
            delta(0, Some("call_1"), Some("read_file"), Some("{")),
            delta(0, Some("call_1"), Some("read_file"), Some("}")),
        ]);
        assert_eq!(acc.len(), 1);
        assert_eq!(
            (acc[0].0.as_str(), acc[0].2.as_str()),
            ("call_1", "read_file")
        );
        assert_eq!(acc[0].3, "{}");
    }

    /// 并行多工具：下标各自独立，**交错到达**也不能串味。
    #[test]
    fn interleaved_parallel_tools_stay_separate() {
        let acc = merge(vec![
            delta(0, Some("call_a"), Some("read_file"), Some("{\"path\":")),
            delta(
                1,
                Some("call_b"),
                Some("run_command"),
                Some("{\"command\":"),
            ),
            delta(0, None, None, Some("\"a\"}")),
            delta(1, None, None, Some("\"ls\"}")),
        ]);
        assert_eq!(acc.len(), 2);
        assert_eq!(acc[0].0, "call_a");
        assert_eq!(acc[0].2, "read_file");
        assert_eq!(acc[0].3, "{\"path\":\"a\"}");
        assert_eq!(acc[1].0, "call_b");
        assert_eq!(acc[1].2, "run_command");
        assert_eq!(acc[1].3, "{\"command\":\"ls\"}");
    }

    /// 下标空洞（只来了 index 1）→ 用默认项补齐到该下标，不能 panic。
    #[test]
    fn sparse_index_pads_with_empty_slots() {
        let acc = merge(vec![delta(1, Some("call_b"), Some("x"), Some("{}"))]);
        assert_eq!(acc.len(), 2);
        assert!(acc[0].0.is_empty(), "下标 0 是占位项");
        assert_eq!(acc[1].0, "call_b");
    }

    /// **已知限制**（characterization）：下标被当作「流内全局下标」。
    ///
    /// 若某网关每帧把 `index` 从 0 重新数（串行发两个工具、每轮 index 都是 0），两个调用会被
    /// 拼成**一个**（`id` 被后者覆盖、`arguments` 首尾相接成非法 JSON）。这里把「当前行为」
    /// 钉住：将来若支持这种网关，必须先让这条测试红掉，再决定按 `id` 分段。
    #[test]
    fn index_restart_per_chunk_collapses_into_one_call_known_limitation() {
        let acc = merge(vec![
            delta(
                0,
                Some("call_a"),
                Some("read_file"),
                Some("{\"path\":\"a\"}"),
            ),
            delta(
                0,
                Some("call_b"),
                Some("read_file"),
                Some("{\"path\":\"b\"}"),
            ),
        ]);
        assert_eq!(acc.len(), 1, "当前按 index 合并：两个调用塌成一个");
        assert_eq!(acc[0].0, "call_b", "id 被后一帧覆盖");
        assert_eq!(acc[0].3, "{\"path\":\"a\"}{\"path\":\"b\"}", "参数首尾相接");
    }
}
