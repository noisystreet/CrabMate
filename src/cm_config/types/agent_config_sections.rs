//! [`super::AgentConfig`] 的组合式子结构（按运行域分组）。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use crate::cm_config::FinalPlanRequirementMode;
use crate::cm_types::{CeilingSource, PermissionLevel};

use super::{
    AgentRoleCatalog, ChatRateLimitKey, LongTermMemoryVectorBackend, SandboxDockerContainerUser,
    ScheduledAgentTask, SecretString, SyncDefaultToolSandboxMode, WebSearchProvider,
};

/// 会话消息历史相关（上下文裁剪等）；历史文件名 `.crabmate/tui_session.json` 见 `workspace_session`。
#[derive(Debug, Clone)]
pub struct SessionUiConfig {
    pub max_message_history: usize,
}

/// `run_command` 与工作目录。
#[derive(Debug, Clone)]
pub struct CommandExecConfig {
    pub command_timeout_secs: u64,
    pub command_max_output_len: usize,
    pub allowed_commands: Arc<[String]>,
    pub run_command_working_dir: String,
    /// 为 `true` 时，argv 含工作区外绝对路径 / `..` 可经人工审批后执行；默认 `true`。
    pub allow_external_path_with_approval: bool,
}

#[derive(Debug, Clone)]
pub struct WebSearchConfigSection {
    pub web_search_provider: WebSearchProvider,
    pub web_search_api_key: SecretString,
    pub web_search_timeout_secs: u64,
    pub web_search_max_results: u32,
    /// worbrow 浏览器/静态抓取代理（`http://host:port` 或 `https://host:port`；空 = 直连/系统代理）。
    /// 仅对 `web_search_provider = worbrow` 生效；不接受 `socks5://` 与凭据。
    pub web_search_proxy: String,
}

#[derive(Debug, Clone)]
pub struct HttpFetchConfigSection {
    /// 允许的 URL 前缀；条目 `"*"` 表示任意 http/https（嵌入默认）。
    pub http_fetch_allowed_prefixes: Vec<String>,
    pub http_fetch_timeout_secs: u64,
    pub http_fetch_max_response_bytes: usize,
    /// `http_fetch` / `http_request` 请求 `User-Agent`（默认 `crabmate/<版本>`；可设为 curl/浏览器 UA 以应对反爬站点）。
    pub http_fetch_user_agent: String,
}

#[derive(Debug, Clone)]
pub struct PerPlanPolicyConfig {
    pub reflection_default_max_rounds: usize,
    pub final_plan_requirement: FinalPlanRequirementMode,
    pub plan_rewrite_max_attempts: usize,
    pub final_plan_require_strict_workflow_node_coverage: bool,
    pub final_plan_semantic_check_enabled: bool,
    pub final_plan_semantic_check_max_non_readonly_tools: usize,
    pub final_plan_semantic_check_max_tokens: u32,
    /// 完成判定第 ② 层（LLM 语义判定）总开关；**默认开**（#1415），关 = 不产生任何额外 LLM 调用，
    /// 且构建/测试与只读分析一律不再早停（第 ① 层只剩领域检测器能放行）。
    ///
    /// 与 `final_plan_semantic_check_*` **刻意分开**：两者是不同消费者（规划一致性 vs 完成判定），
    /// 共用开关会导致「想开一个必须开两个」。见 `docs/design/completion_judge.md` §7。
    pub completion_judge_enabled: bool,
    /// 判定器单次输出上限（钳制 `32..=1024`）。
    pub completion_judge_max_tokens: u32,
    /// 判定模型覆盖；`None` = 走默认（**不**强制与执行模型分离，见设计 §10）。
    pub completion_judge_model: Option<String>,
    /// 回合起点「本轮是否只读」的**语义判定**开关（#1401 #12）；**默认开**。
    ///
    /// 替代原先 `at_turn_start` 里的 Act 句关键词启发式（#1401 #12）：
    /// 一次极短无工具调用判定「用户是否要求本轮只读」，失败 fail-open（不挂约束）。
    /// 与 `completion_judge_*` 刻意分开：两者是不同消费者（回合约束 vs 完成判定）。
    pub turn_execution_constraint_judge_enabled: bool,
}

/// 子 Agent 委托（#839 P1）。见 `docs/design/subagent_delegation.md`。
///
/// **刻意不含 `max_tool_calls` 与 `allowed_tools`**：
/// - 前者施加不了——`TurnBudgetCounter` 只有 LLM 次数 / Token / 墙钟三个维度，
///   工具账本是进程级累计；配一个不生效的上限只会误导。
/// - 后者首版恒按 `is_readonly_tool` 派生全集，等 P2 再做「收窄」的配置化。
#[derive(Debug, Clone)]
pub struct SubagentConfig {
    /// 总开关，**默认开**。关闭时 `delegate_task` 不注入给模型（不是「注入后拒绝」）。
    pub enabled: bool,
    /// 递归深度上限。**当前只接受 `1`**（禁止嵌套）。
    ///
    /// 首版派生子任务时显式排除 `delegate_task`（防自递归），嵌套不可能发生。
    /// 配 `> 1` 由 `finalize::checks::validate_subagent_depth` 在加载期拒绝——
    /// 留着「配了不生效」比报错更糟：用户会以为已开启嵌套。
    pub max_depth: u8,
    /// 子回合 LLM 调用次数上限。
    pub max_llm_calls: u32,
    /// 子回合墙钟上限（秒）。
    pub max_wall_secs: u64,
    /// 回传正文长度上限（字符）；`0` = 不截断。
    pub max_report_chars: usize,
}

/// L2 跨回合任务状态（`#1386` S2 / `#1455` A 步）。见
/// `docs/design/agent_autonomy_enhancement.md` §4 L2。
///
/// **A 步只落盘，不续跑**：开启后仅在「本回合因预算耗尽而中止」时把进度写成
/// `<工作区>/.crabmate/tasks/<conversation>.json`。没有任何代码据此发起新回合，
/// 因此本组开关**不会**带来额外 LLM 调用或自主操作面——那属 C 步（续跑）。
///
/// 默认 `enabled = false`：关闭时调用点在进入落盘模块之前就返回，**零 IO、零行为变化**。
#[derive(Debug, Clone)]
pub struct AutonomyConfig {
    /// 总开关。
    pub enabled: bool,
    /// `.crabmate/tasks/` 保留文件数上限；`0` = 不按数量清理。
    ///
    /// 由于文件名由 `conversation_id` 派生（同一会话覆盖同一文件），正常情况下
    /// 文件数等于「有未完成任务的会话数」，不会随回合数增长；本上限防的是会话 id
    /// 高度分散的部署（例如每次请求都新建会话）。
    pub max_tasks: usize,
    /// 任务状态文件存活秒数；`0` = 不按时间清理，`> 0` 时每次落盘顺带清理过期文件。
    pub task_ttl_secs: u64,
    /// 跨回合累计 LLM 调用上限（**软闸**，`0` = 不限制）。B 步（`#1455`）。
    ///
    /// 软闸的理由：真源是 `.crabmate/tasks/<scope>.json`，属可损坏/可手删文件；
    /// 由它驱动的限制只能是软的（删文件即清零）。硬闸见 C 步的 `max_autonomous_turns`。
    pub max_cumulative_llm_calls: u32,
    /// 跨回合累计 Token 上限（软闸，`0` = 不限制）。
    pub max_cumulative_tokens: usize,
    /// 跨回合累计墙钟秒数上限（软闸，`0` = 不限制；**不含**暂停等待时间）。
    pub max_cumulative_secs: u64,
    /// `#1455` C 步：**自动续跑开关**（默认 `false`）。
    ///
    /// 与 `enabled` 分层是刻意的：`enabled` 只管「落盘 + 注入 + 累计」（只读投影）；
    /// `auto_resume` 管「失败后自己再起一个回合」（会烧钱、会动文件）。两者同时生效后
    /// 一旦出问题无法二分定位，所以必须是两个开关。
    pub auto_resume: bool,
    /// 单会话自动续跑轮数上限（**硬闸**，`0` = 不限制）。
    ///
    /// 真源必须是**进程内计数**，不能读状态文件——否则「删掉 `.crabmate/tasks/*.json`
    /// 就能无限续跑」。闸门强度不能超过其真源的可靠性。
    pub max_autonomous_turns: u32,
    /// 遇「待审批」暂停时是否停止自动续跑（默认 **`true`**）。
    pub stop_on_approval_required: bool,
}

#[derive(Debug, Clone)]
pub struct RolesPromptsConfig {
    pub system_prompt: String,
    pub default_agent_role_id: Option<String>,
    pub agent_roles: AgentRoleCatalog,
    /// 是否为默认全局会话与角色叠加编程工作台层（`coding_workbench_increment`）。
    pub coding_workbench_enabled: bool,
    /// 编程层 Markdown 路径（与 `system_prompt_file` 相同解析规则）；`finalize` 读盘。
    pub coding_workbench_increment_file: String,
    /// 未指定请求/会话 `session_mode` 时的默认工作模式（ask / plan / act）。
    pub default_session_mode: crate::cm_types::SessionMode,
}

#[derive(Debug, Clone)]
pub struct AgentsMdConfigSection {
    /// 是否把会话工作区根 `AGENTS.md` 追加到首条 `system`（L3 之后）。
    pub agents_md_enabled: bool,
    /// 追加正文的字符上限；`0` 关闭。
    pub agents_md_max_chars: usize,
}

#[derive(Debug, Clone)]
pub struct SkillsConfigSection {
    pub skills_enabled: bool,
    /// 工作区层（相对路径相对工作区根；默认同 `.crabmate/skills`）。
    pub skills_dir: String,
    /// 用户级层（跨工作区）。空串表示关闭；默认约定路径见 finalize。
    pub skills_user_dir: String,
    /// 系统级层（如 `/etc/crabmate/skills`）。空串表示关闭；默认约定路径见 finalize。
    pub skills_system_dir: String,
    pub skills_max_chars: usize,
}

#[derive(Debug, Clone)]
pub struct ToolTranscriptConfig {
    pub tool_message_max_chars: usize,
    pub sse_tool_call_include_arguments: bool,
}

#[derive(Debug, Clone)]
pub struct AgentThinkingTraceConfig {
    pub agent_thinking_trace_enabled: bool,
}

#[derive(Debug, Clone)]
pub struct AgentToolStatsConfig {
    pub agent_tool_stats_enabled: bool,
    pub agent_tool_stats_window_events: usize,
    pub agent_tool_stats_min_samples: usize,
    pub agent_tool_stats_max_chars: usize,
    pub agent_tool_stats_warn_below_success_ratio: f64,
}

#[derive(Debug, Clone)]
pub struct ThinkingEchoConfig {
    pub thinking_avoid_echo_system_prompt: bool,
    pub thinking_avoid_echo_appendix: String,
}

#[derive(Debug, Clone)]
pub struct ContextPipelineConfig {
    pub context_char_budget: usize,
    pub context_min_messages_after_system: usize,
    pub context_token_trigger_percent: u32,
    pub context_token_target_percent: u32,
    pub context_token_safety_margin_tokens: u32,
    pub context_summary_trigger_chars: usize,
    pub context_summary_tail_messages: usize,
    pub context_summary_max_tokens: u32,
    pub context_summary_transcript_max_chars: usize,
    /// 旁路 `/btw` 是否允许触发 LLM 摘要；默认 `false`（btw 只做同步裁剪 + token 预算压缩，不额外调用模型）。
    pub context_btw_summary_enabled: bool,
    /// 已解析的上下文 LLM 摘要 system（读盘 + 嵌入回退）。
    pub context_summary_system: String,
    /// 已解析的摘要 user 模板；占位符 `{max_tokens}`（或别名 `{max_chars}`）与 `{transcript}`。
    pub context_summary_user_template: String,
}

#[derive(Debug, Clone)]
pub struct WorkspaceRootsConfig {
    pub workspace_allowed_roots: Vec<PathBuf>,
    /// 非空时启用 Web「项目池」：浏览器可用项目名切换/新建子目录，无需手输绝对路径。
    /// 配置时 finalize 要求非空 `workspace_allowed_roots`，且池根落在白名单内、非敏感前缀。
    pub web_workspace_pool: Option<PathBuf>,
}

/// 工具权限等级（L0–L4）与其六轴投影的配置来源。
///
/// 设计见 `docs/design/permission_levels.md`。S1 只落地**类型与配置**：各执行点尚未消费
/// `caps`，故不设任何新键时每次调用的行为与改造前逐字一致（§5.2 等价性核对）。
#[derive(Debug, Clone)]
pub struct PermissionConfig {
    /// 会话默认等级（`permission_level`）；可被 `/chat` 请求与会话持久化覆盖，但只能降。
    pub permission_level: PermissionLevel,
    /// 服务端**显式**上限（`permission_level_max`）；`None` = 按部署形态推导（§5.1）。
    pub permission_level_max: Option<PermissionLevel>,
    /// 启动期冻结的**生效**上限（非 TOML）；热重载只降不升（§9.1）。
    ///
    /// 各执行点只读本字段（经 [`Self::effective_ceiling`]），不读 `permission_level_max`
    /// ——后者仅是启动期冻结的输入。
    pub permission_level_max_effective: PermissionLevel,
    /// 生效上限的来源（`config` / `derived_loopback` / `derived_non_loopback`）。
    pub permission_level_max_source: CeilingSource,
    /// L0 下允许的零副作用控制面工具（如澄清问卷）；仅 `chat` 级生效。
    pub permission_chat_control_tools: Vec<String>,
    /// L1 的只读**正列表**；`None` = 由 `builtin_write_effect_tools()` 的补集推导（S2 消费）。
    ///
    /// 显式写出即覆盖推导。**不受** `tool_registry_write_effect_tools` 影响——后者是并行只读批的
    /// 性能开关（整体替换式），不能当安全边界（设计 §4.2 / §7.2）。
    pub permission_read_tools: Option<Vec<String>>,
    /// 仅 L4 生效的**可选**敏感前缀加固（默认空 = 不设黑名单，§8.3）。
    pub permission_deny_system_paths: Vec<String>,
    /// 非 loopback 绑定下显式允许把上限提到 `unrestricted`（否则启动失败，§9 MB-3）。
    pub allow_unrestricted_permission_for_non_loopback: bool,
}

impl PermissionConfig {
    /// 生效上限（启动期冻结值）。等级解析链（§6.1）与观测出口都只读它。
    #[must_use]
    pub fn effective_ceiling(&self) -> PermissionLevel {
        self.permission_level_max_effective
    }
}

#[derive(Debug, Clone)]
pub struct WebApiConfig {
    pub web_api_bearer_token: SecretString,
    pub web_api_require_bearer: bool,
    /// 非空时 `serve` 挂载 CORS 白名单（精确 Origin）；空则不挂层。
    /// 未配置时 finalize 注入官方壳默认 Origin；显式空列表可关闭。启动时装配，改后须重启。
    pub web_cors_allowed_origins: Vec<String>,
    pub web_audit_log_write_tools: bool,
    pub web_audit_trust_x_forwarded_for: bool,
    pub allow_insecure_no_auth_for_non_loopback: bool,
    pub health_llm_models_probe: bool,
    pub health_llm_models_probe_cache_secs: u64,
    /// `/chat`、`/chat/stream` 进程内限流：每分钟补充的令牌数；`0` = 关闭（默认）。
    pub web_chat_rate_limit_per_minute: u32,
    /// 令牌桶容量（允许的瞬时突发）；`0` = 同 `web_chat_rate_limit_per_minute`。
    pub web_chat_rate_limit_burst: u32,
    /// 计数身份：`ip`（默认）或 `bearer`（共享密钥指纹，未携带时回落 IP）。
    pub web_chat_rate_limit_key: ChatRateLimitKey,
}

#[derive(Debug, Clone)]
pub struct ChatQueuesCacheConfig {
    pub chat_queue_max_concurrent: usize,
    pub chat_queue_max_pending: usize,
    pub parallel_readonly_tools_max: usize,
    pub read_file_turn_cache_max_entries: usize,
    /// 进程内只读类 **`run_command`** 缓存 TTL（秒）；**`0`** 关闭。
    pub readonly_tool_ttl_cache_secs: u64,
    /// 上述缓存的最大条目数（跨工作区合计）。
    pub readonly_tool_ttl_cache_max_entries: usize,
    pub test_result_cache_enabled: bool,
    pub test_result_cache_max_entries: usize,
}

#[derive(Debug, Clone)]
pub struct SessionWorkspaceChangelistConfig {
    pub session_workspace_changelist_enabled: bool,
    pub session_workspace_changelist_max_chars: usize,
}

#[derive(Debug, Clone)]
pub struct SyncToolSandboxConfig {
    pub sync_default_tool_sandbox_mode: SyncDefaultToolSandboxMode,
    pub sync_default_tool_sandbox_docker_image: String,
    pub sync_default_tool_sandbox_docker_network: String,
    pub sync_default_tool_sandbox_docker_timeout_secs: u64,
    pub sync_default_tool_sandbox_docker_user: SandboxDockerContainerUser,
}

#[derive(Debug, Clone)]
pub struct ConversationPersistenceConfig {
    pub conversation_store_sqlite_path: String,
    /// 会话保留 TTL（秒）；**`0` = 不过期**。默认 `86400`（24h）。
    pub conversation_store_ttl_secs: u64,
    /// 会话条数上限；**`0` = 不限**。默认 `512`。
    pub conversation_store_max_entries: usize,
    /// 单会话归档行数上限；**`0` = 不限**。默认 `256`（见设计文档 §3.8 / §4.2）。
    pub context_archive_max_rows_per_conversation: usize,
    /// 归档正文 codec 选择阈值（字节）：不足该值用 `identity`，否则 `gzip`。默认 `4096`（见设计文档 §3.8）。
    pub context_archive_codec_min_bytes: usize,
    pub scheduled_agent_tasks: Vec<ScheduledAgentTask>,
}

#[derive(Debug, Clone)]
pub struct ContextBootstrapInjectConfig {
    pub agent_memory_file_enabled: bool,
    pub agent_memory_file: String,
    pub agent_memory_file_max_chars: usize,
    pub living_docs_inject_enabled: bool,
    pub living_docs_relative_dir: String,
    pub living_docs_inject_max_chars: usize,
    pub living_docs_file_max_each_chars: usize,
    pub project_profile_inject_enabled: bool,
    pub project_profile_inject_max_chars: usize,
    pub project_dependency_brief_inject_enabled: bool,
    pub project_dependency_brief_inject_max_chars: usize,
    /// 注入运行时环境快照（OS/arch、工作区根、cwd、允许根数、工具链版本、权限等级）——`#1526`。
    /// 注入点在 `prepare` 阶段，正文**内容变化时**才重建（A1a 首轮注入已废弃）。
    pub runtime_env_snapshot_enabled: bool,
    /// 快照正文上限（`0` = 关闭；与 `_enabled` 构成双闸，同其它注入项）。
    pub runtime_env_snapshot_max_chars: usize,
    /// 外部命令探测结果（`rustc -V` 等）的进程内缓存 TTL；`0` = 不缓存（每次重探）。
    pub runtime_env_snapshot_probe_cache_ttl_secs: u64,
}

#[derive(Debug, Clone)]
pub struct ToolCallExplainConfig {
    pub tool_call_explain_enabled: bool,
    pub tool_call_explain_min_chars: usize,
    pub tool_call_explain_max_chars: usize,
}

#[derive(Debug, Clone)]
pub struct LongTermMemoryConfig {
    pub long_term_memory_enabled: bool,
    pub long_term_memory_vector_backend: LongTermMemoryVectorBackend,
    pub long_term_memory_max_entries: usize,
    pub long_term_memory_inject_max_chars: usize,
    pub long_term_memory_store_sqlite_path: String,
    pub long_term_memory_top_k: usize,
    pub long_term_memory_max_chars_per_chunk: usize,
    pub long_term_memory_min_chars_to_index: usize,
    pub long_term_memory_async_index: bool,
    pub long_term_memory_auto_index_turns: bool,
    /// 回合结束后若检测到构建/验证类工具「先失败后成功」，自动写入提炼经验。
    pub long_term_memory_auto_summarize_experience: bool,
    /// 注入前召回时优先 `summarize_experience` / 自动沉淀等经验条，并做标签与关键词加分。
    pub long_term_memory_prioritize_experience_recall: bool,
    pub long_term_memory_default_ttl_secs: u64,
}

#[derive(Debug, Clone)]
pub struct McpClientConfig {
    pub mcp_enabled: bool,
    pub mcp_tool_timeout_secs: u64,
}

#[derive(Debug, Clone)]
pub struct CodebaseSemanticConfig {
    pub codebase_semantic_search_enabled: bool,
    pub codebase_semantic_invalidate_on_workspace_change: bool,
    pub codebase_semantic_index_sqlite_path: String,
    pub codebase_semantic_max_file_bytes: usize,
    pub codebase_semantic_chunk_max_chars: usize,
    pub codebase_semantic_top_k: usize,
    pub codebase_semantic_query_max_chunks: usize,
    pub codebase_semantic_rebuild_max_files: usize,
    pub codebase_semantic_rebuild_incremental: bool,
    pub codebase_semantic_hybrid_alpha: f32,
    pub codebase_semantic_fts_top_n: usize,
    pub codebase_semantic_hybrid_semantic_pool: usize,
}

#[derive(Debug, Clone)]
pub struct ToolRegistryPolicyConfig {
    pub tool_registry_http_fetch_wall_timeout_secs: Option<u64>,
    pub tool_registry_http_request_wall_timeout_secs: Option<u64>,
    pub tool_registry_parallel_wall_timeout_secs: Arc<HashMap<String, u64>>,
    pub tool_registry_parallel_sync_denied_tools: Option<Arc<HashSet<String>>>,
    pub tool_registry_parallel_sync_denied_prefixes: Option<Arc<[String]>>,
    pub tool_registry_sync_default_inline_tools: Option<Arc<HashSet<String>>>,
    pub tool_registry_write_effect_tools: Option<Arc<HashSet<String>>>,
    pub tool_registry_sub_agent_patch_write_extra_tools: Option<Arc<HashSet<String>>>,
    pub tool_registry_sub_agent_test_runner_extra_tools: Option<Arc<HashSet<String>>>,
    pub tool_registry_sub_agent_review_readonly_deny_tools: Option<Arc<HashSet<String>>>,
    /// 后台工具任务总开关（`background_job_async_tools` 白名单内工具的 `async=true`）；默认 `true`。
    pub tool_registry_background_jobs_enabled: bool,
    /// 允许 `async=true` 的工具名白名单；默认 `{"run_command"}`（空集合 = 全部禁用）。与总开关正交。
    pub tool_registry_background_job_async_tools: Arc<HashSet<String>>,
    /// 后台任务同时运行上限；超出进入 `queued`（FIFO）。默认 `4`。
    pub tool_registry_background_job_max_concurrent: u64,
    /// 后台任务排队上限；超限拒绝创建。默认 `32`。
    pub tool_registry_background_job_max_queued: u64,
    /// 后台任务自**创建**起算的保留时长（秒）。默认 `86400`。
    pub tool_registry_background_job_ttl_secs: u64,
    /// 后台任务终态后再保留的宽限（秒），避免"刚完成即被清"。默认 `300`。
    pub tool_registry_background_job_result_grace_secs: u64,
    /// 后台任务注册表条目上限；**仅淘汰终态**条目。默认 `128`。
    pub tool_registry_background_job_max_entries: u64,
    /// 每 job 环形输出缓冲字节上限（超限丢最旧；终态裁剪为各流尾部 ≤ `command_max_output_len`）。
    /// 默认 `262144`（256 KiB），范围 4096–16777216。契约 `docs/design/background_tool_jobs_output_streaming_contract.md` §4。
    pub tool_registry_background_job_output_buffer_bytes: u64,
    /// 工具失败透明重试总开关；默认 `false`（仅瞬时失败且只读/免审批工具）。
    pub tool_registry_tool_retry_enabled: bool,
    /// 含首次的总尝试次数上限；默认 `2`（`1`=不重试）。
    pub tool_registry_tool_retry_max_attempts: u64,
    /// 基础退避毫秒；默认 `250`，第 n 次 = min(backoff * 2^(n-1), 5000)。
    pub tool_registry_tool_retry_backoff_ms: u64,
    /// 允许自动重试的错误码集合；默认 `timeout` / `http_timeout` / `rate_limited` / `http_network_error`。
    pub tool_registry_tool_retry_error_codes: Arc<HashSet<String>>,
    /// 额外排除的工具名（精确匹配；默认已按只读/免审批门排除写类与交互审批类）。
    pub tool_registry_tool_retry_denied_tools: Arc<HashSet<String>>,
    /// 工具**启停**：禁止在场的工具名（精确匹配）；`None` = 全部启用。
    /// 生效落点为 `prepare_tools_for_turn` 末步；可由 `tool_overrides.json` 覆写。
    pub tool_registry_disabled_tools: Option<Arc<HashSet<String>>>,
    /// 工具**启停**：禁止在场的工具名前缀（通配）；`None`/空 = 无前缀禁用。
    pub tool_registry_disabled_tool_prefixes: Option<Arc<[String]>>,
}

#[derive(Debug, Clone)]
pub struct TurnBudgetConfig {
    pub max_turn_duration_seconds: u64,
    /// 单轮累计 Token 粗估上限（tiktoken 对齐）；`0` 表示不限制。
    pub max_turn_tokens: usize,
    /// 单轮 LLM 调用次数上限；`0` 表示使用编排层默认（当前 500）。
    pub max_llm_calls_per_turn: u32,
    /// 预算接近上限时启用降级策略（跳过分层非关键验收与 Manager 反思 LLM）；默认关闭。
    pub budget_degradation_enabled: bool,
    /// 触发降级的使用比例阈值（50–99）；与 LLM 次数 / Token 粗估取较高者。
    pub budget_degradation_threshold_percent: u8,
}
