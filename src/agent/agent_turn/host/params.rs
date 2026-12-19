//! Web/CLI 共用：外层循环的运行期参数。
//!
//! 可变状态归属（TurnState / PerCoord / Budget / Flight）见
//! **`docs/design/run_loop_state_ownership.md`**。
//!
//! **`RunLoopCtx`**：整场固定的输入上下文，按职责分为四块（降低扁平字段带来的隐式耦合）：
//! - [`RunLoopCore`]：LLM 接入、配置快照、工具表与工作目录；
//! - [`RunLoopIo`]：取消 / `no_stream`，以及嵌套的 [`super::TurnControlSink`]；
//! - [`RunLoopAttach`]：工具运行时句柄、缓存、记忆；
//! - [`RunLoopObs`]：Chrome trace、结构化 tracing、HTTP 审计、[`crate::process_handles::TurnProcessHandles`]。
//!
//! **`RunLoopTurnState`**：可变会话状态与本回合决策覆盖（私有 **`messages_buf`**、**`messages()`** / **`messages_buffer_mut()`**、**`messages_revision`**、`sub_phase`、模型/温度覆盖、[`TurnPlannerHints`] 等）。
//! **勿**在此袋存放终答 Gate / 工作流反思 / 外循环 pre-gate 计数（那些在 `PerCoordinator`）。
//!
//! **`messages_revision`**：在每次**就地**改写消息缓冲、以及每次 [`crate::agent::context_window::prepare_messages_for_model`] 完成后递增（单调；
//! 可与 `PerCoordinator` 的 workflow_validate 层缓存失效语义对照排障）。
//!
//! **`RunLoopParams`**：二者合一，供 `run_agent_turn_common` 与各子模块持有单一句柄。
//!
//! **[`OuterLoopPlanCallModelRole`]**：单 Agent **`outer_loop`** 每次 **P** 步选用 planner 端点还是 executor 端点（与 `iteration_count` 对应关系集中在一处）。

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::agent::turn_budget::TurnBudgetCounter;

use crate::workspace::changelist::WorkspaceChangelist;

use super::errors::AgentTurnSubPhase;
use super::turn_sink::TurnControlSink;
use crate::PerTurnFlight;
use crate::WebRequestAudit;
use crate::agent::agent_turn::policy::messages::{
    insert_separator_after_last_user_for_turn, push_assistant_merging_trailing_empty_placeholder,
};
use crate::agent::plan_artifact::PlanStepExecutorKind;
use crate::config::AgentConfig;
use crate::memory::long_term_memory::LongTermMemoryRuntime;
use crate::types::{LlmSeedOverride, Message};

/// LLM 接入、配置快照与工作目录（整场不变）。
pub(crate) struct RunLoopCore<'a> {
    pub llm_backend: &'a (dyn crate::llm::ChatCompletionsBackend + 'static),
    pub client: &'a reqwest::Client,
    pub api_key: &'a str,
    pub cfg: &'a Arc<AgentConfig>,
    pub tools_defs: &'a [crate::types::Tool],
    pub effective_working_dir: &'a Path,
    pub workspace_is_set: bool,
    /// 子 Agent 委托能力（#839 P1）；`None` = `subagent_enabled = false` 或未接线。
    ///
    /// 由 `run_agent_turn` 在持有凭据的一侧装配；工具层拿到的只是这个能力对象，
    /// **看不到 `client` / `api_key`**。
    ///
    /// **持有 `Arc` 而非引用**：回合级所有权必须跟着 `RunLoopParams` 走。早先版本用
    /// `Box::leak` 换取 `'a`，那是**每回合永久泄漏**一个 delegator（它含只读工具全集与
    /// `system_prompt`），长期运行会持续增长。
    pub delegator: Option<Arc<dyn crate::cm_tools::delegation_host::SubAgentDelegator>>,
}

/// 环内**整场不变**的输入，供执行层逐层透传。
///
/// 这几个字段原先从 [`RunLoopCore`] 起，每过一层（`WebExecuteCtx` → `ExecuteToolsCommonCtx` →
/// `SerialToolLoopState`）就逐字段复制一遍。收成一个结构后，下游只持**一个** `Copy` 的引用集合：
/// 将来任何环级能力只需在这里加一处，不必改三份字段表。
///
/// 只放**当前真被执行层读**的字段：`llm_backend` / `client` / `api_key` 仍留在 [`RunLoopCore`]，
/// 等真正有用到它们的环级能力（如 #839 P1 的 delegator）时再加进来，避免先堆前瞻字段。
#[derive(Clone)]
pub(crate) struct LoopEnv<'a> {
    pub cfg: &'a Arc<AgentConfig>,
    /// 本会话完整工具定义（未按步收窄）；模型可见工具与越权提示共用这一份。
    pub tools_defs: &'a [crate::types::Tool],
    pub effective_working_dir: &'a Path,
    pub workspace_is_set: bool,
    /// 子 Agent 委托能力（#839 P1）。
    ///
    /// 正是本结构文档里预留的「真正有用到它们的环级能力」：执行层要把这个能力对象
    /// 透到 `DispatchToolParams.delegation`，而它**不含**任何凭据。
    ///
    /// 用 `Arc` 而非引用：`env()` 只能从 `&self` 取字段，借不到 `'a`；
    /// `Arc` clone 是常数开销，且不引入任何生命周期把戏。
    pub delegator: Option<Arc<dyn crate::cm_tools::delegation_host::SubAgentDelegator>>,
}

impl<'a> RunLoopCore<'a> {
    /// 把整场不变的输入投影为 [`LoopEnv`]。
    pub(crate) fn env(&self) -> LoopEnv<'a> {
        LoopEnv {
            cfg: self.cfg,
            tools_defs: self.tools_defs,
            effective_working_dir: self.effective_working_dir,
            workspace_is_set: self.workspace_is_set,
            delegator: self.delegator.clone(),
        }
    }
}

/// SSE/流式、取消与 CLI/TUI 侧回调（传输语义）。
///
/// 控制面见 [`TurnControlSink`]（`turn_sink`）。
pub(crate) struct RunLoopIo<'a> {
    pub no_stream: bool,
    pub cancel: Option<Arc<AtomicBool>>,
    pub control: TurnControlSink<'a>,
}

/// 工具运行时、缓存、记忆与分阶段冻结开关（执行附件）。
pub(crate) struct RunLoopAttach<'a> {
    pub web_tool_ctx: Option<&'a dyn crate::cm_approval::ApprovalBroker>,
    pub per_flight: Option<Arc<PerTurnFlight>>,
    pub long_term_memory: Option<Arc<LongTermMemoryRuntime>>,
    /// `conversation_id` 或 CLI 固定 `cli`；`None` 时不按会话隔离（跳过记忆）。
    pub long_term_memory_scope_id: Option<String>,
    /// MCP stdio 多服务器回合句柄；`None` 时不处理 `mcp__*` 工具名。
    pub mcp_turn: Option<crate::mcp::McpTurnHandle>,
    /// 单轮内 `read_file` 磁盘缓存；`None` 且配置启用时由 `run_agent_turn` 创建。
    pub read_file_turn_cache: Option<Arc<crate::read_file_turn_cache::ReadFileTurnCache>>,
    /// 本会话工作区变更集；`None` 时不记录/不注入（见 `session_workspace_changelist_*` 配置）。
    pub workspace_changelist: Option<Arc<WorkspaceChangelist>>,
    /// 多角色工作台：本回合工具白名单；`None` 不限制。
    pub turn_allowed_tool_names: Option<Arc<HashSet<String>>>,
    /// 本回合会话工作模式（Ask/Plan/Act）；门控之后挂只读约束。
    pub session_mode: crate::cm_types::SessionMode,
    /// 本回合权限等级的能力快照（设计 §7.4：各执行点只读 `caps`，不读 `cfg.permission_level`）。
    pub permission: crate::cm_agent::permission::PermissionCaps,
}

/// Chrome trace、结构化 tracing、HTTP 审计与进程级句柄。
pub(crate) struct RunLoopObs {
    /// 整请求 Chrome trace（`CM_REQUEST_CHROME_TRACE_DIR`）；`None` 关闭。
    pub request_chrome_trace: Option<std::sync::Arc<crate::request_chrome_trace::RequestTurnTrace>>,
    /// Web `/chat*`：结构化日志根 span（`job_id` / `conversation_id` / 外层轮次 / 当前工具）；CLI 等为 `None`。
    pub tracing_chat_turn: Option<Arc<crate::observability::TracingChatTurn>>,
    /// Web：HTTP 审计；非 Web 为 `None`。
    pub request_audit: Option<Arc<WebRequestAudit>>,
    /// 回合句柄：工具统计记录器等（[`TurnProcessHandles`](crate::process_handles::TurnProcessHandles)；与 [`crate::TurnRequest::obs`] 的 `process_handles` 同源）。
    pub process_handles: Arc<crate::process_handles::TurnProcessHandles>,
    /// per-step trace sink（bench/e2e 注入；`None` 时零开销）。
    /// 由 [`crate::AgentTurnTransport::trace_sink`] 传入，供 LLM 请求/响应、工具调用前后 emit
    /// [`crate::cm_llm::TraceEvent`]。
    pub trace_sink: Option<Arc<dyn crate::cm_llm::TraceSink>>,
    /// 后台任务注册表（`run_command` 的 `async=true`）；`None` 时返回未启用。
    pub tool_job_registry: Option<std::sync::Arc<crate::jobs::tool_jobs::ToolJobRegistry>>,
}

/// 单轮 `run_agent_turn` 内相对稳定的一侧（整场不应再混入会话可变字段）。
pub(crate) struct RunLoopCtx<'a> {
    pub core: RunLoopCore<'a>,
    pub io: RunLoopIo<'a>,
    pub attach: RunLoopAttach<'a>,
    pub obs: RunLoopObs,
}

/// 单轮 planner / Act 句执行约束相关的**附加约束**（与 `messages` 正交），集中存放以避免 `RunLoopTurnState` 顶层散落布尔与 `Option`。
///
/// - **执行约束临时 system**：Act 句启发式命中只读约束时，在首轮 P 前注入（见 [`crate::types::Message::system_execution_constraint_hint`]）。
/// - **分步子代理**：当前步 `executor_kind` 收窄可见工具（常规外环为 `None`）。
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnPlannerHints {
    pub(crate) execution_constraint_hint: Option<String>,
    pub(crate) step_executor_constraint: Option<PlanStepExecutorKind>,
    /// 本回合起点启发式快照（供 [`TurnRouteDecisionV1`] 组装）。
    pub(crate) turn_start_snapshot: Option<crate::agent::agent_turn::policy::TurnStartSnapshot>,
}

/// 单 Agent [`super::outer_loop::run_agent_outer_loop`] 内每次 **P** 调用对应的模型端点角色。
///
/// 将「第几轮用 planner vs executor」从隐式 `iteration_count >= 2` 收拢为显式枚举，便于 tracing 与文档对齐。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OuterLoopPlanCallModelRole {
    /// 首轮及唯一一轮：走 `planner_model` / planner 覆盖；**不**应用 executor 的 `api_base` / `api_key` 覆盖。
    PlannerRound,
    /// 第二轮及以后：走 `executor_model` / executor 覆盖；可应用 `executor_api_base` / `executor_api_key`。
    ExecutorRound,
}

impl OuterLoopPlanCallModelRole {
    /// `iteration_count` 为 `run_outer_loop_single_iteration` 传入值（从 1 递增）。
    #[inline]
    pub(crate) fn from_outer_loop_iteration(iteration_count: u32) -> Self {
        if iteration_count <= 1 {
            Self::PlannerRound
        } else {
            Self::ExecutorRound
        }
    }

    /// 与 [`RunLoopTurnState::use_executor_model`] 对齐：`PlannerRound` → `false`，`ExecutorRound` → `true`。
    #[inline]
    pub(crate) fn sets_use_executor_model(self) -> bool {
        matches!(self, Self::ExecutorRound)
    }

    #[inline]
    pub(crate) fn as_trace_str(self) -> &'static str {
        match self {
            Self::PlannerRound => "planner_round",
            Self::ExecutorRound => "executor_round",
        }
    }
}

impl TurnPlannerHints {
    /// 首轮 P 前注入的执行约束临时 system（消费后即清空）。
    pub(crate) fn take_execution_constraint_hint(&mut self) -> Option<String> {
        self.execution_constraint_hint.take()
    }
}

/// 会话与编排可变侧：**消息缓冲**、失败时的 **`sub_phase`**、模型覆盖与本步 `executor_kind` 等。
pub(crate) struct RunLoopTurnState<'a> {
    /// 装配入口（`lib` / 测试）写入；业务路径请优先用 [`RunLoopTurnState::messages`] / [`RunLoopTurnState::messages_buffer_mut`]。
    pub(crate) messages_buf: &'a mut Vec<Message>,
    /// 单调递增：任意消息缓冲变异或一次「发往模型前」[`crate::agent::context_window::prepare_messages_for_model`] 完成后 +1（`wrapping`）。
    pub(crate) messages_revision: u64,
    /// **本轮新增段的起点**（视图坐标）。装配时 = `messages_buf.len()`（= 规范历史长度）；
    /// 之后只在[`Self::prepare_turn_messages_for_model`] 里按压缩的**净条数差**平移。
    ///
    /// 存在理由：收尾的 `commit_current_turn_to` / `append_current_turn_to` 需要「本轮新增从哪条起」。
    /// 旧实现用「视图里最后一条真实 user 消息」倒推——续跑等**无新真实用户发言**的回合会退到本会话
    /// 最初那条发言，把整段历史当新增重放（`conv-autonomy-e2e-*` 里同一 tool_call id 重复 4 次）。
    pub(crate) turn_added_start: usize,
    /// 当前编排子阶段（供失败时 SSE `sub_phase` 与日志）；由 `outer_loop` / 分阶段路径在调用模型或执行工具前更新。
    pub sub_phase: AgentTurnSubPhase,
    /// Act 句执行约束与分步子代理约束（见 [`TurnPlannerHints`]）。
    pub(crate) turn_planner_hints: TurnPlannerHints,
    /// `None` 时使用 `cfg.llm_sampling.temperature`。
    pub temperature_override: Option<f32>,
    /// 覆盖本回合的 `model`（`None` 时使用 `cfg.llm.model` / planner_model）
    pub model_override: Option<String>,
    /// 若为 `true`，LLM 调用时使用 `cfg.llm.executor_model` 而非 `cfg.llm.planner_model`。
    pub use_executor_model: bool,
    /// 执行阶段模型覆盖（当 use_executor_model 为 true 时优先于 cfg.llm.executor_model）
    pub executor_model_override: Option<String>,
    /// 当 use_executor_model 为 true 时，优先使用此 api_base。
    pub executor_api_base: Option<String>,
    /// 当 use_executor_model 为 true 时，优先使用此 api_key。
    pub executor_api_key: Option<String>,
    pub seed_override: LlmSeedOverride,
    /// 单轮墙钟与 LLM 调用计数（外循环与分层 Operator 共用）。
    pub turn_budget: Arc<TurnBudgetCounter>,
    /// 本用户回合窗口/注入时间线（SSE 去重 + 落盘）。
    pub(crate) context_timeline: crate::cm_agent::context_timeline::ContextTimelineAcc,
    /// 每次实际发往模型前的派生视图配方；回合成功后作为隐藏旁注持久化。
    pub(crate) model_context_artifacts: Vec<crate::agent::model_context_view::ModelContextArtifact>,
    /// 最近一次主 Agent 模型调用返回的供应商 usage（摘要等旁路调用不写入）。
    pub(crate) provider_usage: Arc<std::sync::Mutex<Option<crate::cm_types::Usage>>>,
    /// 本回合因**预算耗尽**而中止时的原因（`#1455` B 步引入、C 步消费）。
    ///
    /// `None` = 正常结束或其它失败。用 `Arc<Mutex<_>>` 而非普通字段，是为了让
    /// `check_shared_turn_budget(&RunLoopParams)` 这类**只读签名**也能置位——
    /// 与 [`Self::provider_usage`] 同款，省掉把整条调用链改成 `&mut` 的级联改动。
    ///
    /// **刻意不扩 `RunAgentTurnError`**：续跑触发只读这一个标记，改错误枚举会波及所有 `match` 点。
    pub paused_reason: Arc<std::sync::Mutex<Option<crate::cm_agent::task_state::TaskPauseReason>>>,
    /// `#1455` B 步：注入模型的「上次暂停进度」摘要（回合起算一次，`None` = 不注入）。
    ///
    /// 由 `render_task_brief` 产出；不进历史（落盘前由
    /// `server_injected_user::strip_runtime_refreshed_injections` 统一剥离）。
    pub paused_task_brief: Option<String>,
}

impl<'a> RunLoopTurnState<'a> {
    #[inline]
    fn bump_messages_revision(&mut self) {
        self.messages_revision = self.messages_revision.wrapping_add(1);
    }

    /// 只读：当前消息缓冲（与底层 `Vec` 同源）。
    #[inline]
    pub(crate) fn messages(&self) -> &[Message] {
        self.messages_buf
    }

    /// 工具执行、SSE 分隔线注入等需持有 `&mut Vec<Message>` 的路径。
    ///
    /// 若直接改了 `Vec` 的内容而未经过 [`Self::push_message`] 等自带 bump 的 API，调用方须在返回后自行保证
    /// **`messages_revision`** 与缓存语义一致（通常下一轮 **`prepare_messages_for_model`** 会再递增修订号）。
    #[inline]
    pub(crate) fn messages_buffer_mut(&mut self) -> &mut Vec<Message> {
        self.messages_buf
    }

    /// 只读：当前缓冲代数（与当前缓冲条数无必然相等关系）。
    #[inline]
    pub(crate) fn messages_buffer_revision(&self) -> u64 {
        self.messages_revision
    }

    pub(crate) fn push_message(&mut self, msg: Message) {
        self.messages_buf.push(msg);
        self.bump_messages_revision();
    }

    pub(crate) fn pop_message(&mut self) -> Option<Message> {
        let r = self.messages_buf.pop();
        if r.is_some() {
            self.clamp_turn_added_start();
            self.bump_messages_revision();
        }
        r
    }

    #[cfg(test)]
    pub(crate) fn truncate_messages(&mut self, len: usize) {
        if self.messages_buf.len() != len {
            self.messages_buf.truncate(len);
            self.clamp_turn_added_start();
            self.bump_messages_revision();
        }
    }

    pub(crate) fn retain_messages(&mut self, mut keep: impl FnMut(&Message) -> bool) {
        let before = self.messages_buf.len();
        self.messages_buf.retain(|m| keep(m));
        if self.messages_buf.len() != before {
            self.clamp_turn_added_start();
            self.bump_messages_revision();
        }
    }

    /// 边界不得越过缓冲末尾（尾部删除后）。
    #[inline]
    fn clamp_turn_added_start(&mut self) {
        self.turn_added_start = self.turn_added_start.min(self.messages_buf.len());
    }

    /// 压缩 / 注入改写消息缓冲后按**净条数差**平移本轮新增起点。
    ///
    /// `prepare_messages_for_model`、长期记忆头部注入、`insert_separator…` 的改写都只动「本轮新增段
    /// 之前」的区域（删旧前缀 / 摘要折叠中间 / 头部注入；尾部注入与同名旧条的 `retain` 成对、净 0），
    /// 本轮新增段始终在视图尾部且逐条保留（删组「始终保留最近两组」、摘要按完整交互组边界保留尾部）。
    /// 因此边界随「改写前后净条数差」平移即可——算式与越界守卫见
    /// [`crate::agent::model_context_view::shift_turn_added_start`]（**越界不降到 0**，按「本轮
    /// 无新增」处理，避免把整段历史当新增重放）。
    ///
    /// **例外**：`flush_context_timeline_markers` 会把 marker 从历史里**搬到尾部**（净条数差为 0
    /// 但边界要前移），那一处按「边界之前被删几条」单独处理，不走本函数。
    pub(crate) fn shift_turn_added_start_after_compaction(&mut self, len_before: usize) {
        self.turn_added_start = crate::agent::model_context_view::shift_turn_added_start(
            self.turn_added_start,
            len_before,
            self.messages_buf.len(),
        );
    }

    pub(crate) fn push_assistant_merging_trailing_empty(&mut self, msg: Message) {
        push_assistant_merging_trailing_empty_placeholder(self.messages_buf, msg);
        self.bump_messages_revision();
    }

    pub(crate) fn flush_context_timeline_markers(&mut self) {
        let markers = self.context_timeline.persist_markers();
        if markers.is_empty() {
            return;
        }
        // `strip` 会删掉**全部** marker：位于边界之前（上一回合落盘的历史里）的那几条会让边界之后
        // 的消息整体前移，边界必须跟着前移；边界之后（本回合）的删除不影响边界坐标，`extend` 到尾部
        // 也不影响。这里**不能**套「净条数差」——把 marker 从历史搬到尾部净差是 0，但边界应 −k。
        let boundary = self.turn_added_start.min(self.messages_buf.len());
        let removed_before_boundary = self.messages_buf[..boundary]
            .iter()
            .filter(|m| crate::cm_agent::context_timeline::is_context_window_timeline_marker(m))
            .count();
        crate::cm_agent::context_timeline::strip_context_window_timeline_markers(self.messages_buf);
        self.messages_buf.extend(markers);
        self.turn_added_start = boundary.saturating_sub(removed_before_boundary);
        self.bump_messages_revision();
    }

    /// 本轮 user 后插入 UI 分隔线（若未插入则不变更代数）。
    ///
    /// 分隔线插到**边界之前**（续跑等「最后真实 user 不在尾部」且其后是 assistant 的 seed）会把
    /// 边界之后的消息整体后移一位 → 边界 +1；插到尾部则属于本轮新增，边界不动。
    pub(crate) fn insert_separator_after_last_user_for_turn(&mut self) {
        let Some(idx) = insert_separator_after_last_user_for_turn(self.messages_buf) else {
            return;
        };
        if idx < self.turn_added_start {
            self.turn_added_start += 1;
        }
        self.bump_messages_revision();
    }

    /// 首轮 P 前注入的执行约束临时 system（消费后即清空）。
    pub(crate) fn take_execution_constraint_hint(&mut self) -> Option<String> {
        self.turn_planner_hints.take_execution_constraint_hint()
    }
}

/// Web/CLI 共用：外层循环与分阶段规划注入共用的一套运行期参数。
pub(crate) struct RunLoopParams<'a> {
    pub ctx: RunLoopCtx<'a>,
    pub turn: RunLoopTurnState<'a>,
}

impl RunLoopParams<'_> {
    /// 按 [`OuterLoopPlanCallModelRole`] 更新 `turn.use_executor_model`（供 **`outer_loop`** 每轮 **P** 前调用）。
    #[inline]
    pub(crate) fn apply_outer_loop_plan_call_model_role(
        &mut self,
        role: OuterLoopPlanCallModelRole,
    ) {
        self.turn.use_executor_model = role.sets_use_executor_model();
    }

    /// 供 [`super::plan::PerPlanCallModelParams`]：克隆 executor 端点覆盖（仅当 `use_executor_model` 时非空），避免 `&str` 长时间借用 `turn`。
    #[inline]
    pub(crate) fn plan_call_executor_endpoint_cloned(&self) -> (Option<String>, Option<String>) {
        if self.turn.use_executor_model {
            (
                self.turn.executor_api_base.clone(),
                self.turn.executor_api_key.clone(),
            )
        } else {
            (None, None)
        }
    }

    /// 获取本回合 LLM 调用应使用的 model：
    /// - planner 阶段：`model_override` > `cfg.llm.planner_model` > `cfg.llm.model`
    /// - executor 阶段：`executor_model_override` > `cfg.llm.executor_model` > `cfg.llm.model`
    #[inline]
    pub(crate) fn effective_model(&self) -> Option<&str> {
        if self.turn.use_executor_model {
            self.turn
                .executor_model_override
                .as_deref()
                .or_else(|| self.ctx.core.cfg.llm.executor_model.as_deref())
        } else {
            self.turn
                .model_override
                .as_deref()
                .or_else(|| self.ctx.core.cfg.llm.planner_model.as_deref())
        }
    }

    /// 发往模型前的同步裁剪 / 可选摘要 / changelist 注入；并驱动 **`messages_revision`** 与可选 **`PerCoordinator`** 层缓存失效。
    ///
    /// 将 [`crate::agent::context_window::prepare_messages_for_model`] 与回合缓冲 + **`messages_revision`** 挂钩集中在一处，避免调用点漏传 revision。
    pub(crate) async fn prepare_turn_messages_for_model(
        &mut self,
        tools_defs: &[crate::types::Tool],
        per_coord_layer_cache: Option<&mut crate::agent::per_coord::PerCoordinator>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let model_override = self.effective_model().map(str::to_owned);
        // `#1526` A1b：先绑定，再取 `as_str()`——`level` 是 `PermissionCaps` 上的按值字段。
        let session_permission_level = self.ctx.attach.permission.level;
        let len_before_prepare = self.turn.messages_buf.len();
        let delta = crate::agent::context_window::prepare_messages_for_model(
            self.ctx.core.llm_backend,
            self.ctx.core.client,
            self.ctx.core.api_key,
            self.ctx.core.cfg.as_ref(),
            self.turn.messages_buf,
            crate::agent::context_window::PrepareMessagesForModelHooks {
                tools: tools_defs,
                model_override: model_override.as_deref(),
                workspace_changelist: self
                    .ctx
                    .attach
                    .workspace_changelist
                    .as_ref()
                    .map(|a| a.as_ref()),
                per_coord_layer_cache,
                run_loop_messages_revision: Some(&mut self.turn.messages_revision),
                turn_budget: Some(&self.turn.turn_budget),
                paused_task_brief: self.turn.paused_task_brief.as_deref(),
                workspace_root: Some(self.ctx.core.effective_working_dir),
                session_permission_level: Some(session_permission_level.as_str()),
            },
        )
        .await?;
        // 压缩只改动「本轮新增段之前」的区域：按净条数差平移边界（见字段 `turn_added_start`）。
        self.turn
            .shift_turn_added_start_after_compaction(len_before_prepare);
        let model_call_sequence = self.turn.model_context_artifacts.len().saturating_add(1);
        self.turn.model_context_artifacts.push(
            crate::agent::model_context_view::ModelContextArtifact::capture(
                model_call_sequence,
                0,
                self.turn.messages_buf,
                delta.compaction,
                delta.summary_tail_kept,
            ),
        );
        // 用量取权威形状（#1347 S3a）：`context_trim.detail` 不再自己从报告里逐字段挑，
        // 与 SSE `tiktokenPromptTokens` 走同一个 `TurnInputUsage`（S3b 才会拆口径）。
        let usage = delta.compaction.input_usage();
        let events =
            self.turn
                .context_timeline
                .merge(crate::cm_agent::context_timeline::ContextTimelineSnapshot {
                messages: self.turn.messages_buf,
                pipeline: delta.pipeline,
                summarized: delta.summarized,
                summary_tail_kept: delta.summary_tail_kept,
                compaction: crate::cm_agent::context_timeline::ContextCompactionTimelineSnapshot {
                    // `before` 是压缩前的诊断水位，不在 `TurnInputUsage`（「本回合发了多少」）
                    // 的范围内，所以仍直接取报告。
                    before_tokens: delta.compaction.before.used_input_tokens,
                    after_tokens: usage.estimated_used(),
                    max_input_tokens: usage.budget.map(|budget| budget.max_input_tokens),
                    reserved_output_tokens: usage
                        .budget
                        .map(|budget| budget.reserved_output_tokens),
                    message_tokens: usage.estimated.message_tokens,
                    tool_schema_tokens: usage.estimated.tool_schema_tokens,
                    attachment_tokens: usage.estimated.attachment_tokens,
                    counting_source: usage
                        .estimated
                        .counting_source
                        .map(crate::agent::context_compaction::ContextTokenCountingSource::as_str),
                    token_triggered: delta.compaction.token_triggered,
                    removed_turn_groups: delta.compaction.removed_turn_groups,
                    removed_messages: delta.compaction.removed_messages,
                    compaction_reason: delta.compaction.compaction_reason(),
                },
            });
        crate::agent::agent_turn::turn_loop::context_timeline_sse::emit_context_timeline_sse(
            &self.ctx.io.control,
            &events,
        )
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod turn_planner_hints_tests {
    use super::{OuterLoopPlanCallModelRole, TurnPlannerHints};

    #[test]
    fn take_execution_constraint_hint_drains_once() {
        let mut h = TurnPlannerHints {
            execution_constraint_hint: Some("hint".into()),
            ..Default::default()
        };
        assert_eq!(h.take_execution_constraint_hint().as_deref(), Some("hint"));
        assert!(h.take_execution_constraint_hint().is_none());
    }

    #[test]
    fn outer_loop_plan_role_matches_iteration_and_trace() {
        assert_eq!(
            OuterLoopPlanCallModelRole::from_outer_loop_iteration(1),
            OuterLoopPlanCallModelRole::PlannerRound
        );
        assert!(!OuterLoopPlanCallModelRole::PlannerRound.sets_use_executor_model());
        assert_eq!(
            OuterLoopPlanCallModelRole::PlannerRound.as_trace_str(),
            "planner_round"
        );

        assert_eq!(
            OuterLoopPlanCallModelRole::from_outer_loop_iteration(2),
            OuterLoopPlanCallModelRole::ExecutorRound
        );
        assert!(OuterLoopPlanCallModelRole::ExecutorRound.sets_use_executor_model());
        assert_eq!(
            OuterLoopPlanCallModelRole::ExecutorRound.as_trace_str(),
            "executor_round"
        );
    }

    #[test]
    fn messages_revision_increments_on_buffer_mutations() {
        use crate::agent::agent_turn::errors::AgentTurnSubPhase;
        use crate::types::{LlmSeedOverride, Message};

        let mut storage = vec![Message::user_only("u")];
        let mut turn = super::RunLoopTurnState {
            messages_buf: &mut storage,
            messages_revision: 0,
            turn_added_start: 1,
            sub_phase: AgentTurnSubPhase::Planner,
            turn_planner_hints: TurnPlannerHints::default(),
            temperature_override: None,
            model_override: None,
            use_executor_model: false,
            executor_model_override: None,
            executor_api_base: None,
            executor_api_key: None,
            seed_override: LlmSeedOverride::FromConfig,
            turn_budget: crate::agent::turn_budget::TurnBudgetCounter::new_shared(),
            context_timeline: Default::default(),
            model_context_artifacts: Vec::new(),
            provider_usage: std::sync::Arc::new(std::sync::Mutex::new(None)),
            paused_reason: std::sync::Arc::new(std::sync::Mutex::new(None)),
            paused_task_brief: None,
        };
        assert_eq!(turn.messages_buffer_revision(), 0);
        turn.push_message(Message::assistant_only("a"));
        assert_eq!(turn.messages_buffer_revision(), 1);
        turn.truncate_messages(1);
        assert_eq!(turn.messages_buffer_revision(), 2);
        turn.retain_messages(|_| true);
        assert_eq!(turn.messages_buffer_revision(), 2);
        turn.retain_messages(|m| m.role != "tool");
        assert_eq!(turn.messages_buffer_revision(), 2);
    }
}

#[cfg(test)]
mod turn_added_start_tests {
    use super::*;
    use crate::agent::agent_turn::errors::AgentTurnSubPhase;
    use crate::cm_agent::context_timeline::{
        ContextCompactionTimelineSnapshot, ContextTimelineSnapshot,
    };
    use crate::types::{LlmSeedOverride, Message};

    fn state(buf: &mut Vec<Message>, turn_added_start: usize) -> RunLoopTurnState<'_> {
        RunLoopTurnState {
            messages_buf: buf,
            messages_revision: 0,
            turn_added_start,
            sub_phase: AgentTurnSubPhase::Planner,
            turn_planner_hints: TurnPlannerHints::default(),
            temperature_override: None,
            model_override: None,
            use_executor_model: false,
            executor_model_override: None,
            executor_api_base: None,
            executor_api_key: None,
            seed_override: LlmSeedOverride::FromConfig,
            turn_budget: crate::agent::turn_budget::TurnBudgetCounter::new_shared(),
            context_timeline: Default::default(),
            model_context_artifacts: Vec::new(),
            provider_usage: std::sync::Arc::new(std::sync::Mutex::new(None)),
            paused_reason: std::sync::Arc::new(std::sync::Mutex::new(None)),
            paused_task_brief: None,
        }
    }

    fn timeline_marker_stub() -> Message {
        let mut marker =
            Message::system_only(r#"{"kind":"context_inject","title":"stub","detail":"{}"}"#);
        marker.name = Some("crabmate_timeline".to_string());
        marker
    }

    /// 分隔线插在**边界之前**（续跑 seed：最后真实 user 之后是 assistant）⇒ 边界 +1。
    #[test]
    fn separator_inserted_before_boundary_shifts_turn_added_start() {
        let mut buf = vec![
            Message::system_only("system"),
            Message::user_only("q"),
            Message::assistant_only("a"),
        ];
        let mut turn = state(&mut buf, 3);
        turn.insert_separator_after_last_user_for_turn();
        assert_eq!(turn.messages().len(), 4);
        assert_eq!(turn.turn_added_start, 4, "插在边界之前 ⇒ 边界跟着后移一位");
    }

    /// 分隔线 push 到尾部 ⇒ 属于本轮新增，边界不动（与旧「最后真实 user 之后」语义一致）。
    #[test]
    fn separator_pushed_at_tail_keeps_turn_added_start() {
        let mut buf = vec![Message::system_only("system"), Message::user_only("q")];
        let mut turn = state(&mut buf, 2);
        turn.insert_separator_after_last_user_for_turn();
        assert_eq!(turn.messages().len(), 3);
        assert_eq!(turn.turn_added_start, 2);
    }

    /// flush 会把历史里的 timeline marker strip 掉再把新 marker 追加到尾部：边界之前少了一条，
    /// 边界就要跟着前移——**不能套「净条数差」**（那种搬家的净差是 0，但边界该 −1）。
    #[test]
    fn flush_shifts_turn_added_start_for_markers_removed_from_history() {
        let mut buf = vec![
            Message::system_only("system"),
            Message::user_only("q"),
            timeline_marker_stub(), // 上一回合落盘，位于边界之前
        ];
        let mut turn = state(&mut buf, 3);
        turn.push_message(Message::assistant_only("a")); // 本回合新增（index 3）
        assert_eq!(turn.messages().len(), 4);

        // 造一条待落盘的 marker：snapshot 里带长期记忆注入 ⇒ 有 context_inject 事件。
        let ltm =
            Message::user_server_injection(crate::types::CRABMATE_LONG_TERM_MEMORY_NAME, "mem");
        let _ = turn.context_timeline.merge(ContextTimelineSnapshot {
            messages: std::slice::from_ref(&ltm),
            pipeline: Default::default(),
            summarized: false,
            summary_tail_kept: None,
            compaction: ContextCompactionTimelineSnapshot::default(),
        });

        turn.flush_context_timeline_markers();
        assert_eq!(
            turn.turn_added_start, 2,
            "边界之前被 strip 掉 1 条 marker ⇒ 边界 3 → 2"
        );
        // 本轮新增（assistant）仍在边界之后、没被误判进历史。
        assert_eq!(turn.messages()[2].role, "assistant");
        assert!(turn.messages().iter().any(|m| m.role == "system"
            && crate::cm_agent::context_timeline::is_context_window_timeline_marker(m)));
    }
}
