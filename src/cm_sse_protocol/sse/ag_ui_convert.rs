//! `SsePayload` → `AgUiEvent` 转换映射。
//!
//! 覆盖所有 `SsePayload` 变体到 AG-UI 标准事件的完整映射。
//! `ToolCall` 拆分为 `ToolCallStart` + `ToolCallArgs` + `ToolCallEnd` 三事件。

use super::ag_ui_event::{AgUiErrorBody, AgUiEvent, plan_artifact_custom};
use super::protocol::{CommandApprovalBody, SsePayload};

/// AG-UI `CUSTOM` 事件 **`command_approval`** 的 `data` 公开视图（camelCase 键，与线上 JSON 1:1）。
///
/// 线上由本模块从 snake 面 [`CommandApprovalBody`] 转换生成；Client 可用本类型直接反序列化
/// `data`（issue #939 B.2）。**刻意不加 `skip_serializing_if`**：缺省 `allowlistKey` 出站为
/// **`null`**，与历史手写 `json!` 出站逐字节一致，旧客户端按键存在性解析不受影响。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandApprovalData {
    /// 命令名 / 工具名（`run_command` 未知命令时为 argv0，如 `curl`）。
    pub command: String,
    /// 参数串，**不含** `command`（客户端按 `command + " " + args` 展示）。
    pub args: String,
    /// 永久允许时写入白名单的键；缺省出站为 `null`。
    #[serde(default)]
    pub allowlist_key: Option<String>,
    /// 审批发生时的权限等级（设计 §16.5）。与 `allowlist_key` 不同，这里**带** `skip_serializing_if`：
    /// 该键是本轮新加的，缺省时不出站才是与历史逐字节一致的做法（`allowlist_key` 的 `null` 是既有契约）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_level: Option<String>,
}

impl From<&CommandApprovalBody> for CommandApprovalData {
    fn from(body: &CommandApprovalBody) -> Self {
        Self {
            command: body.command.clone(),
            args: body.args.clone(),
            allowlist_key: body.allowlist_key.clone(),
            permission_level: body.permission_level.clone(),
        }
    }
}

/// 将单个 `SsePayload` 转换为一个或多个 AG-UI 事件。
///
/// 大部分变体为 1:1 映射；`ToolCall` 拆分为 START/ARGS/END 三事件。
pub(crate) fn convert_sse_payload_to_ag_ui(payload: &SsePayload) -> Vec<AgUiEvent> {
    match payload {
        // ── 生命周期 ──
        SsePayload::StreamEnded { ended } => vec![AgUiEvent::RunFinished {
            thread_id: String::new(),
            run_id: ended.job_id.to_string(),
            tiktoken_prompt_tokens: ended.tiktoken_prompt_tokens.clone(),
            reason: ended.reason,
            missing: ended.missing.clone(),
        }],

        // ── 错误 → RunError ──
        SsePayload::Error(body) => vec![AgUiEvent::RunError {
            thread_id: String::new(),
            run_id: String::new(),
            error: AgUiErrorBody {
                message: body.error.clone(),
                code: body.code.clone(),
                request_id: body.request_id.clone(),
            },
        }],

        // ── 工具调用拆为 START/ARGS/END ──
        SsePayload::ToolCall { tool_call } => {
            let tool_call_id = tool_call
                .tool_call_id
                .clone()
                .unwrap_or_else(|| format!("tc-{}", fast_random_id()));
            let parent_msg_id = format!("msg-assistant-{}", fast_random_id());
            let args = tool_call
                .arguments
                .clone()
                .or_else(|| tool_call.arguments_preview.clone())
                .unwrap_or_default();
            // START 帧即携带参数摘要/预览，Client 无需等待 ToolCallResult 即可渲染
            // 命令行卡片（`run_command_card_invocation_line` 在 START 处理时读取）。
            vec![
                AgUiEvent::ToolCallStart {
                    tool_call_id: tool_call_id.clone(),
                    name: tool_call.name.clone(),
                    parent_message_id: parent_msg_id,
                    summary: tool_call.summary.clone(),
                    args_preview: tool_call.arguments_preview.clone(),
                    arguments: tool_call.arguments.clone(),
                    permission_level: tool_call.permission_level.clone(),
                },
                AgUiEvent::ToolCallArgs {
                    tool_call_id: tool_call_id.clone(),
                    args,
                },
                AgUiEvent::ToolCallEnd { tool_call_id },
            ]
        }

        // ── 工具结果 ──
        SsePayload::ToolResult { tool_result } => {
            let tool_call_id = tool_result
                .tool_call_id
                .clone()
                .unwrap_or_else(|| format!("tc-{}", fast_random_id()));
            vec![AgUiEvent::ToolCallResult {
                tool_call_id,
                content: tool_result.output.clone(),
                metadata: Some(serde_json::json!({
                    "name": tool_result.name,
                    "ok": tool_result.ok,
                    "exitCode": tool_result.exit_code,
                    "errorCode": tool_result.error_code,
                    "failureCategory": tool_result.failure_category,
                    "summary": tool_result.summary,
                    // 后台任务启动帧软字段（`run_command` async=true；无则 null）。
                    "toolJobId": tool_result.tool_job_id,
                    "toolJobPollUrl": tool_result.tool_job_poll_url,
                    "toolJobStatus": tool_result.tool_job_status,
                })),
            }]
        }

        // ── 工具输出片段（标记 partial）──
        SsePayload::ToolOutputChunk { tool_output_chunk } => {
            vec![AgUiEvent::ToolCallResult {
                tool_call_id: tool_output_chunk.tool_call_id.clone(),
                content: tool_output_chunk.chunk.clone(),
                metadata: Some(serde_json::json!({
                    "seq": tool_output_chunk.seq,
                    "stream": tool_output_chunk.stream,
                    "name": tool_output_chunk.name,
                    "partial": true,
                })),
            }]
        }

        // 其余均映射为 CUSTOM 事件
        _ => vec![map_payload_to_custom(payload)],
    }
}

/// 将非核心 SsePayload 映射为 `AgUiEvent::Custom`。
fn map_payload_to_custom(payload: &SsePayload) -> AgUiEvent {
    match payload {
        SsePayload::ToolJobFinished { tool_job_finished } => AgUiEvent::Custom {
            custom_type: "tool_job_finished".into(),
            data: {
                // 与 `ToolJobFinishedBody` 的 `skip_serializing_if` 风格一致：`None` 省略而非 `null`。
                let mut data = serde_json::json!({
                    "toolJobId": tool_job_finished.tool_job_id,
                    "status": tool_job_finished.status,
                });
                if let Some(exit_code) = tool_job_finished.exit_code {
                    data["exitCode"] = serde_json::json!(exit_code);
                }
                if let Some(summary) = &tool_job_finished.summary {
                    data["summary"] = serde_json::json!(summary);
                }
                if let Some(error_code) = &tool_job_finished.error_code {
                    data["errorCode"] = serde_json::json!(error_code);
                }
                data
            },
        },
        SsePayload::ToolRunning { tool_running } => AgUiEvent::Custom {
            custom_type: "tool_running".into(),
            data: serde_json::json!({"running": tool_running}),
        },
        SsePayload::ParsingToolCalls { parsing_tool_calls } => AgUiEvent::Custom {
            custom_type: "parsing_tool_calls".into(),
            data: serde_json::json!({"parsing": parsing_tool_calls}),
        },
        SsePayload::AssistantAnswerPhase { .. } => AgUiEvent::Custom {
            custom_type: "assistant_answer_phase".into(),
            data: serde_json::json!({"phase": "answer"}),
        },
        SsePayload::TurnSegmentStart { start } => AgUiEvent::Custom {
            custom_type: "turn_segment_start".into(),
            data: serde_json::json!({
                "segmentId": start.segment_id,
                "kind": start.kind,
                "beforeToolCallId": start.before_tool_call_id,
            }),
        },
        SsePayload::TurnSegmentEnd { end } => AgUiEvent::Custom {
            custom_type: "turn_segment_end".into(),
            data: serde_json::json!({"segmentId": end.segment_id}),
        },
        SsePayload::TurnToolPhaseEnd { .. } => AgUiEvent::Custom {
            custom_type: "turn_tool_phase_end".into(),
            data: serde_json::json!({"phase": "tool_end"}),
        },
        SsePayload::WorkspaceChanged { workspace_changed } => AgUiEvent::Custom {
            custom_type: "workspace_changed".into(),
            data: serde_json::json!({"changed": workspace_changed}),
        },
        SsePayload::CommandApproval {
            command_approval_request,
        } => AgUiEvent::Custom {
            custom_type: "command_approval".into(),
            data: serde_json::to_value(CommandApprovalData::from(command_approval_request))
                .expect("CommandApprovalData is pure JSON and cannot fail to serialize"),
        },
        SsePayload::ClarificationQuestionnaire {
            clarification_questionnaire,
        } => AgUiEvent::Custom {
            custom_type: "clarification_questionnaire".into(),
            data: serde_json::json!({
                "questionnaireId": clarification_questionnaire.questionnaire_id,
                "intro": clarification_questionnaire.intro,
                "questions": clarification_questionnaire.questions,
            }),
        },
        SsePayload::PlanRequired { .. } => AgUiEvent::Custom {
            custom_type: "plan_required".into(),
            data: serde_json::json!({"required": true}),
        },
        SsePayload::ChatUiSeparator { short } => AgUiEvent::Custom {
            custom_type: "chat_ui_separator".into(),
            data: serde_json::json!({"short": short}),
        },
        SsePayload::ConversationSaved { saved } => AgUiEvent::Custom {
            custom_type: "conversation_saved".into(),
            data: serde_json::json!({
                "revision": saved.revision,
                "tiktokenPromptTokens": saved.tiktoken_prompt_tokens,
            }),
        },
        SsePayload::PlanArtifact { plan_artifact } => plan_artifact_custom(plan_artifact),
        SsePayload::StreamDraining { draining } => AgUiEvent::Custom {
            custom_type: "stream_draining".into(),
            data: serde_json::json!({"jobId": draining.job_id}),
        },
        SsePayload::TimelineLog { log } => AgUiEvent::Custom {
            custom_type: "timeline_log".into(),
            data: serde_json::json!({"kind": log.kind, "title": log.title, "detail": log.detail}),
        },
        SsePayload::ThinkingTrace { trace } => AgUiEvent::Custom {
            custom_type: "thinking_trace".into(),
            data: serde_json::json!({
                "op": trace.op,
                "nodeId": trace.node_id,
                "parentId": trace.parent_id,
                "title": trace.title,
                "chunk": trace.chunk,
                "contextSnapshot": trace.context_snapshot,
            }),
        },
        SsePayload::SseCapabilities { caps } => AgUiEvent::Custom {
            custom_type: "sse_capabilities".into(),
            data: {
                serde_json::json!({
                    "supportedSseV": caps.supported_sse_v,
                    "resumeRingCap": caps.resume_ring_cap,
                    "jobId": caps.job_id,
                })
            },
        },
        // 前 5 个变体已在 `convert_sse_payload_to_ag_ui` 中处理，不应到达这里
        SsePayload::StreamEnded { .. }
        | SsePayload::Error(_)
        | SsePayload::ToolCall { .. }
        | SsePayload::ToolResult { .. }
        | SsePayload::ToolOutputChunk { .. } => {
            unreachable!("handled in convert_sse_payload_to_ag_ui")
        }
    }
}

/// 快速生成短暂唯一的 ID（非加密安全，仅用于占位消息 id / tool_call_id）。
fn fast_random_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{:012x}", (nanos & 0xffff_ffff_ffff))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_sse_protocol::sse::protocol::StreamEndReason;
    use crate::cm_sse_protocol::sse::protocol::{
        ClarificationQuestionField, ClarificationQuestionnaireBody, SseCapabilitiesBody,
        SseErrorBody, StreamEndedBody, ThinkingTraceBody, TimelineLogBody, ToolCallSummary,
        ToolOutputChunkBody, ToolResultBody,
    };

    #[test]
    fn convert_stream_ended_to_run_finished() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::StreamEnded {
            ended: StreamEndedBody {
                job_id: 42,
                reason: StreamEndReason::Completed,
                tiktoken_prompt_tokens: None,
                missing: Vec::new(),
            },
        });
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::RunFinished {
                thread_id,
                run_id,
                tiktoken_prompt_tokens,
                reason,
                missing,
            } => {
                assert_eq!(run_id, "42");
                assert_eq!(thread_id, "");
                assert!(tiktoken_prompt_tokens.is_none());
                assert!(*reason == StreamEndReason::Completed && missing.is_empty());
            }
            other => panic!("expected RunFinished, got {other:?}"),
        }
    }

    #[test]
    fn convert_stream_ended_carries_tiktoken_on_run_finished() {
        let snap = crate::cm_types::TiktokenPromptTokensSnapshot {
            prompt_tokens: 2048,
            tiktoken_model: "gpt-4o".into(),
            ..Default::default()
        };
        let events = convert_sse_payload_to_ag_ui(&SsePayload::StreamEnded {
            ended: StreamEndedBody {
                job_id: 7,
                reason: StreamEndReason::Completed,
                tiktoken_prompt_tokens: Some(snap.clone()),
                missing: Vec::new(),
            },
        });
        match &events[0] {
            AgUiEvent::RunFinished {
                tiktoken_prompt_tokens,
                ..
            } => {
                assert_eq!(tiktoken_prompt_tokens.as_ref(), Some(&snap));
            }
            other => panic!("expected RunFinished, got {other:?}"),
        }
    }

    #[test]
    fn convert_error_to_run_error() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::Error(SseErrorBody {
            error: "oops".into(),
            code: Some("ERR".into()),
            reason_code: None,
            turn_id: None,
            sub_phase: None,
            request_id: None,
        }));
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::RunError { error, .. } => {
                assert_eq!(error.message, "oops");
                assert_eq!(error.code.as_deref(), Some("ERR"));
            }
            other => panic!("expected RunError, got {other:?}"),
        }
    }

    #[test]
    fn convert_tool_call_to_three_events() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ToolCall {
            tool_call: ToolCallSummary {
                name: "read_file".into(),
                summary: Some("读取文件".into()),
                goal_id: None,
                tool_call_id: Some("tc-1".into()),
                arguments_preview: Some("path=/etc/hosts".into()),
                arguments: Some(r#"{"path":"/etc/hosts"}"#.into()),
                permission_level: None,
            },
        });
        assert_eq!(events.len(), 3, "ToolCall must split into 3 events");
        assert!(
            matches!(
                &events[0],
                AgUiEvent::ToolCallStart {
                    name,
                    summary,
                    args_preview,
                    arguments,
                    ..
                }
                if name == "read_file"
                    && summary.as_deref() == Some("读取文件")
                    && args_preview.as_deref() == Some("path=/etc/hosts")
                    && arguments.as_deref() == Some(r#"{"path":"/etc/hosts"}"#)
            ),
            "first event should be ToolCallStart carrying summary/argsPreview/arguments"
        );
        assert!(
            matches!(&events[1], AgUiEvent::ToolCallArgs { tool_call_id, .. } if tool_call_id == "tc-1"),
            "second event should be ToolCallArgs"
        );
        assert!(
            matches!(&events[2], AgUiEvent::ToolCallEnd { tool_call_id } if tool_call_id == "tc-1"),
            "third event should be ToolCallEnd"
        );
    }

    #[test]
    fn convert_tool_result() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ToolResult {
            tool_result: ToolResultBody {
                name: "run_command".into(),
                goal_id: None,
                result_version: 1,
                summary: Some("ls".into()),
                output: "file1\nfile2".into(),
                ok: Some(true),
                exit_code: Some(0),
                error_code: None,
                failure_category: None,
                retryable: None,
                tool_call_id: Some("tc-1".into()),
                execution_mode: Some("serial".into()),
                parallel_batch_id: None,
                stdout: None,
                stderr: None,
                structured_preview: None,
                tool_job_id: None,
                tool_job_poll_url: None,
                tool_job_status: None,
            },
        });
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::ToolCallResult {
                tool_call_id,
                content,
                metadata,
            } => {
                assert_eq!(tool_call_id, "tc-1");
                assert_eq!(content, "file1\nfile2");
                assert!(metadata.is_some());
            }
            other => panic!("expected ToolCallResult, got {other:?}"),
        }
    }

    #[test]
    fn convert_tool_result_carries_tool_job_metadata() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ToolResult {
            tool_result: ToolResultBody {
                name: "run_command".into(),
                goal_id: None,
                result_version: 1,
                summary: None,
                output: "已创建后台任务 tooljob_ab".into(),
                ok: Some(true),
                exit_code: None,
                error_code: None,
                failure_category: None,
                retryable: None,
                tool_call_id: Some("tc-2".into()),
                execution_mode: None,
                parallel_batch_id: None,
                stdout: None,
                stderr: None,
                structured_preview: None,
                tool_job_id: Some("tooljob_ab".into()),
                tool_job_poll_url: Some("/tools/jobs/tooljob_ab".into()),
                tool_job_status: Some("queued".into()),
            },
        });
        let AgUiEvent::ToolCallResult { metadata, .. } = &events[0] else {
            panic!("expected ToolCallResult");
        };
        let meta = metadata.as_ref().expect("metadata");
        assert_eq!(meta["toolJobId"], "tooljob_ab");
        assert_eq!(meta["toolJobPollUrl"], "/tools/jobs/tooljob_ab");
        assert_eq!(meta["toolJobStatus"], "queued");
        // 无 job 时保持 null（前端 Option 容忍）。
        let events2 = convert_sse_payload_to_ag_ui(&SsePayload::ToolResult {
            tool_result: ToolResultBody {
                name: "ls".into(),
                goal_id: None,
                result_version: 1,
                summary: None,
                output: "x".into(),
                ok: Some(true),
                exit_code: Some(0),
                error_code: None,
                failure_category: None,
                retryable: None,
                tool_call_id: Some("tc-3".into()),
                execution_mode: None,
                parallel_batch_id: None,
                stdout: None,
                stderr: None,
                structured_preview: None,
                tool_job_id: None,
                tool_job_poll_url: None,
                tool_job_status: None,
            },
        });
        let AgUiEvent::ToolCallResult { metadata, .. } = &events2[0] else {
            panic!("expected ToolCallResult");
        };
        let meta = metadata.as_ref().expect("metadata");
        assert!(meta.get("toolJobId").is_some(), "key 应存在（null）");
        assert!(meta["toolJobId"].is_null());
    }

    #[test]
    fn convert_tool_output_chunk() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ToolOutputChunk {
            tool_output_chunk: ToolOutputChunkBody {
                tool_call_id: "tc-1".into(),
                name: Some("terminal_session".into()),
                seq: 1,
                chunk: "building...".into(),
                stream: Some("stdout".into()),
            },
        });
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::ToolCallResult {
                content, metadata, ..
            } => {
                assert_eq!(content, "building...");
                let m = metadata.as_ref().unwrap();
                assert_eq!(m["partial"], true);
                assert_eq!(m["seq"], 1);
            }
            other => panic!("expected ToolCallResult, got {other:?}"),
        }
    }

    #[test]
    fn convert_tool_running() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ToolRunning { tool_running: true });
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::Custom { custom_type, data } => {
                assert_eq!(custom_type, "tool_running");
                assert_eq!(data["running"], true);
            }
            other => panic!("expected Custom, got {other:?}"),
        }
    }

    #[test]
    fn convert_custom_event_types() {
        let test_cases: Vec<(SsePayload, &str)> = vec![
            (
                SsePayload::TimelineLog {
                    log: TimelineLogBody {
                        kind: "approval_decision".into(),
                        title: "已批准".into(),
                        detail: None,
                    },
                },
                "timeline_log",
            ),
            (
                SsePayload::SseCapabilities {
                    caps: SseCapabilitiesBody {
                        supported_sse_v: 2,
                        resume_ring_cap: 512,
                        job_id: 1,
                    },
                },
                "sse_capabilities",
            ),
            (
                SsePayload::StreamDraining {
                    draining: crate::cm_sse_protocol::sse::protocol::StreamDrainingBody {
                        job_id: 9,
                    },
                },
                "stream_draining",
            ),
        ];
        for (payload, expected_type) in test_cases {
            let events = convert_sse_payload_to_ag_ui(&payload);
            assert_eq!(events.len(), 1);
            match &events[0] {
                AgUiEvent::Custom { custom_type, .. } => {
                    assert_eq!(custom_type, expected_type, "for payload {payload:?}");
                }
                other => panic!("expected Custom({expected_type}), got {other:?}"),
            }
        }
    }

    #[test]
    fn convert_conversation_saved() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ConversationSaved {
            saved: crate::cm_sse_protocol::sse::protocol::ConversationSavedBody {
                revision: 3,
                tiktoken_prompt_tokens: None,
            },
        });
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::Custom { custom_type, data } => {
                assert_eq!(custom_type, "conversation_saved");
                assert_eq!(data["revision"], 3);
            }
            other => panic!("expected Custom, got {other:?}"),
        }
    }

    #[test]
    fn convert_conversation_saved_includes_tiktoken_camel_case() {
        let snap = crate::cm_types::TiktokenPromptTokensSnapshot {
            prompt_tokens: 512,
            tiktoken_model: "gpt-4".into(),
            ..Default::default()
        };
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ConversationSaved {
            saved: crate::cm_sse_protocol::sse::protocol::ConversationSavedBody {
                revision: 9,
                tiktoken_prompt_tokens: Some(snap),
            },
        });
        match &events[0] {
            AgUiEvent::Custom { custom_type, data } => {
                assert_eq!(custom_type, "conversation_saved");
                assert_eq!(data["revision"], 9);
                assert_eq!(data["tiktokenPromptTokens"]["prompt_tokens"], 512);
                assert_eq!(data["tiktokenPromptTokens"]["tiktoken_model"], "gpt-4");
            }
            other => panic!("expected Custom, got {other:?}"),
        }
    }

    #[test]
    fn convert_thinking_trace() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ThinkingTrace {
            trace: ThinkingTraceBody {
                op: "reasoning_delta".into(),
                node_id: Some("n1".into()),
                parent_id: None,
                title: None,
                chunk: Some("thinking...".into()),
                context_snapshot: None,
            },
        });
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::Custom { custom_type, data } => {
                assert_eq!(custom_type, "thinking_trace");
                assert_eq!(data["op"], "reasoning_delta");
                assert_eq!(data["chunk"], "thinking...");
            }
            other => panic!("expected Custom, got {other:?}"),
        }
    }

    #[test]
    fn convert_clarification_questionnaire() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ClarificationQuestionnaire {
            clarification_questionnaire: ClarificationQuestionnaireBody {
                questionnaire_id: "q1".into(),
                intro: "请补充信息".into(),
                questions: vec![ClarificationQuestionField {
                    id: "scope".into(),
                    label: "范围？".into(),
                    hint: Some("可选".into()),
                    required: Some(true),
                    kind: Some("text".into()),
                }],
            },
        });
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgUiEvent::Custom { custom_type, data } => {
                assert_eq!(custom_type, "clarification_questionnaire");
                assert_eq!(data["intro"], "请补充信息");
            }
            other => panic!("expected Custom, got {other:?}"),
        }
    }

    #[test]
    fn tool_call_without_id_auto_generates() {
        let events = convert_sse_payload_to_ag_ui(&SsePayload::ToolCall {
            tool_call: ToolCallSummary {
                name: "read_file".into(),
                summary: Some("x".into()),
                goal_id: None,
                tool_call_id: None,
                arguments_preview: None,
                arguments: None,
                permission_level: None,
            },
        });
        assert_eq!(events.len(), 3);
        match (&events[0], &events[1], &events[2]) {
            (
                AgUiEvent::ToolCallStart {
                    tool_call_id: id1, ..
                },
                AgUiEvent::ToolCallArgs {
                    tool_call_id: id2, ..
                },
                AgUiEvent::ToolCallEnd { tool_call_id: id3 },
            ) => {
                assert!(!id1.is_empty(), "auto-generated id must not be empty");
                assert_eq!(id1, id2, "id must be consistent across split events");
                assert_eq!(id1, id3, "id must be consistent across split events");
            }
            _ => panic!("unexpected event variants"),
        }
    }

    #[test]
    fn command_approval_data_parses_agui_camel_sample() {
        // issue #939 B.2 验收：Client 可用公开类型直接解析 AG-UI camel 样例。
        let data: CommandApprovalData = serde_json::from_value(serde_json::json!({
            "command": "curl",
            "args": "-sS https://example.com",
            "allowlistKey": "curl"
        }))
        .expect("camel AG-UI sample parses");
        assert_eq!(data.command, "curl");
        assert_eq!(data.args, "-sS https://example.com");
        assert_eq!(data.allowlist_key.as_deref(), Some("curl"));

        // 入站容错：缺键 / 显式 null 的 allowlistKey 均解析为 None（#[serde(default)]）。
        let data: CommandApprovalData =
            serde_json::from_value(serde_json::json!({ "command": "curl", "args": "-sS" }))
                .expect("missing allowlistKey parses via serde default");
        assert_eq!(data.allowlist_key, None);
        let data: CommandApprovalData = serde_json::from_value(serde_json::json!({
            "command": "curl",
            "args": "-sS",
            "allowlistKey": null
        }))
        .expect("explicit null allowlistKey parses");
        assert_eq!(data.allowlist_key, None);
    }

    #[test]
    fn command_approval_data_carries_permission_level_only_when_set() {
        use super::CommandApprovalData;

        let body = |permission_level: Option<String>| CommandApprovalBody {
            command: "git".into(),
            args: "status --short".into(),
            allowlist_key: Some("git".into()),
            permission_level,
        };

        let with_level =
            serde_json::to_value(CommandApprovalData::from(&body(Some("read".into()))))
                .expect("CommandApprovalData 必须可序列化");
        assert_eq!(
            with_level.get("permissionLevel"),
            Some(&serde_json::json!("read")),
            "已接线等级时必须回传，弹窗才能显示「哪一档在请求越界」"
        );

        let without = serde_json::to_value(CommandApprovalData::from(&body(None)))
            .expect("CommandApprovalData 必须可序列化");
        assert!(
            without.get("permissionLevel").is_none(),
            "未接线等级的旧路径不得出现该键（旧客户端按键存在性解析不受影响）"
        );
    }

    #[test]
    fn command_approval_data_wire_matches_previous_manual_json() {
        // 出站形状必须与历史手写 json! 完全一致：缺省 allowlistKey 序列化为 null（键保留）。
        for allowlist_key in [None, Some("curl".to_string())] {
            let body = CommandApprovalBody {
                command: "curl".into(),
                args: "-sS https://example.com".into(),
                allowlist_key: allowlist_key.clone(),
                permission_level: None,
            };
            let expected = serde_json::json!({
                "command": body.command,
                "args": body.args,
                "allowlistKey": body.allowlist_key,
            });
            let events = convert_sse_payload_to_ag_ui(&SsePayload::CommandApproval {
                command_approval_request: body,
            });
            assert_eq!(events.len(), 1);
            match &events[0] {
                AgUiEvent::Custom { custom_type, data } => {
                    assert_eq!(custom_type, "command_approval");
                    assert_eq!(
                        data, &expected,
                        "wire JSON must stay 1:1 with the manual json! shape"
                    );
                }
                other => panic!("expected Custom, got {other:?}"),
            }
        }
    }
}

#[cfg(test)]
mod golden_tests {
    use crate::cm_sse_protocol::sse::{
        ConversationSavedBody, SseCapabilitiesBody, SseEncoder, SseErrorBody, SsePayload,
        StreamEndedBody, TurnSegmentEndBody, TurnSegmentStartBody,
    };

    /// 验证 V2Encoder 输出所有 SsePayload 变体时 JSON 包含正确的 `type` 字段。
    #[test]
    fn v2_encoder_all_variants_have_type_field() {
        let encoder = crate::cm_sse_protocol::sse::V2Encoder;
        // 当前仅 AG-UI（v2）

        let payloads: Vec<(SsePayload, &str)> = vec![
            (
                SsePayload::AssistantAnswerPhase {
                    assistant_answer_phase: true,
                },
                "CUSTOM",
            ),
            (
                SsePayload::WorkspaceChanged {
                    workspace_changed: true,
                },
                "CUSTOM",
            ),
            (SsePayload::ToolRunning { tool_running: true }, "CUSTOM"),
            (
                SsePayload::ParsingToolCalls {
                    parsing_tool_calls: true,
                },
                "CUSTOM",
            ),
            (
                SsePayload::TurnSegmentStart {
                    start: TurnSegmentStartBody {
                        segment_id: "s".into(),
                        kind: "k".into(),
                        before_tool_call_id: None,
                    },
                },
                "CUSTOM",
            ),
            (
                SsePayload::TurnSegmentEnd {
                    end: TurnSegmentEndBody {
                        segment_id: "s".into(),
                    },
                },
                "CUSTOM",
            ),
            (
                SsePayload::TurnToolPhaseEnd {
                    turn_tool_phase_end: true,
                },
                "CUSTOM",
            ),
            (
                SsePayload::ConversationSaved {
                    saved: ConversationSavedBody {
                        revision: 1,
                        tiktoken_prompt_tokens: None,
                    },
                },
                "CUSTOM",
            ),
            (
                SsePayload::SseCapabilities {
                    caps: SseCapabilitiesBody {
                        supported_sse_v: 2,
                        resume_ring_cap: 512,
                        job_id: 1,
                    },
                },
                "CUSTOM",
            ),
            (
                SsePayload::StreamDraining {
                    draining: crate::cm_sse_protocol::sse::protocol::StreamDrainingBody {
                        job_id: 1,
                    },
                },
                "CUSTOM",
            ),
            (
                SsePayload::StreamEnded {
                    ended: StreamEndedBody {
                        job_id: 1,
                        reason: crate::cm_sse_protocol::StreamEndReason::Completed,
                        tiktoken_prompt_tokens: None,
                        missing: Vec::new(),
                    },
                },
                "RUN_FINISHED",
            ),
            (
                SsePayload::Error(SseErrorBody {
                    error: "e".into(),
                    code: Some("ERR".into()),
                    reason_code: None,
                    sub_phase: None,
                    turn_id: None,
                    request_id: None,
                }),
                "RUN_ERROR",
            ),
        ];

        for (payload, expected_type) in &payloads {
            let encoded = encoder.encode(payload);
            let v: serde_json::Value = serde_json::from_str(&encoded)
                .unwrap_or_else(|e| panic!("V2Encoder output invalid JSON: {e}\n  raw: {encoded}"));
            let actual_type = v.get("type").and_then(|t| t.as_str());
            assert_eq!(
                actual_type,
                Some(*expected_type),
                "V2Encoder type mismatch for payload\n  expected: {expected_type}\n  got: {encoded}",
            );
        }
    }
}
