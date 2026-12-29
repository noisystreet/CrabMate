//! `sse_parser` 的**字节级**摄取测试（P1-4）+ 无法解析帧的计数（P0-1/P0-2）。
//!
//! 现有 `stream_done_tests` 只喂了 `[DONE]` / 断流两种整块输入；这里补上游**形状差异**：
//! TCP 拆包、CRLF、`: keepalive` 注释行、末尾无换行的残留行，以及「网关少给/多给字段」时
//! 我们是静默丢还是计数。
//!
//! 断言全部落在 `SseStreamAccum` 的**语义字段**（content / finish_reason / tool_calls_acc /
//! dropped_chunks），不比对整段 SSE 文本。

use super::stream_done_tests::NoopHost;
use super::{ConsumeSseStreamOpts, SseStreamAccum, consume_openai_sse_byte_stream};

/// 把若干「原始字节块」依次喂给消费者（每块模拟一次 TCP 读）。
async fn consume_chunks(chunks: &[&str]) -> SseStreamAccum {
    let items: Vec<Result<Vec<u8>, reqwest::Error>> =
        chunks.iter().map(|c| Ok(c.as_bytes().to_vec())).collect();
    consume_openai_sse_byte_stream(
        &NoopHost,
        futures_util::stream::iter(items),
        ConsumeSseStreamOpts {
            cancel: None,
            out: None,
            thinking_trace_enabled: false,
        },
    )
    .await
    .expect("SSE 流消费失败")
}

/// 一整段 body（**原样**，不补换行）。
async fn consume_raw(body: &str) -> SseStreamAccum {
    consume_chunks(&[body]).await
}

fn content_frame(text: &str) -> String {
    format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}}}}]}}")
}

// ---------------------------------------------------------------- 传输层形状

/// TCP 把一条 `data:` 行劈成两半——两半拼起来才是完整 JSON。
#[tokio::test]
async fn frame_split_across_reads_is_reassembled() {
    let body = format!("{}\ndata: [DONE]\n", content_frame("hello"));
    let cut = 20; // 落在 JSON 中间
    let (a, b) = body.split_at(cut);
    let acc = consume_chunks(&[a, b]).await;
    assert_eq!(acc.content_acc, "hello");
    assert!(acc.stream_done);
    assert_eq!(acc.dropped_chunks, 0);
}

/// CRLF 换行（部分 Windows 网关）。
#[tokio::test]
async fn crlf_line_endings_are_accepted() {
    let body = format!("{}\r\n\r\ndata: [DONE]\r\n\r\n", content_frame("hi"));
    let acc = consume_raw(&body).await;
    assert_eq!(acc.content_acc, "hi");
    assert_eq!(acc.dropped_chunks, 0);
}

/// `: keepalive` / 空行不是 data 行：跳过即可，**不能**算进丢弃计数。
#[tokio::test]
async fn comment_and_blank_lines_are_not_counted_as_dropped() {
    let body = format!(
        ": keepalive\n\n{}\n\n: ping\n\ndata: [DONE]\n\n",
        content_frame("ok")
    );
    let acc = consume_raw(&body).await;
    assert_eq!(acc.content_acc, "ok");
    assert_eq!(acc.dropped_chunks, 0, "注释行/空行不是坏帧");
}

/// 末尾一行**没有换行**（流断在半行）：残留缓冲也要被摄取。
#[tokio::test]
async fn unterminated_trailing_frame_is_still_ingested() {
    let acc = consume_raw(&content_frame("tail")).await;
    assert_eq!(acc.content_acc, "tail");
}

// ---------------------------------------------------------------- 坏帧不再静默

/// 坏 JSON 帧：**流不中断**，但必须计数（P0-1：原先 `return Ok(())` 一声不响）。
#[tokio::test]
async fn unparsable_frame_is_counted_and_stream_continues() {
    let body = format!(
        "{}\ndata: {{not json}}\n{}\ndata: [DONE]\n",
        content_frame("a"),
        content_frame("b")
    );
    let acc = consume_raw(&body).await;
    assert_eq!(acc.content_acc, "ab", "坏帧不该拖垮前后正常帧");
    assert_eq!(acc.dropped_chunks, 1);
}

/// 收尾帧只带 `finish_reason`、不带 `delta`：**必须照常解析**（P0-2 的 `serde(default)`）。
///
/// 修复前该帧因反序列化失败被丢弃 → `finish_reason` 丢失 → 流被误判成「被切断」。
#[tokio::test]
async fn finish_reason_only_frame_is_parsed() {
    let body = "data: {\"choices\":[{\"index\":0,\"finish_reason\":\"stop\"}]}\ndata: [DONE]\n";
    let acc = consume_raw(body).await;
    assert_eq!(acc.finish_reason, "stop");
    assert_eq!(acc.dropped_chunks, 0, "缺 delta 的收尾帧不该再算坏帧");
}

/// `tool_calls` 缺 `index`：**不计成 parse 成功**，而是明确落到丢弃计数里。
///
/// `index` 故意是必填（按 0 兜底会把多个并行调用的 arguments 拼进同一个，见
/// `StreamToolCallDelta::index` 的注释）。这条测试钉住「宁可丢也要看得见」。
#[tokio::test]
async fn tool_call_frame_without_index_is_dropped_and_counted() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_1\",\
                \"function\":{\"name\":\"read_file\",\"arguments\":\"{}\"}}]}}]}\n";
    let acc = consume_raw(body).await;
    assert_eq!(acc.dropped_chunks, 1);
    assert!(acc.tool_calls_acc.is_empty(), "缺 index 不得被塞进下标 0");
}

/// `arguments` 是 object（个别网关会这么发）→ 与 `StreamFunctionDelta.arguments: Option<String>`
/// 不符 → 丢帧并计数（不是静默，也不是悄悄简化成 `{}`）。
#[tokio::test]
async fn tool_call_arguments_as_object_is_dropped_and_counted() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\
                \"function\":{\"name\":\"read_file\",\"arguments\":{\"path\":\"a\"}}}]}}]}\n";
    let acc = consume_raw(body).await;
    assert_eq!(acc.dropped_chunks, 1);
}

// ---------------------------------------------------------------- tool_calls 拼装（字节级）

/// 分片到达的 `arguments` 与只在首帧出现的 `id` / `name`，拼成**一个**工具调用。
#[tokio::test]
async fn tool_call_fragments_across_frames_assemble_into_one_call() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",",
        "\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"pa\"}}]}}]}\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,",
        "\"function\":{\"arguments\":\"th\\\":\\\"a\\\"}\"}}]}}]}\n",
        "data: [DONE]\n"
    );
    let acc = consume_raw(body).await;
    assert_eq!(acc.dropped_chunks, 0);
    assert_eq!(acc.tool_calls_acc.len(), 1);
    let (id, _typ, name, args) = &acc.tool_calls_acc[0];
    assert_eq!(id, "call_1");
    assert_eq!(name, "read_file");
    assert_eq!(args, r#"{"path":"a"}"#);
}

/// 空 choices + 独立 `usage` 帧（部分网关的收尾）→ usage 拿到、不算坏帧。
#[tokio::test]
async fn usage_only_frame_is_captured() {
    let body = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\n";
    let acc = consume_raw(body).await;
    assert_eq!(acc.dropped_chunks, 0);
    assert_eq!(acc.usage.and_then(|u| u.input_tokens), Some(3));
}

/// `data:` 冒号后的空格**可选**（SSE 规范）：`data:{…}` 原先被当成「非 data 行」静默忽略，
/// 连 `dropped_chunks` 都进不去（那时还没走到解析）。现在与 `data: {…}` 等价。
#[tokio::test]
async fn data_prefix_without_space_is_accepted() {
    let body = "data:{\"choices\":[{\"delta\":{\"content\":\"nospace\"}}]}\ndata:[DONE]\n";
    let acc = consume_raw(body).await;
    assert_eq!(acc.content_acc, "nospace");
    assert!(acc.stream_done, "`data:[DONE]` 也要认");
    assert_eq!(acc.dropped_chunks, 0);
}

/// 但**不是** data 的行依然跳过：`event:` / 注释 / 空行不得被当成载荷去解析（也不计数）。
#[tokio::test]
async fn non_data_lines_are_still_skipped() {
    let body = "event: message\n: keepalive\n\ndata: [DONE]\n";
    let acc = consume_raw(body).await;
    assert!(acc.stream_done);
    assert_eq!(acc.dropped_chunks, 0);
}
