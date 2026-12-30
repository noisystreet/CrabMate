//! `#1660`：**Plan** 回合终答里的结构化计划 → SSE `plan_artifact` 帧（含判据与补发）。
//!
//! 为什么单独一个文件：`stream_finish.rs` 已到 fn-nloc 的文件行数上限（920），且这套判据
//! 自带一组单测。契约见 **`docs/design/plan_artifact_confirmation.md`**。

use tokio::sync::mpsc;

use crate::cm_agent::plan_artifact::{parse_agent_reply_plan_v1_plan_mode, plan_artifact_id};
use crate::cm_types::SessionMode;
use crate::per_turn_flight::PerTurnFlight;
use crate::types::Message;

/// 落盘成功后调用：仅当「本回合生效 `session_mode == plan`」且终答含合法
/// `agent_reply_plan` v1 时，在 `conversation_saved` **之后**补发一帧 `plan_artifact`。
///
/// `revision` 必须是**落盘后**的会话 revision（与紧邻的 `conversation_saved.revision` 同值）。
/// 不满足就**什么都不发** —— 缺帧是合法回合，不是错误。
pub(super) async fn emit_if_any(
    flight: &PerTurnFlight,
    messages: &[Message],
    revision: u64,
    sse_tx: &mpsc::Sender<String>,
) {
    let Some(mode) = flight.session_mode() else {
        return;
    };
    let Some(line) = frame_line(mode, messages, revision) else {
        return;
    };
    let _ =
        crate::sse::send_string_logged(sse_tx, line, "chat_job_queue::stream plan_artifact").await;
}

/// 纯逻辑部分（可单测）：不满足判据 → `None`。
///
/// 三条判据，缺一不发：
///
/// 1. 本回合**生效**的 `session_mode == plan` —— Ask / Act 里的 `agent_reply_plan` 是终答门控的
///    校验件（工作流反思路径），不是给用户确认的计划；
/// 2. 本轮（最后一条 `user` 之后）**末条不带 `tool_calls` 的 assistant** 的**可见正文**能解析出
///    合法的 `agent_reply_plan` v1 —— 模型没给结构化计划是本 issue 允许的常态；
/// 3. `revision` 用落盘后的会话 revision。
///
/// **只看正文，不看思维链**：终答门控走的是
/// [`crate::cm_agent::plan_artifact::parse_agent_reply_plan_v1_from_assistant_message`]（会合并
/// `reasoning_content`，因为有些网关把 JSON 放在思维链里），但那是**校验**口径。发帧是给用户
/// **确认**用的 —— 若计划只出现在思维链里，正文压根没这段，确认卡就会让用户确认一份自己没读过
/// 的计划（且思维链通常不展示）。这种回合按「缺帧」处理即可。
fn frame_line(mode: SessionMode, messages: &[Message], revision: u64) -> Option<String> {
    if mode != SessionMode::Plan {
        return None;
    }
    let range_start = messages
        .iter()
        .rposition(|m| m.role == "user")
        .map(|idx| idx.saturating_add(1))
        .unwrap_or(0);
    let last = messages
        .iter()
        .skip(range_start)
        .rev()
        .find(|m| m.role == "assistant" && m.tool_calls.is_none())?;
    let visible = crate::types::message_content_as_str(&last.content)?;
    // 与门控同一个解析口（`#1660` 切片 A 起 Plan 模式允许多步；固定单步的解析口会把
    // 分步方案判成非法 ⇒ 帧消失，于是「用户看得到计划、却拿不到计划卡」）。
    let plan = parse_agent_reply_plan_v1_plan_mode(visible).ok()?;
    let body = crate::sse::PlanArtifactBody {
        plan_id: plan_artifact_id(&plan),
        no_task: plan.no_task,
        steps: plan
            .steps
            .iter()
            .map(|s| crate::sse::PlanArtifactStepBody {
                id: s.id.clone(),
                description: s.description.clone(),
            })
            .collect(),
        revision,
    };
    Some(crate::sse::encode_message(
        crate::sse::SsePayload::PlanArtifact {
            plan_artifact: body,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::frame_line;
    use crate::cm_types::SessionMode;
    use crate::types::{FunctionCall, Message, ToolCall};

    fn plan_fenced(content: &str) -> String {
        format!(
            "{content}\n```json\n{{\"type\":\"agent_reply_plan\",\"version\":1,\"steps\":[\
             {{\"id\":\"s1\",\"description\":\"读 README 并改那一段\"}}]}}\n```\n"
        )
    }

    /// 解析 v2（AG-UI）CUSTOM 帧：返回 `(customType, data)`（`data` 在 `data` 键下）。
    fn v2_custom(line: &str) -> (String, serde_json::Value) {
        let v: serde_json::Value = serde_json::from_str(line.trim())
            .unwrap_or_else(|e| panic!("帧不是 JSON: {e}; {line}"));
        assert_eq!(
            v.get("type").and_then(|x| x.as_str()),
            Some("CUSTOM"),
            "应为 AG-UI CUSTOM 帧：{line}"
        );
        let custom_type = v
            .get("customType")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        (custom_type, v.get("data").cloned().unwrap_or_default())
    }

    #[test]
    fn frame_is_emitted_only_in_plan_mode() {
        let messages = vec![
            Message::user_only("帮我改一下 README"),
            Message::assistant_only(plan_fenced("先看再改。")),
        ];
        let line = frame_line(SessionMode::Plan, &messages, 42)
            .expect("Plan 模式 + 合法计划 JSON ⇒ 必须发帧");
        let (custom_type, frame) = v2_custom(&line);
        assert_eq!(custom_type, "plan_artifact");
        assert_eq!(
            frame.get("revision").and_then(|x| x.as_u64()),
            Some(42),
            "revision 必须用落盘后的会话 revision（与 conversation_saved 同值）"
        );
        let steps = frame
            .get("steps")
            .and_then(|x| x.as_array())
            .expect("steps 数组");
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].get("id").and_then(|x| x.as_str()), Some("s1"));
        assert_eq!(
            steps[0].get("description").and_then(|x| x.as_str()),
            Some("读 README 并改那一段")
        );
        let plan_id = frame
            .get("planId")
            .and_then(|x| x.as_str())
            .expect("planId");
        assert!(plan_id.starts_with("pa_"), "planId={plan_id}");

        for mode in [SessionMode::Ask, SessionMode::Act] {
            assert!(
                frame_line(mode, &messages, 42).is_none(),
                "{mode} 模式不得发 plan_artifact（Act 的 agent_reply_plan 是终答门控校验件）"
            );
        }
    }

    #[test]
    fn frame_is_absent_when_model_gave_no_structured_plan() {
        let messages = vec![
            Message::user_only("帮我改一下 README"),
            Message::assistant_only("我建议这样改：先读 README，再改那一段。"),
        ];
        assert!(
            frame_line(SessionMode::Plan, &messages, 42).is_none(),
            "没给结构化计划 ⇒ 不发帧（缺帧是合法回合，不是协议错误）"
        );
    }

    #[test]
    fn frame_is_absent_when_plan_only_lives_in_reasoning() {
        // 终答门控是**合并思维链**解析的（有的网关把 JSON 放 `reasoning_content`），但发帧只看
        // 可见正文：正文里没有计划，就不该弹出「确认计划」的卡。
        let mut assistant = Message::assistant_only("我建议先读 README，再改那一段。");
        assistant.reasoning_content = Some(plan_fenced("先想一想。"));
        let messages = vec![Message::user_only("帮我改一下 README"), assistant];
        assert!(
            frame_line(SessionMode::Plan, &messages, 42).is_none(),
            "计划只在思维链里 ⇒ 不发帧（用户看不到，就不该让它确认）"
        );
    }

    #[test]
    fn frame_uses_last_assistant_without_tool_calls() {
        // 中途的规划轮：**带 tool_calls**，正文里也有份（旧）计划 —— 不该被当成终答计划产物。
        let planning_round = Message {
            role: "assistant".into(),
            content: Some(crate::types::MessageContent::Text(plan_fenced("先规划。"))),
            reasoning_content: None,
            reasoning_details: None,
            tool_calls: Some(vec![ToolCall {
                id: "call_1".into(),
                typ: "function".into(),
                function: FunctionCall {
                    name: "read_file".into(),
                    arguments: "{}".into(),
                },
            }]),
            name: None,
            tool_call_id: None,
        };
        let messages = vec![
            Message::user_only("帮我改一下 README"),
            planning_round,
            Message::tool_result("call_1", "README 内容"),
            Message::assistant_only(plan_fenced("调研完了。")),
        ];
        let line = frame_line(SessionMode::Plan, &messages, 7)
            .expect("末条无 tool_calls 的 assistant 带计划 ⇒ 发帧");
        let (custom_type, frame) = v2_custom(&line);
        assert_eq!(custom_type, "plan_artifact");
        let steps = frame
            .get("steps")
            .and_then(|x| x.as_array())
            .expect("steps 数组");
        assert_eq!(
            steps[0].get("description").and_then(|x| x.as_str()),
            Some("读 README 并改那一段"),
            "取的是**终答**那份计划，不是规划轮里的"
        );
    }

    #[test]
    fn frame_carries_multi_step_plan_in_plan_mode() {
        // `#1660` 切片 A：Plan 模式允许多步计划 ⇒ 帧要把全部步骤带出去（固定单步的解析口
        // 会把这份判成非法，于是「正文有计划、SSE 没计划卡」）。
        let multi = "```json\n{\"type\":\"agent_reply_plan\",\"version\":1,\"steps\":[\
                     {\"id\":\"s1\",\"description\":\"读 README\"},\
                     {\"id\":\"s2\",\"description\":\"改那一段\"},\
                     {\"id\":\"s3\",\"description\":\"跑测试\"}]}\n```";
        let messages = vec![
            Message::user_only("帮我改一下 README"),
            Message::assistant_only(multi),
        ];
        let line = frame_line(SessionMode::Plan, &messages, 9).expect("多步计划也该发帧");
        let (_, frame) = v2_custom(&line);
        let steps = frame
            .get("steps")
            .and_then(|x| x.as_array())
            .expect("steps 数组");
        assert_eq!(steps.len(), 3);
        assert_eq!(
            steps[2].get("description").and_then(|x| x.as_str()),
            Some("跑测试")
        );
    }

    #[test]
    fn frame_carries_no_task_with_empty_steps() {
        let messages = vec![
            Message::user_only("解释一下这个仓库是干嘛的"),
            Message::assistant_only(
                "```json\n{\"type\":\"agent_reply_plan\",\"version\":1,\"no_task\":true,\"steps\":[]}\n```",
            ),
        ];
        let line = frame_line(SessionMode::Plan, &messages, 3).expect("no_task 也是合法计划产物");
        let (_, frame) = v2_custom(&line);
        assert_eq!(frame.get("noTask").and_then(|x| x.as_bool()), Some(true));
        assert_eq!(
            frame.get("steps").and_then(|x| x.as_array()).map(Vec::len),
            Some(0)
        );
    }
}
