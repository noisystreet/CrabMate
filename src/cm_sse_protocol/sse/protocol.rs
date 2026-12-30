//! 经 SSE `data:` 行发往浏览器等的**控制类** JSON 协议（与 `llm::api::stream_chat` 下发的纯文本 delta 区分）。
//!
//! 统一带版本字段 `v`，键名与 Client **`frontend/src/api/`**（`chat_stream` 等）兼容；新增事件通过新键扩展。
//!
//! **完整契约**（版本、`error`/`code` 与 `tool_result.error_code` 枚举、双端对齐清单）见仓库 **`docs/SSE协议.md`**（与 Client `frontend/src/sse_dispatch/` 对齐）。

pub use crate::cm_sse_protocol::{SSE_PROTOCOL_VERSION, StreamEndReason};

/// 服务端为每条 `/chat/stream` SSE 事件分配的 **`id:`**（`Last-Event-ID`）环形缓冲容量（仅内存；进程重启后不可恢复）。
pub const SSE_RESUME_RING_CAP: usize = 512;

fn default_sse_v() -> u8 {
    SSE_PROTOCOL_VERSION
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SseMessage {
    #[serde(default = "default_sse_v")]
    pub v: u8,
    #[serde(flatten)]
    pub payload: SsePayload,
}

/// 控制面负载：`untagged` 按字段形状区分，顺序从更特异的结构到更通用的结构。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)] // `ToolResultBody` 承载完整工具输出（含软字段），保持直存便于测试/双端对齐
pub enum SsePayload {
    /// 流式对话失败（`chat_stream_handler` 等）
    Error(SseErrorBody),
    /// 工作流 / 命令审批（Web 等）
    CommandApproval {
        command_approval_request: CommandApprovalBody,
    },
    /// Web 澄清问卷：模型经工具 `present_clarification_questionnaire` 成功后由 `execute_tools` 补发；用户下一条 `POST /chat*` 带 `clarify_questionnaire_answers`。
    ClarificationQuestionnaire {
        #[serde(rename = "clarification_questionnaire")]
        clarification_questionnaire: ClarificationQuestionnaireBody,
    },
    /// 工具调用摘要（执行前）
    ToolCall {
        tool_call: ToolCallSummary,
    },
    /// 工具完整输出
    ToolResult {
        tool_result: ToolResultBody,
    },
    /// 后台任务终态补发（Phase 2，尽力而为）：仅当**原 SSE 连接仍存活**时投递；
    /// 连接已关闭则静默丢弃（主通道是轮询 `GET /tools/jobs/{id}`）。旧客户端忽略未知顶层键。
    ToolJobFinished {
        #[serde(rename = "tool_job_finished")]
        tool_job_finished: ToolJobFinishedBody,
    },
    WorkspaceChanged {
        workspace_changed: bool,
    },
    ToolRunning {
        tool_running: bool,
    },
    /// 工具执行中的输出片段（如 PTY / 长命令）；**不**进入模型上下文；最终以 `ToolResult` 收束。
    ToolOutputChunk {
        #[serde(rename = "tool_output_chunk")]
        tool_output_chunk: ToolOutputChunkBody,
    },
    /// 模型正在流式输出 tool_calls（选工具 / 解析参数），尚未进入本地工具执行
    ParsingToolCalls {
        parsing_tool_calls: bool,
    },
    /// 后续 SSE 纯文本增量为助手 **终答** `content`（此前为思维链 `reasoning_*`）；无思维链时也会在**首段**正文前下发，供 Web 分色。
    AssistantAnswerPhase {
        #[serde(rename = "assistant_answer_phase")]
        assistant_answer_phase: bool,
    },
    /// 回合段开始：锚定「某 `tool_call_id` 之前」的旁注（晚到 delta 仍挂此锚点）。
    TurnSegmentStart {
        #[serde(rename = "turn_segment_start")]
        start: TurnSegmentStartBody,
    },
    /// 回合段结束：关闭 `turn_segment_start` 所开段。
    TurnSegmentEnd {
        #[serde(rename = "turn_segment_end")]
        end: TurnSegmentEndBody,
    },
    /// 工具批结束：后续正文增量为 post-tool 终答（与 `assistant_answer_phase` 配合）。
    TurnToolPhaseEnd {
        #[serde(rename = "turn_tool_phase_end")]
        turn_tool_phase_end: bool,
    },
    /// 预留：例如 PER 要求前端提示「须补充结构化规划」
    PlanRequired {
        plan_required: bool,
    },
    /// 分阶段规划：每步结束短分隔线。Web 用本事件追加。（`false` 保留兼容，客户端可忽略。）
    ChatUiSeparator {
        /// `true` 为短分隔线。
        #[serde(rename = "chat_ui_separator")]
        short: bool,
    },
    /// 本会话已成功写入存储后的 revision（供 Web 分叉 `POST /chat/branch` 与冲突检测）。
    ConversationSaved {
        #[serde(rename = "conversation_saved")]
        saved: ConversationSavedBody,
    },
    /// `#1660`：**Plan** 模式终答里的结构化计划（`agent_reply_plan` v1 的副本），
    /// 在 `conversation_saved` 之后补发；确认走 `POST /chat*` 的 `plan_confirmation`。
    PlanArtifact {
        #[serde(rename = "plan_artifact")]
        plan_artifact: PlanArtifactBody,
    },
    /// 时间线旁注（审批结果等）；Web 可展示，**不**进入模型上下文。
    TimelineLog {
        #[serde(rename = "timeline_log")]
        log: TimelineLogBody,
    },
    /// 思维过程调试：结构化 trace（默认下发；`CM_THINKING_TRACE_ENABLED=0` 关闭；不进模型上下文）。
    ThinkingTrace {
        #[serde(rename = "thinking_trace")]
        trace: ThinkingTraceBody,
    },
    /// 首帧能力协商：`supported_sse_v` 与 Rust `SSE_PROTOCOL_VERSION` 一致；`resume_ring_cap` 为环形缓冲条数。
    SseCapabilities {
        #[serde(rename = "sse_capabilities")]
        caps: SseCapabilitiesBody,
    },
    /// 模型/工具执行已结束，正在落盘等收尾；**非**终态。官方 Web 可进入 Draining 文案，仍须读完 body。
    StreamDraining {
        #[serde(rename = "stream_draining")]
        draining: StreamDrainingBody,
    },
    /// 流正常结束（任务完成或已从 hub 注销）；客户端可停止重连。
    StreamEnded {
        #[serde(rename = "stream_ended")]
        ended: StreamEndedBody,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SseErrorBody {
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// 与 `code` 配合的**细分子码**（如 `code=plan_rewrite_exhausted` 时的失败类别），供客户端分支处理；旧客户端忽略即可。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    /// Web 流任务 id（与响应头 **`x-stream-job-id`** / `sse_capabilities.job_id` 一致）；非 Web 路径可省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<u64>,
    /// 失败时所处的编排子阶段：`planner` \| `executor` \| `reflect`（与 `agent_turn` PER 命名对齐）；旧客户端忽略即可。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_phase: Option<String>,
    /// 与当次 HTTP **`x-request-id`** / `ApiError.request_id` 同值；旧客户端忽略即可（**不** bump 协议版本）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl SseErrorBody {
    /// 附带排障关联 id（空串视为未设置）。
    #[must_use]
    pub fn with_request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id.filter(|s| !s.trim().is_empty());
        self
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CommandApprovalBody {
    /// 命令名 / 工具名（`run_command` 未知命令时为 argv0，如 `curl`）。
    pub command: String,
    /// 参数串，**不含** `command`（客户端按 `command + " " + args` 展示）。`run_command` 未知命令为 argv 余下部分；无参为空串。
    pub args: String,
    /// 永久允许时写入进程内白名单的键；缺省则使用 `command` 小写（与 `run_command` 行为一致）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowlist_key: Option<String>,
    /// 本次审批发生时所处的权限等级（`chat` / `read` / `workspace` / `approved` / `unrestricted`）。
    ///
    /// 设计 `permission_levels.md` §16.5：弹窗要能回答「这是**哪一档**在请求越界」，
    /// 否则用户点 `AllowAlways` 时不知道自己在给谁扩大权限。缺省省略（未接线等级的旧路径），
    /// 出站不出现该键，旧客户端按键存在性解析不受影响；不需要提升 `SSE_PROTOCOL_VERSION`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_level: Option<String>,
}

/// 澄清问卷单题字段（与 `present_clarification_questionnaire` 工具参数对齐）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClarificationQuestionField {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// `text` 或 `choice`（预留；Web 当前均以文本提交）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClarificationQuestionnaireBody {
    pub questionnaire_id: String,
    pub intro: String,
    pub questions: Vec<ClarificationQuestionField>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ToolCallSummary {
    pub name: String,
    /// 展示用摘要（与 `summarize_tool_call*` 同源）。
    ///
    /// **契约不变量（#1604）：推不出来时省略该键**——形如 `tool: <name>` 的占位文案
    /// 永不作为 `summary` 下发，否则消费方无法区分「信号缺失」与「真实值恰好是这句」。
    /// 消费方据此按「缺键 ⇒ 没有摘要」处理：官方 Client 的 `ag_ui_parser` 把它读成空串，
    /// 再由 `tool_display` 从参数 JSON 重建展示行。**不**提升 `SSE_PROTOCOL_VERSION`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_id: Option<String>,
    /// 与本轮 `tool_calls[].id` / `tool_result.tool_call_id` 对齐，供前端将结果写回正确占位气泡。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// 与 `redact::tool_arguments_preview_for_sse` 一致：单行截断的 `function.arguments` 预览；缺省省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments_preview: Option<String>,
    /// 配置 `sse_tool_call_include_arguments` 为真时下发；经 `redact::tool_arguments_redacted_for_sse` 脱敏后截断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    /// 本回合生效的权限等级（`chat` / `read` / … / `unrestricted`），设计 §11.3。
    ///
    /// 让时间线能回答「这一步是在哪一档下跑的」：事后排查「为什么这个工具被拒」时，
    /// 不必再去翻当时的 `/chat` 请求或配置快照。缺省省略（未接线等级的旧路径）；
    /// 属可选字段，**不**提升 `SSE_PROTOCOL_VERSION`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_level: Option<String>,
}

/// [`SsePayload::ToolOutputChunk`] 内层体：与 `tool_call` / `tool_result` 共用 **`tool_call_id`**。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ToolOutputChunkBody {
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub seq: u64,
    #[serde(default)]
    pub chunk: String,
    /// `stdout` / `stderr` / `combined`（PTY 常为合并流，省略或 `combined`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
}

/// 与 `crate::cm_tool_result::CRABMATE_TOOL_ENVELOPE_VERSION_V1` 对齐（避免向 `cm_sse_protocol` 拉入 `cm_tools` 的重依赖）。
const CRABMATE_TOOL_ENVELOPE_VERSION_V1: u32 = 1;

fn default_tool_result_payload_version() -> u32 {
    CRABMATE_TOOL_ENVELOPE_VERSION_V1
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ToolResultBody {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal_id: Option<String>,
    /// 与 `crabmate_tool.v` 对齐的**工具结果载荷版本**（区别于顶层 `SseMessage.v` / `SSE_PROTOCOL_VERSION`）。
    #[serde(default = "default_tool_result_payload_version")]
    pub result_version: u32,
    /// 与 `summarize_tool_call` 同源；与 `output` 同帧下发，供 Web 在工具结束后再展示「先摘要后输出」。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// 与 `tool_error::ToolFailureCategory::as_str` / `crabmate_tool.failure_category` 一致；失败时由 `error_code` 推导。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_category: Option<String>,
    /// 与 `crabmate_tool.retryable` 一致：启发式，非保证。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// `serial` 或 `parallel_readonly_batch`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel_batch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
    /// 可选：与工具 `output` 首行 **`crabmate_tool_output`** JSON 同源的小型结构化预览（**不含**文件正文），供 Web/集成方解析。
    /// 当前由 **`read_file`** / **`read_dir`** / **`list_tree`** 等只读文件工具填充；其它工具省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_preview: Option<serde_json::Value>,
    /// 可选：后台任务启动帧（`run_command` 的 `async=true`；契约 `background_tool_jobs_contract.md` §2）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_job_poll_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_job_status: Option<String>,
}

/// 后台任务终态补发体（契约 `background_tool_jobs_contract.md` §5）。
///
/// **尽力而为**：仅当原 SSE 连接仍存活时投递；连接已关闭则静默丢弃。
/// 字段与启动帧（`ToolResultBody.tool_job_*`）的 `tool_job_id` 对齐。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ToolJobFinishedBody {
    /// 与启动帧一致。
    pub tool_job_id: String,
    /// `succeeded` | `failed` | `cancelled` | `timed_out`。
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// 终态摘要（与 `summarize_tool_call` 同源）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// 失败词汇（契约 §7）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TurnSegmentStartBody {
    pub segment_id: String,
    /// `commentary`（工具前旁注）或 `answer`（终答段）。
    pub kind: String,
    /// 若非空：本段展示在该 `tool_call_id` **之前**。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_tool_call_id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TurnSegmentEndBody {
    pub segment_id: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConversationSavedBody {
    pub revision: u64,
    /// 落盘后会话 prompt token 粗估（tiktoken-rs；与 `GET /conversation/messages` 同规则）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiktoken_prompt_tokens: Option<crate::cm_types::TiktokenPromptTokensSnapshot>,
}

/// SSE **`plan_artifact`**（#1660）：**Plan** 模式回合终答里解析出的结构化计划
/// （`agent_reply_plan` v1 的副本），在 `conversation_saved` 之后补发一帧。
///
/// 口径见 **`docs/design/plan_artifact_confirmation.md`**。要点：
///
/// - **只在 `session_mode == plan` 的回合下发**（Ask / Act 一律不发）——Act 路径里的
///   `agent_reply_plan` 是终答门控的校验件，不是给用户确认的计划。
/// - **`plan_id` 由内容派生**（[`crate::cm_agent::plan_artifact::plan_artifact_id`]），
///   `POST /chat*` 的 `plan_confirmation.plan_id` 回传后由服务端重算核对。
/// - 模型本轮**没**给出合法计划时**不发**该帧（Plan 模式不强制结构化产物，见设计稿 D2）——
///   消费方必须把「没有 `plan_artifact` 帧」当成合法的常规回合，而不是协议错误。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlanArtifactBody {
    /// `pa_` + 16 位十六进制，内容派生（同 `steps` ⇒ 同 id）。
    pub plan_id: String,
    /// `true` = 模型判定本轮无可分步任务（`agent_reply_plan` 的 `no_task`），此时 `steps` 为空。
    #[serde(default)]
    pub no_task: bool,
    /// 步骤：只有 `id` / `description`（工作流节点绑定与 `executor_kind` 不进线协议）。
    pub steps: Vec<PlanArtifactStepBody>,
    /// 本帧所属会话**落盘后**的 `revision`，与紧邻的 `conversation_saved.revision` 同值；
    /// 确认请求带 `expected_revision` 时按它做防过期比对。
    pub revision: u64,
}

/// `plan_artifact.steps[]` 的元素。
///
/// `id` 与 `agent_reply_plan` 的 `steps[].id` 一致（`plan_confirmation.steps[].id` 按它回传，
/// 服务端允许用户**删改**步骤：`plan_id` 只用于「确认的是哪一份计划」，不校验步骤未变）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlanArtifactStepBody {
    pub id: String,
    pub description: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SseCapabilitiesBody {
    pub supported_sse_v: u8,
    pub resume_ring_cap: usize,
    /// 本流在队列与 hub 中的 `job_id`；断线重连时填入 `stream_resume.job_id`。
    pub job_id: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StreamDrainingBody {
    pub job_id: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StreamEndedBody {
    pub job_id: u64,
    /// `completed` | `truncated` | `cancelled` | `conflict` | `fallback` | `partial` | `no_output` | `gone`
    pub reason: StreamEndReason,
    /// 回合结束时的 prompt token 粗估（成功路径通常已先发 `conversation_saved`；便于底栏即时更新）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiktoken_prompt_tokens: Option<crate::cm_types::TiktokenPromptTokensSnapshot>,
    /// `reason == partial` 时「还差什么」：第 ② 层判定给出的未覆盖项（上限 8 条 × 120 字）。
    ///
    /// **只在 `partial` 时非空**：其它终态一律为空，`skip_serializing_if` 让字段直接缺席，
    /// 因此对既有帧是纯增量（#1472）。判定不可用 / 证据已变时同样为空（fail-open）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TimelineLogBody {
    /// 如 `approval_decision`、`approval_request`（与前端展示分类一致即可）。
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// `thinking_trace` 负载：`op` 区分语义；`chunk` 为推理流增量片段；`context_snapshot` 为工具前后上下文摘要（非全文）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ThinkingTraceBody {
    /// `reasoning_delta` | `answer_phase` | `tool_call` | `tool_done`
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_snapshot: Option<String>,
}

/// 序列化为单行 JSON，供 `Event::data(...)` 使用。
/// 委托到当前默认编码器（`V2Encoder` / `default_encoder`）。
pub fn encode_message(payload: SsePayload) -> String {
    let encoder = super::encoder::default_encoder();
    encoder.encode(&payload)
}

/// v1 编码器内部实现（仅测试使用）。
#[cfg(test)]
pub(crate) fn encode_message_v1(payload: &SsePayload) -> String {
    serde_json::to_string(&SseMessage {
        v: SSE_PROTOCOL_VERSION,
        payload: payload.clone(),
    })
    .unwrap_or_else(|e| {
        log::error!(
            target: "crabmate",
            "sse_protocol encode failed error={}",
            e
        );
        format!(
            r#"{{"v":{},"error":"内部协议序列化失败","code":"SSE_ENCODE"}}"#,
            SSE_PROTOCOL_VERSION
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_sse_protocol::StreamEndReason;
    use proptest::prelude::*;

    #[test]
    fn roundtrip_clarification_questionnaire() {
        let s = encode_message_v1(&SsePayload::ClarificationQuestionnaire {
            clarification_questionnaire: ClarificationQuestionnaireBody {
                questionnaire_id: "q1".into(),
                intro: "请补充".into(),
                questions: vec![ClarificationQuestionField {
                    id: "scope".into(),
                    label: "范围？".into(),
                    hint: Some("可选".into()),
                    required: Some(true),
                    kind: Some("text".into()),
                }],
            },
        });
        let m: SseMessage = serde_json::from_str(&s).unwrap();
        assert!(matches!(
            m.payload,
            SsePayload::ClarificationQuestionnaire { .. }
        ));
    }

    #[test]
    fn roundtrip_parsing_tool_calls() {
        let s = encode_message_v1(&SsePayload::ParsingToolCalls {
            parsing_tool_calls: true,
        });
        let m: SseMessage = serde_json::from_str(&s).unwrap();
        assert!(matches!(
            m.payload,
            SsePayload::ParsingToolCalls {
                parsing_tool_calls: true
            }
        ));
    }

    #[test]
    fn roundtrip_assistant_answer_phase() {
        let s = encode_message_v1(&SsePayload::AssistantAnswerPhase {
            assistant_answer_phase: true,
        });
        assert!(s.contains("\"assistant_answer_phase\":true"));
        let m: SseMessage = serde_json::from_str(&s).unwrap();
        assert!(matches!(
            m.payload,
            SsePayload::AssistantAnswerPhase {
                assistant_answer_phase: true
            }
        ));
    }

    #[test]
    fn roundtrip_tool_running() {
        let s = encode_message_v1(&SsePayload::ToolRunning { tool_running: true });
        let m: SseMessage = serde_json::from_str(&s).unwrap();
        assert_eq!(m.v, SSE_PROTOCOL_VERSION);
        assert!(matches!(
            m.payload,
            SsePayload::ToolRunning { tool_running: true }
        ));
    }

    #[test]
    fn roundtrip_tool_output_chunk() {
        let s = encode_message_v1(&SsePayload::ToolOutputChunk {
            tool_output_chunk: ToolOutputChunkBody {
                tool_call_id: "tc1".into(),
                name: Some("terminal_session".into()),
                seq: 3,
                chunk: "hello\n".into(),
                stream: Some("combined".into()),
            },
        });
        assert!(s.contains("\"tool_output_chunk\""));
        let m: SseMessage = serde_json::from_str(&s).unwrap();
        match m.payload {
            SsePayload::ToolOutputChunk { tool_output_chunk } => {
                assert_eq!(tool_output_chunk.tool_call_id, "tc1");
                assert_eq!(tool_output_chunk.seq, 3);
                assert_eq!(tool_output_chunk.chunk, "hello\n");
                assert_eq!(tool_output_chunk.stream.as_deref(), Some("combined"));
            }
            _ => panic!("expected tool_output_chunk payload"),
        }
    }

    #[test]
    fn deserialize_legacy_no_v_field() {
        let m: SseMessage = serde_json::from_str(r#"{"tool_running":false}"#).unwrap();
        assert_eq!(m.v, SSE_PROTOCOL_VERSION);
        assert!(matches!(
            m.payload,
            SsePayload::ToolRunning {
                tool_running: false
            }
        ));
    }

    #[test]
    fn error_with_code() {
        let s = encode_message_v1(&SsePayload::Error(SseErrorBody {
            error: "x".into(),
            code: Some("E".into()),
            reason_code: None,
            turn_id: None,
            sub_phase: None,
            request_id: None,
        }));
        assert!(s.contains(&format!("\"v\":{}", SSE_PROTOCOL_VERSION)));
        assert!(s.contains("\"code\":\"E\""));
    }

    #[test]
    fn error_with_reason_code() {
        let s = encode_message_v1(&SsePayload::Error(SseErrorBody {
            error: "x".into(),
            code: Some("plan_rewrite_exhausted".into()),
            reason_code: Some("plan_missing".into()),
            turn_id: None,
            sub_phase: Some("reflect".into()),
            request_id: None,
        }));
        assert!(s.contains("\"reason_code\":\"plan_missing\""));
    }

    #[test]
    fn tool_result_with_structured_fields() {
        let s = encode_message_v1(&SsePayload::ToolResult {
            tool_result: ToolResultBody {
                name: "run_command".into(),
                goal_id: None,
                result_version: 1,
                summary: Some("ls".into()),
                output: "退出码：1".into(),
                ok: Some(false),
                exit_code: Some(1),
                error_code: Some("command_failed".into()),
                failure_category: Some("external".into()),
                retryable: Some(false),
                tool_call_id: Some("tc1".into()),
                execution_mode: Some("serial".into()),
                parallel_batch_id: None,
                stdout: Some(String::new()),
                stderr: Some("permission denied".into()),
                structured_preview: None,
                tool_job_id: None,
                tool_job_poll_url: None,
                tool_job_status: None,
            },
        });
        let m: SseMessage = serde_json::from_str(&s).unwrap();
        match m.payload {
            SsePayload::ToolResult { tool_result } => {
                assert_eq!(tool_result.name, "run_command");
                assert_eq!(tool_result.summary.as_deref(), Some("ls"));
                assert_eq!(tool_result.ok, Some(false));
                assert_eq!(tool_result.exit_code, Some(1));
                assert_eq!(tool_result.error_code.as_deref(), Some("command_failed"));
                assert_eq!(tool_result.failure_category.as_deref(), Some("external"));
                assert_eq!(tool_result.retryable, Some(false));
                assert_eq!(tool_result.tool_call_id.as_deref(), Some("tc1"));
                assert_eq!(tool_result.execution_mode.as_deref(), Some("serial"));
                assert_eq!(tool_result.stderr.as_deref(), Some("permission denied"));
                assert!(tool_result.structured_preview.is_none());
            }
            _ => panic!("expected tool_result payload"),
        }
    }

    /// #1604：`summary` 推不出来时**省略该键**——线上不再出现 `tool: <name>` 这类假文案。
    #[test]
    fn tool_call_summary_omitted_when_unavailable() {
        let s = encode_message_v1(&SsePayload::ToolCall {
            tool_call: ToolCallSummary {
                name: "date_calc".into(),
                summary: None,
                goal_id: None,
                tool_call_id: Some("tc1".into()),
                arguments_preview: Some("{}".into()),
                arguments: None,
                permission_level: None,
            },
        });
        assert!(
            !s.contains("\"summary\""),
            "summary must be omitted when unavailable, got: {s}"
        );
        // 缺键仍可反序列化（`Option` + `default`），语义 = 没有摘要。
        let m: SseMessage = serde_json::from_str(&s).expect("missing summary must stay decodable");
        match m.payload {
            SsePayload::ToolCall { tool_call } => assert!(tool_call.summary.is_none()),
            other => panic!("expected tool_call payload, got {other:?}"),
        }
        // 旧帧（带 `summary`）照旧解码，客户端无需窗口。
        let legacy = r#"{"v":2,"tool_call":{"name":"date_calc","summary":"x"}}"#;
        let m: SseMessage = serde_json::from_str(legacy).expect("legacy frame still decodes");
        match m.payload {
            SsePayload::ToolCall { tool_call } => {
                assert_eq!(tool_call.summary.as_deref(), Some("x"))
            }
            other => panic!("expected tool_call payload, got {other:?}"),
        }
    }

    #[test]
    fn roundtrip_chat_ui_separator() {
        let s = encode_message_v1(&SsePayload::ChatUiSeparator { short: true });
        assert!(s.contains("\"chat_ui_separator\":true"));
        let m: SseMessage = serde_json::from_str(&s).unwrap();
        assert!(matches!(
            m.payload,
            SsePayload::ChatUiSeparator { short: true }
        ));
        let s2 = encode_message_v1(&SsePayload::ChatUiSeparator { short: false });
        let m2: SseMessage = serde_json::from_str(&s2).unwrap();
        assert!(matches!(
            m2.payload,
            SsePayload::ChatUiSeparator { short: false }
        ));
    }

    fn arb_short_text() -> impl Strategy<Value = String> {
        // Keep payloads compact so CI stays fast and outputs readable.
        "[a-zA-Z0-9_\\- ]{0,32}".prop_map(|s| s.trim().to_string())
    }

    proptest! {
        #[test]
        fn prop_tool_running_roundtrip_and_version(tool_running in any::<bool>()) {
            let encoded = encode_message_v1(&SsePayload::ToolRunning { tool_running });
            let parsed: SseMessage = serde_json::from_str(&encoded).unwrap();
            prop_assert_eq!(parsed.v, SSE_PROTOCOL_VERSION);
            match parsed.payload {
                SsePayload::ToolRunning { tool_running: got } => prop_assert_eq!(got, tool_running),
                other => prop_assert!(false, "unexpected payload: {:?}", other),
            }
        }

        #[test]
        fn prop_error_payload_roundtrip(
            error in arb_short_text(),
            code in proptest::option::of(arb_short_text()),
            reason_code in proptest::option::of(arb_short_text()),
            turn_id in proptest::option::of(any::<u64>()),
            sub_phase in proptest::option::of(arb_short_text()),
        ) {
            let payload = SsePayload::Error(SseErrorBody {
                error,
                code,
                reason_code,
                turn_id,
                sub_phase,
                request_id: None,
            });
            let encoded = encode_message_v1(&payload);
            let parsed: SseMessage = serde_json::from_str(&encoded).unwrap();
            prop_assert_eq!(parsed.v, SSE_PROTOCOL_VERSION);
            match (payload, parsed.payload) {
                (SsePayload::Error(expect), SsePayload::Error(got)) => {
                    prop_assert_eq!(got.error, expect.error);
                    prop_assert_eq!(got.code, expect.code);
                    prop_assert_eq!(got.reason_code, expect.reason_code);
                    prop_assert_eq!(got.turn_id, expect.turn_id);
                    prop_assert_eq!(got.sub_phase, expect.sub_phase);
                    prop_assert_eq!(got.request_id, expect.request_id);
                }
                (_, other) => prop_assert!(false, "unexpected payload: {:?}", other),
            }
        }

        #[test]
        fn prop_stream_ended_reason_is_parsable(job_id in any::<u64>(), reason_idx in 0usize..7usize) {
            let reason = match reason_idx {
                0 => StreamEndReason::Completed,
                1 => StreamEndReason::Truncated,
                2 => StreamEndReason::Cancelled,
                3 => StreamEndReason::Conflict,
                4 => StreamEndReason::Fallback,
                5 => StreamEndReason::NoOutput,
                _ => StreamEndReason::Gone,
            };
            let encoded = encode_message_v1(&SsePayload::StreamEnded {
                ended: StreamEndedBody {
                    job_id,
                    reason,
                    tiktoken_prompt_tokens: None,
                    missing: Vec::new(),
                },
            });
            let parsed: SseMessage = serde_json::from_str(&encoded).unwrap();
            match parsed.payload {
                SsePayload::StreamEnded { ended } => {
                    prop_assert_eq!(ended.job_id, job_id);
                    prop_assert_eq!(ended.reason, reason);
                }
                other => prop_assert!(false, "unexpected payload: {:?}", other),
            }
        }
    }
}
