use std::collections::BTreeSet;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Default, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ConfigFile {
    pub(super) agent: Option<AgentSection>,
    /// 与 `config/agent_roles.toml` 同形：顶层 `[[agent_roles]]` 表数组
    #[serde(default)]
    pub(super) agent_roles: Vec<AgentRoleRow>,
    /// `serve` 定时对话：`[[scheduled_agent_task]]`（见 `docs/配置说明.md`）
    #[serde(default)]
    pub(super) scheduled_agent_task: Vec<ScheduledAgentTaskRow>,
    /// 可选 `[tool_registry]`：工具分发超时、并行策略等（见 `config/tools.toml`）
    #[serde(default)]
    pub(super) tool_registry: Option<ToolRegistrySection>,
}

/// `[[scheduled_agent_task]]` 单行（用户 `config.toml` 顶层表数组）
#[derive(Debug, Deserialize, Default, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct ScheduledAgentTaskRow {
    /// 任务标识（日志与固定会话 `conversation_id` 派生用）
    pub(super) id: String,
    /// Cron 表达式：`tokio-cron-scheduler` / **croner** 六段（秒 分 时 日 月 星期），UTC
    pub(super) schedule: String,
    /// 每轮注入的用户消息正文（等同 `POST /chat` 的 `message`）
    pub(super) message: String,
    #[serde(default = "scheduled_agent_task_enabled_default")]
    pub(super) enabled: bool,
    /// 非空则固定写入该 `conversation_id`（须合法 Client id）
    pub(super) conversation_id: Option<String>,
    /// 为 true 且未配置 `conversation_id` 时每次触发新建会话
    #[serde(default)]
    pub(super) new_conversation: bool,
    pub(super) agent_role: Option<String>,
}

fn scheduled_agent_task_enabled_default() -> bool {
    true
}

/// `config/tools.toml` / 用户 `config.toml` 中 **`[tool_registry]`** 段（与 `[agent]` 并列）。
#[derive(Debug, Deserialize, Clone, Default, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ToolRegistrySection {
    /// `http_fetch` / `http_request` 在 **`spawn_blocking` 外圈** `tokio::time::timeout` 上限（秒）；省略则 `max(command_timeout_secs, http_fetch_timeout_secs)`。
    #[serde(default)]
    pub(super) http_fetch_wall_timeout_secs: Option<u64>,
    #[serde(default)]
    pub(super) http_request_wall_timeout_secs: Option<u64>,
    /// 按执行类覆盖 **并行只读批 / SyncDefault spawn** 墙上时钟（秒）。键与 `ToolExecutionClass` 蛇形一致，如 `http_fetch_spawn_timeout`、`blocking_sync`。
    #[serde(default)]
    pub(super) parallel_wall_timeout_secs: HashMap<String, u64>,
    /// 禁止与其它只读工具同批并行的工具名（精确匹配）；省略则用内建默认表。
    pub(super) parallel_sync_denied_tools: Option<Vec<String>>,
    /// 禁止并行批的工具名前缀；省略则用内建默认前缀规则。
    pub(super) parallel_sync_denied_prefixes: Option<Vec<String>>,
    /// 在当前 async 任务上**内联**执行的 SyncDefault 工具名（跳过 `spawn_blocking`）；省略则为空集。
    pub(super) sync_default_inline_tools: Option<Vec<String>>,
    /// 视为「有写副作用」的工具名（`is_readonly_tool` 为假）；省略则用内建默认表。
    pub(super) write_effect_tools: Option<Vec<String>>,
    /// 分阶段 `executor_kind: patch_write` 在默认补丁名之外额外允许的写类工具名。
    #[serde(default)]
    pub(super) sub_agent_patch_write_extra_tools: Option<Vec<String>>,
    /// 分阶段 `executor_kind: test_runner` 在默认测试运行器与 `run_command` 之外额外允许的工具名。
    #[serde(default)]
    pub(super) sub_agent_test_runner_extra_tools: Option<Vec<String>>,
    /// 分阶段 `executor_kind: review_readonly` 下显式禁止的工具名（精确匹配，优先于只读判定）。
    #[serde(default)]
    pub(super) sub_agent_review_readonly_deny_tools: Option<Vec<String>>,
    /// 后台工具任务总开关（`background_job_async_tools` 白名单内工具的 `async=true`）；默认 `true`。
    /// 契约见 `docs/design/background_tool_jobs_contract.md`。
    #[serde(default)]
    pub(super) background_jobs_enabled: Option<bool>,
    /// 允许 `async=true` 的工具名白名单（默认仅 `run_command`；空数组 = 全部禁用）。
    /// 与总开关正交：总开关为 `false` 时本项不生效。
    #[serde(default)]
    pub(super) background_job_async_tools: Option<Vec<String>>,
    /// 后台任务同时运行上限；超出进入 `queued`（FIFO）。默认 `4`。
    #[serde(default)]
    pub(super) background_job_max_concurrent: Option<u64>,
    /// 后台任务排队上限；超限拒绝创建。默认 `32`。
    #[serde(default)]
    pub(super) background_job_max_queued: Option<u64>,
    /// 后台任务自**创建**起算的保留时长（秒）。默认 `86400`（1 天）。
    #[serde(default)]
    pub(super) background_job_ttl_secs: Option<u64>,
    /// 后台任务终态后再保留的宽限（秒），避免"刚完成即被清"。默认 `300`。
    #[serde(default)]
    pub(super) background_job_result_grace_secs: Option<u64>,
    /// 后台任务注册表条目上限；**仅淘汰终态**条目。默认 `128`。
    #[serde(default)]
    pub(super) background_job_max_entries: Option<u64>,
    /// 每 job 环形输出缓冲字节上限（超限丢最旧；终态裁剪为各流尾部 ≤ `command_max_output_len`）。
    /// 默认 `262144`（256 KiB）。契约见 `docs/design/background_tool_jobs_output_streaming_contract.md` §4。
    #[serde(default)]
    pub(super) background_job_output_buffer_bytes: Option<u64>,
    /// 工具失败透明重试总开关（默认 `false`；仅瞬时失败且只读/免审批工具，见 `tool_retry_policy` 计划）。
    #[serde(default)]
    pub(super) tool_retry_enabled: Option<bool>,
    /// 含首次的总尝试次数上限（默认 `2`；`1`=不重试）。越界由 validate 拒绝。
    #[serde(default)]
    pub(super) tool_retry_max_attempts: Option<u64>,
    /// 基础退避毫秒（默认 `250`；第 n 次 = min(backoff * 2^(n-1), 5000)）。
    #[serde(default)]
    pub(super) tool_retry_backoff_ms: Option<u64>,
    /// 允许自动重试的错误码（默认 `timeout` / `http_timeout` / `rate_limited` / `http_network_error`）；空数组 = 全部禁用。
    #[serde(default)]
    pub(super) tool_retry_error_codes: Option<Vec<String>>,
    /// 额外排除的工具名（精确匹配；默认已按只读/免审批门排除写类与交互审批类工具）。
    #[serde(default)]
    pub(super) tool_retry_denied_tools: Option<Vec<String>>,
    /// 工具**启停**：禁止在场的工具名（精确匹配）；省略 = 不按名单禁用。可被 `tool_overrides.json` 覆写。
    #[serde(default)]
    pub(super) disabled_tools: Option<Vec<String>>,
    /// 工具**启停**：禁止在场的工具名前缀（通配）；省略/空 = 不按前缀禁用。可被 `tool_overrides.json` 覆写。
    #[serde(default)]
    pub(super) disabled_tool_prefixes: Option<Vec<String>>,
}

/// 与 `config/agent_roles.toml` 中 `[[agent_roles]]` 一行对应
#[derive(Debug, Deserialize, Clone, Default, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AgentRoleRow {
    pub(super) id: String,
    pub(super) system_prompt: Option<String>,
    pub(super) system_prompt_file: Option<String>,
    #[serde(default)]
    pub(super) allowed_tools: Option<Vec<String>>,
    /// 为 false 时不叠加编程工作台层；省略时默认 true（仍受全局 `coding_workbench_enabled` 约束）。
    #[serde(default)]
    pub(super) prepend_coding_workbench: Option<bool>,
    /// 角色默认会话模式（`ask` / `plan` / `act`）。
    #[serde(default)]
    pub(super) default_session_mode: Option<String>,
    /// 角色级权限上限（`chat` / `read` / `workspace` / `approved` / `unrestricted`）；省略 = 不额外限制。
    #[serde(default)]
    pub(super) max_permission_level: Option<String>,
}

#[derive(Debug, Deserialize, Default, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AgentSection {
    pub(super) api_base: Option<String>,
    pub(super) model: Option<String>,
    pub(super) planner_model: Option<String>,
    pub(super) executor_model: Option<String>,
    /// `bearer`（默认）| `none`（不向 chat/models 发 Authorization；可不设 API_KEY）
    pub(super) llm_http_auth_mode: Option<String>,
    pub(super) max_message_history: Option<u64>,
    pub(super) command_timeout_secs: Option<u64>,
    pub(super) command_max_output_len: Option<u64>,
    pub(super) allowed_commands: Option<Vec<String>>,
    pub(super) run_command_working_dir: Option<String>,
    /// 为 `true` 时 `run_command`/`terminal_session` 的工作区外路径 / `..` 可人工审批后执行；默认 `true`。
    pub(super) allow_external_path_with_approval: Option<bool>,
    pub(super) max_tokens: Option<u64>,
    /// 模型上下文窗口 token 上限（输入+输出）；用于推导会话裁剪近似字符预算。`CM_LLM_CONTEXT_TOKENS`
    pub(super) llm_context_tokens: Option<u64>,
    pub(super) temperature: Option<f64>,
    pub(super) llm_seed: Option<i64>,
    /// MiniMax 等：`reasoning_split`；`None` 时由 `finalize` 按网关推断默认（MiniMax 为 `true`）。
    pub(super) llm_reasoning_split: Option<bool>,
    /// 智谱 **bigmodel.cn** GLM-5 等：为真时请求体带 **`thinking: { "type": "enabled" }`**（深度思考，见官方文档）。
    pub(super) llm_bigmodel_thinking: Option<bool>,
    /// Moonshot **kimi-k2.5**：为真时请求体带 **`thinking: { "type": "disabled" }`**（文档默认服务端为 enabled，见 Kimi Chat API）。
    pub(super) llm_kimi_thinking_disabled: Option<bool>,
    pub(super) api_timeout_secs: Option<u64>,
    pub(super) api_max_retries: Option<u64>,
    pub(super) api_retry_delay_secs: Option<u64>,
    pub(super) web_search_provider: Option<String>,
    pub(super) web_search_api_key: Option<String>,
    pub(super) web_search_timeout_secs: Option<u64>,
    pub(super) web_search_max_results: Option<u64>,
    pub(super) web_search_proxy: Option<String>,
    pub(super) http_fetch_allowed_prefixes: Option<Vec<String>>,
    pub(super) http_fetch_timeout_secs: Option<u64>,
    pub(super) http_fetch_max_response_bytes: Option<u64>,
    pub(super) http_fetch_user_agent: Option<String>,
    pub(super) reflection_default_max_rounds: Option<u64>,
    /// `never` / `workflow_reflection` / `always`
    pub(super) final_plan_requirement: Option<String>,
    pub(super) plan_rewrite_max_attempts: Option<u64>,
    pub(super) final_plan_require_strict_workflow_node_coverage: Option<bool>,
    pub(super) final_plan_semantic_check_enabled: Option<bool>,
    pub(super) final_plan_semantic_check_max_non_readonly_tools: Option<u64>,
    pub(super) final_plan_semantic_check_max_tokens: Option<u64>,
    pub(super) completion_judge_enabled: Option<bool>,
    pub(super) completion_judge_max_tokens: Option<u64>,
    pub(super) completion_judge_model: Option<String>,
    /// 回合起点「本轮是否只读」的**语义判定**开关（#1401 #12）。默认开：
    /// 它是关键词启发式的替代者，关掉等于不再有任何回合级执行约束。
    pub(super) turn_execution_constraint_judge_enabled: Option<bool>,
    /// 子 Agent 委托（#839 P1）。默认关；关 = `delegate_task` 不注入给模型。
    pub(super) subagent_enabled: Option<bool>,
    /// 递归深度上限；`1` = 子任务不能再派。
    pub(super) subagent_max_depth: Option<u64>,
    pub(super) subagent_max_llm_calls: Option<u64>,
    pub(super) subagent_max_wall_secs: Option<u64>,
    pub(super) subagent_max_report_chars: Option<u64>,
    /// L2 跨回合任务状态（`#1386` S2 / `#1455` A 步）。默认关；开 = 预算耗尽时落盘 `paused`。
    pub(super) autonomy_enabled: Option<bool>,
    /// `.crabmate/tasks/` 保留文件数上限；`0` = 不按数量清理。
    pub(super) autonomy_max_tasks: Option<u64>,
    /// 任务状态文件存活秒数；`0` = 不按时间清理。
    pub(super) autonomy_task_ttl_secs: Option<u64>,
    /// 跨回合累计三项上限（软闸，`0` = 不限制）。B 步（`#1455`）。
    pub(super) autonomy_max_cumulative_llm_calls: Option<u64>,
    pub(super) autonomy_max_cumulative_tokens: Option<u64>,
    pub(super) autonomy_max_cumulative_secs: Option<u64>,
    /// `#1455` C 步：自动续跑开关 / 轮数硬闸 / 遇审批即停。默认 `false` / `0` / `true`。
    pub(super) autonomy_auto_resume: Option<bool>,
    pub(super) autonomy_max_autonomous_turns: Option<u64>,
    pub(super) autonomy_stop_on_approval_required: Option<bool>,
    pub(super) system_prompt: Option<String>,
    pub(super) system_prompt_file: Option<String>,
    /// 未指定 Web/CLI `agent_role` 时使用的默认角色 id（须存在于角色表）
    pub(super) default_agent_role: Option<String>,
    /// 默认全局会话是否叠加 `coding_workbench_increment`；`CM_CODING_WORKBENCH_ENABLED`
    pub(super) coding_workbench_enabled: Option<bool>,
    /// 编程工作台增量 Markdown 路径；`CM_CODING_WORKBENCH_INCREMENT_FILE`
    pub(super) coding_workbench_increment_file: Option<String>,
    /// 默认会话模式 ask / plan / act；`CM_DEFAULT_SESSION_MODE`
    pub(super) default_session_mode: Option<String>,
    pub(super) agents_md_enabled: Option<bool>,
    pub(super) agents_md_max_chars: Option<u64>,
    pub(super) skills_enabled: Option<bool>,
    pub(super) skills_dir: Option<String>,
    pub(super) skills_user_dir: Option<String>,
    pub(super) skills_system_dir: Option<String>,
    pub(super) skills_max_chars: Option<u64>,
    pub(super) tool_message_max_chars: Option<u64>,
    pub(super) sse_tool_call_include_arguments: Option<bool>,
    pub(super) agent_tool_stats_enabled: Option<bool>,
    pub(super) agent_tool_stats_window_events: Option<u64>,
    pub(super) agent_tool_stats_min_samples: Option<u64>,
    pub(super) agent_tool_stats_max_chars: Option<u64>,
    pub(super) agent_tool_stats_warn_below_success_ratio: Option<f64>,
    /// 默认 true：首条 system 末尾附思考纪律附录；`false` 关闭。
    pub(super) thinking_avoid_echo_system_prompt: Option<bool>,
    /// 附录内联正文（在 `finalize` 中：若 `thinking_avoid_echo_appendix_file` 非空则读盘优先，否则用内联）。
    pub(super) thinking_avoid_echo_appendix: Option<String>,
    /// 附录文件路径（与 `system_prompt_file` 相同解析规则）；均未设置时用编译嵌入默认。
    pub(super) thinking_avoid_echo_appendix_file: Option<String>,
    pub(super) context_char_budget: Option<u64>,
    pub(super) context_min_messages_after_system: Option<u64>,
    pub(super) context_token_trigger_percent: Option<u64>,
    pub(super) context_token_target_percent: Option<u64>,
    pub(super) context_token_safety_margin_tokens: Option<u64>,
    pub(super) context_summary_trigger_chars: Option<u64>,
    pub(super) context_summary_tail_messages: Option<u64>,
    pub(super) context_summary_max_tokens: Option<u64>,
    pub(super) context_summary_transcript_max_chars: Option<u64>,
    /// 旁路 `/btw` 是否允许触发 LLM 摘要；默认 `false`。
    pub(super) context_btw_summary_enabled: Option<bool>,
    /// 上下文 LLM 摘要 system 文件（与 `system_prompt_file` 相同路径解析）；省略则用默认路径/嵌入。
    pub(super) context_summary_system_file: Option<String>,
    /// 上下文 LLM 摘要 user 模板文件；占位符 `{max_tokens}`（或 `{max_chars}`）与 `{transcript}`。
    pub(super) context_summary_user_file: Option<String>,
    pub(super) health_llm_models_probe: Option<bool>,
    pub(super) health_llm_models_probe_cache_secs: Option<u64>,
    pub(super) chat_queue_max_concurrent: Option<u64>,
    pub(super) chat_queue_max_pending: Option<u64>,
    /// 单轮并行只读 eligible 工具批时 `spawn_blocking` 最大并发；默认与 `chat_queue_max_concurrent` 相同。
    pub(super) parallel_readonly_tools_max: Option<u64>,
    /// `read_file` 单轮缓存容量；`0` 关闭。
    pub(super) read_file_turn_cache_max_entries: Option<u64>,
    /// 只读类 **`run_command`** 进程内缓存 TTL（秒）；`0` 关闭。
    pub(super) readonly_tool_ttl_cache_secs: Option<u64>,
    pub(super) readonly_tool_ttl_cache_max_entries: Option<u64>,
    pub(super) test_result_cache_enabled: Option<bool>,
    pub(super) test_result_cache_max_entries: Option<u64>,
    pub(super) session_workspace_changelist_enabled: Option<bool>,
    pub(super) session_workspace_changelist_max_chars: Option<u64>,

    /// `none` | `docker`；`CM_SYNC_DEFAULT_TOOL_SANDBOX_MODE`
    pub(super) sync_default_tool_sandbox_mode: Option<String>,
    /// Docker 沙盒镜像。`CM_SYNC_DEFAULT_TOOL_SANDBOX_DOCKER_IMAGE`
    pub(super) sync_default_tool_sandbox_docker_image: Option<String>,
    /// Docker 网络；空=none。`CM_SYNC_DEFAULT_TOOL_SANDBOX_DOCKER_NETWORK`
    pub(super) sync_default_tool_sandbox_docker_network: Option<String>,
    /// `docker run` 超时秒。`CM_SYNC_DEFAULT_TOOL_SANDBOX_DOCKER_TIMEOUT_SECS`
    pub(super) sync_default_tool_sandbox_docker_timeout_secs: Option<u64>,
    /// 容器 `user`：`current`（默认）、`image`、或 `uid[:gid]`。`CM_SYNC_DEFAULT_TOOL_SANDBOX_DOCKER_USER`
    pub(super) sync_default_tool_sandbox_docker_user: Option<String>,
    /// Web 工作区可选根目录；省略或空则仅允许 `run_command_working_dir` 及其子目录
    pub(super) workspace_allowed_roots: Option<Vec<String>>,
    /// Web 项目池根目录；配置后浏览器可用项目名切换/新建子工作区。须同时配置非空 `workspace_allowed_roots`。`CM_WEB_WORKSPACE_POOL`
    pub(super) web_workspace_pool: Option<String>,
    /// 会话默认权限等级：`chat` / `read` / `workspace` / `approved` / `unrestricted`。`CM_PERMISSION_LEVEL`
    pub(super) permission_level: Option<String>,
    /// 服务端硬上限；省略则按部署形态推导（loopback → `unrestricted`，非 loopback → `approved`）。`CM_PERMISSION_LEVEL_MAX`
    pub(super) permission_level_max: Option<String>,
    /// L0 下允许的零副作用控制面工具（如澄清问卷）。`CM_PERMISSION_CHAT_CONTROL_TOOLS`
    pub(super) permission_chat_control_tools: Option<Vec<String>>,
    /// L1 的只读**正列表**；省略 = 由写副作用清单的补集推导。`CM_PERMISSION_READ_TOOLS`
    pub(super) permission_read_tools: Option<Vec<String>>,
    /// 仅 L4 生效的可选敏感前缀加固；默认空 = 不设黑名单。`CM_PERMISSION_DENY_SYSTEM_PATHS`
    pub(super) permission_deny_system_paths: Option<Vec<String>>,
    /// 非 loopback 下显式允许把上限提到 `unrestricted`；否则启动失败。`CM_ALLOW_UNRESTRICTED_PERMISSION_FOR_NON_LOOPBACK`
    pub(super) allow_unrestricted_permission_for_non_loopback: Option<bool>,
    pub(super) web_api_bearer_token: Option<String>,
    /// `CM_WEB_API_REQUIRE_BEARER`；未在 TOML/环境显式设置时，finalize 默认 **false**（允许无密钥启动 `serve`）；显式 **`true`** 时须配非空 `web_api_bearer_token` 后 `serve` 才启动。
    pub(super) web_api_require_bearer: Option<bool>,
    /// 跨 Origin 允许的 Origin 列表。省略时默认含官方壳 Origin（见 `DEFAULT_SHELL_CORS_ORIGINS`）；
    /// 显式空列表关闭 CORS。`CM_WEB_CORS_ALLOWED_ORIGINS`（逗号分隔）可追加或显式清空。
    pub(super) web_cors_allowed_origins: Option<Vec<String>>,
    pub(super) allow_insecure_no_auth_for_non_loopback: Option<bool>,
    /// `CM_WEB_AUDIT_LOG_WRITE_TOOLS`；默认 true：成功执行的写副作用工具记一行结构化审计日志。
    pub(super) web_audit_log_write_tools: Option<bool>,
    /// `CM_WEB_AUDIT_TRUST_X_FORWARDED_FOR`；默认 false：若 true，客户端 IP 优先取 `X-Forwarded-For` 首跳（仅可信反向代理后启用）。
    pub(super) web_audit_trust_x_forwarded_for: Option<bool>,
    /// `CM_WEB_CHAT_RATE_LIMIT_PER_MINUTE`；`0` = 关闭（默认）。
    pub(super) web_chat_rate_limit_per_minute: Option<u64>,
    /// `CM_WEB_CHAT_RATE_LIMIT_BURST`；`0` = 同每分钟值。
    pub(super) web_chat_rate_limit_burst: Option<u64>,
    /// `CM_WEB_CHAT_RATE_LIMIT_KEY`：`ip`（默认）| `bearer`。
    pub(super) web_chat_rate_limit_key: Option<String>,
    pub(super) conversation_store_sqlite_path: Option<String>,
    /// 会话保留 TTL（秒）；`0` = 不过期。默认 `86400`。
    pub(super) conversation_store_ttl_secs: Option<u64>,
    /// 会话条数上限；`0` = 不限。默认 `512`。
    pub(super) conversation_store_max_entries: Option<u64>,
    /// 单会话归档行数上限；`0` = 不限。默认 `256`（见设计文档 §3.8 / §4.2）。
    pub(super) context_archive_max_rows_per_conversation: Option<u64>,
    /// 归档正文 codec 选择阈值（字节）。默认 `4096`（见设计文档 §3.8）。
    pub(super) context_archive_codec_min_bytes: Option<u64>,
    pub(super) agent_memory_file_enabled: Option<bool>,
    pub(super) agent_memory_file: Option<String>,
    pub(super) agent_memory_file_max_chars: Option<u64>,
    pub(super) living_docs_inject_enabled: Option<bool>,
    pub(super) living_docs_relative_dir: Option<String>,
    pub(super) living_docs_inject_max_chars: Option<u64>,
    pub(super) living_docs_file_max_each_chars: Option<u64>,
    pub(super) project_profile_inject_enabled: Option<bool>,
    pub(super) project_profile_inject_max_chars: Option<u64>,
    pub(super) project_dependency_brief_inject_enabled: Option<bool>,
    pub(super) project_dependency_brief_inject_max_chars: Option<u64>,
    /// 运行时环境快照（#1526 A1a）。
    pub(super) runtime_env_snapshot_enabled: Option<bool>,
    pub(super) runtime_env_snapshot_max_chars: Option<u64>,
    pub(super) runtime_env_snapshot_probe_cache_ttl_secs: Option<u64>,
    pub(super) tool_call_explain_enabled: Option<bool>,
    pub(super) tool_call_explain_min_chars: Option<u64>,
    pub(super) tool_call_explain_max_chars: Option<u64>,
    /// `disabled` | `qdrant` | `pgvector`（后两者未接入时 `finalize` 报错）
    pub(super) long_term_memory_vector_backend: Option<String>,
    pub(super) long_term_memory_enabled: Option<bool>,
    pub(super) long_term_memory_max_entries: Option<u64>,
    pub(super) long_term_memory_inject_max_chars: Option<u64>,
    pub(super) long_term_memory_store_sqlite_path: Option<String>,
    pub(super) long_term_memory_top_k: Option<u64>,
    pub(super) long_term_memory_max_chars_per_chunk: Option<u64>,
    pub(super) long_term_memory_min_chars_to_index: Option<u64>,
    pub(super) long_term_memory_async_index: Option<bool>,
    pub(super) long_term_memory_auto_index_turns: Option<bool>,
    pub(super) long_term_memory_auto_summarize_experience: Option<bool>,
    pub(super) long_term_memory_prioritize_experience_recall: Option<bool>,
    pub(super) long_term_memory_default_ttl_secs: Option<u64>,
    pub(super) mcp_enabled: Option<bool>,
    pub(super) mcp_tool_timeout_secs: Option<u64>,
}

/// 配置 TOML 的解析失败。
///
/// `deny_unknown_fields` 拒绝未知键时，`toml::de::Error` 只暴露 `span()`，
/// 拿不到字段名——所以键名由 [`find_unknown_key`] 在 `toml::Value` 上结构化比对得出，
/// 而不是从 serde 的英文文案里抠。
#[derive(Debug)]
pub(super) enum ConfigSourceError {
    /// 某个表里出现了结构体未声明的键。
    ///
    /// `suggestion` 是同表内最近似的已知键，用来给拼写提示（**不**影响接受 / 拒绝判定）。
    ///
    /// `serde_detail` 是 serde 原始文案（含 `expected one of …` 全量候选键列表）：它有一屏长，
    /// 只在 `CM_VERBOSE` 为真时展示（#1637）；默认输出只给最近似候选。
    UnknownKey {
        table: &'static str,
        key: String,
        suggestion: Option<String>,
        serde_detail: String,
    },
    /// 其它 TOML / 类型错误。
    Toml(toml::de::Error),
}

impl ConfigSourceError {
    /// 未知键 `(表名, 键名)`；非未知键错误返回 `None`。
    ///
    /// 生产路径只经 `Display`；本方法给测试（及将来的调用方）一个结构化入口。
    #[cfg(test)]
    pub(super) fn unknown_key(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::UnknownKey { table, key, .. } => Some((table, key.as_str())),
            Self::Toml(_) => None,
        }
    }
}

impl ConfigSourceError {
    /// 人读消息（#1637）。
    ///
    /// `verbose` 为真时才追加 serde 原文——它含 `expected one of …` 的全量候选键表，
    /// 对「拼错一个字母」的用户是整屏噪音；默认只给最近似候选 + 去哪儿看全表。
    ///
    /// 独立成带参数的函数（而不是只靠 `Display`）是为了让用例能在**不改进程环境变量**的前提下
    /// 断言两种形态：edition 2024 的 `std::env::set_var` 是 `unsafe`，本仓不写 `unsafe`。
    fn message(&self, verbose: bool) -> String {
        match self {
            Self::UnknownKey {
                table,
                key,
                suggestion,
                serde_detail,
            } => {
                let mut msg = format!("未知配置键 `{key}`（{table} 段拒绝未知字段）");
                if let Some(hint) = suggestion {
                    msg.push_str(&format!("——你是不是想写 `{hint}`？"));
                }
                if verbose {
                    msg.push_str(&format!("：{serde_detail}"));
                } else {
                    msg.push_str(&format!(
                        "（完整候选键表见 docs/配置说明.md；或设 {ENV_VERBOSE_CONFIG_ERRORS}=1 后重跑）"
                    ));
                }
                msg
            }
            Self::Toml(e) => e.to_string(),
        }
    }
}

impl std::fmt::Display for ConfigSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(verbose_config_errors()))
    }
}

/// 展开「未知配置键」报错里 serde 原文（含全量候选键表）的环境变量开关（#1637）。
pub(crate) const ENV_VERBOSE_CONFIG_ERRORS: &str = "CM_VERBOSE";

/// 是否展开完整候选键表（`CM_VERBOSE=1|true|yes|on`）。
fn verbose_config_errors() -> bool {
    std::env::var(ENV_VERBOSE_CONFIG_ERRORS)
        .ok()
        .and_then(|v| parse_bool_like(&v))
        .unwrap_or(false)
}

/// 最近似键的接受上限（编辑距离）：超过就不猜，避免给出误导性建议。
const NEAREST_KEY_MAX_DISTANCE: usize = 3;

/// `key` 在同表已知键里的最近似候选（编辑距离 ≤ [`NEAREST_KEY_MAX_DISTANCE`]；同分取字典序最小）。
///
/// 只做**提示**：未知键仍然被 `deny_unknown_fields` 拒绝。
fn nearest_known_key(key: &str, known: &BTreeSet<String>) -> Option<String> {
    known
        .iter()
        .map(|cand| (edit_distance(key, cand), cand))
        .filter(|(dist, _)| *dist <= NEAREST_KEY_MAX_DISTANCE)
        .min()
        .map(|(_, cand)| cand.clone())
}

/// Levenshtein 距离（插入 / 删除 / 替换各计 1 步）。
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = Vec::with_capacity(b.len() + 1);
        cur.push(i + 1);
        for (j, cb) in b.iter().enumerate() {
            let replace = prev[j] + usize::from(ca != cb);
            cur.push(replace.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// 某类型接受的键名集合：由**默认值序列化**得到，因此不会与结构体字段漂移。
fn known_keys<T: Default + Serialize>() -> BTreeSet<String> {
    match serde_json::to_value(T::default()) {
        Ok(serde_json::Value::Object(m)) => m.into_iter().map(|(k, _)| k).collect(),
        // 默认值不可序列化时退化为空集：只影响报错里点名的键，不影响接受 / 拒绝判定。
        _ => BTreeSet::new(),
    }
}

/// `config get` 的键空间 = **TOML 表里的键**（`[agent]` / `[tool_registry]` / 顶层 / 两个行类型）。
///
/// 与「未知配置键」报错**同一套表**（#1640）——不另建清单：新增配置键时 serde 表类型跟着长，
/// 这里自动认得。返回该键所属的表名（人读提示用）。
pub(crate) fn classify_known_toml_key(key: &str) -> Option<&'static str> {
    let tables: [(&'static str, BTreeSet<String>); 5] = [
        ("[agent]", known_keys::<AgentSection>()),
        ("[tool_registry]", known_keys::<ToolRegistrySection>()),
        ("顶层", known_keys::<ConfigFile>()),
        ("[[agent_roles]]", known_keys::<AgentRoleRow>()),
        (
            "[[scheduled_agent_task]]",
            known_keys::<ScheduledAgentTaskRow>(),
        ),
    ];
    tables
        .into_iter()
        .find(|(_, known)| known.contains(key))
        .map(|(table, _)| table)
}

/// 最近似已知键（跨全部表；用的就是报错路径那条 [`nearest_known_key`]，不做第二份）。
pub(crate) fn suggest_known_toml_key(key: &str) -> Option<String> {
    let mut known = known_keys::<AgentSection>();
    for extra in [
        known_keys::<ToolRegistrySection>(),
        known_keys::<ConfigFile>(),
        known_keys::<AgentRoleRow>(),
        known_keys::<ScheduledAgentTaskRow>(),
    ] {
        known.extend(extra);
    }
    nearest_known_key(key, &known)
}

fn first_unknown<'a>(
    mut keys: impl Iterator<Item = &'a String>,
    known: &BTreeSet<String>,
) -> Option<String> {
    keys.find(|k| !known.contains(*k)).cloned()
}

/// 表段（`[agent]` / `[tool_registry]`）里的第一个未知键，及其最近似已知键。
fn unknown_in_section(
    root: &toml::map::Map<String, toml::Value>,
    table: &'static str,
    known: &BTreeSet<String>,
) -> Option<(&'static str, String, Option<String>)> {
    let section = root.get(table)?.as_table()?;
    let key = first_unknown(section.keys(), known)?;
    let hint = nearest_known_key(&key, known);
    Some((table, key, hint))
}

/// 表数组（`[[agent_roles]]` / `[[scheduled_agent_task]]`）任一行的第一个未知键，及其最近似已知键。
fn unknown_in_rows(
    root: &toml::map::Map<String, toml::Value>,
    table: &'static str,
    known: &BTreeSet<String>,
) -> Option<(&'static str, String, Option<String>)> {
    for row in root.get(table)?.as_array()? {
        let Some(row) = row.as_table() else {
            continue;
        };
        if let Some(key) = first_unknown(row.keys(), known) {
            let hint = nearest_known_key(&key, known);
            return Some((table, key, hint));
        }
    }
    None
}

/// 在 `toml::Value` 上定位第一个未知键（`(表名, 键名, 最近似已知键)`）。
fn find_unknown_key(s: &str) -> Option<(&'static str, String, Option<String>)> {
    let value: toml::Value = toml::from_str(s).ok()?;
    let root = value.as_table()?;
    let top_known = known_keys::<ConfigFile>();
    if let Some(key) = first_unknown(root.keys(), &top_known) {
        let hint = nearest_known_key(&key, &top_known);
        return Some(("顶层", key, hint));
    }
    unknown_in_section(root, "agent", &known_keys::<AgentSection>())
        .or_else(|| unknown_in_section(root, "tool_registry", &known_keys::<ToolRegistrySection>()))
        .or_else(|| unknown_in_rows(root, "agent_roles", &known_keys::<AgentRoleRow>()))
        .or_else(|| {
            unknown_in_rows(
                root,
                "scheduled_agent_task",
                &known_keys::<ScheduledAgentTaskRow>(),
            )
        })
}

/// 严格解析：serde 拒绝后，若是未知键则换成带键名的 [`ConfigSourceError::UnknownKey`]。
fn parse_strict<T: serde::de::DeserializeOwned + Default + Serialize>(
    s: &str,
) -> Result<T, ConfigSourceError> {
    match toml::from_str::<T>(s) {
        Ok(v) => Ok(v),
        Err(e) => match find_unknown_key(s) {
            // 未知键：类别结构化，但**保留** serde 原文（含候选键列表，仅在 verbose 时展示）。
            Some((table, key, suggestion)) => Err(ConfigSourceError::UnknownKey {
                table,
                key,
                suggestion,
                serde_detail: e.to_string(),
            }),
            None => Err(ConfigSourceError::Toml(e)),
        },
    }
}

/// 读取 [agent] 段，缺失字段保持为 None。
/// TOML 解析失败时返回 `Err`，便于调用方区分「合法 TOML 但无 [agent]」与「格式错误」。
pub(super) fn parse_agent_section(s: &str) -> Result<Option<AgentSection>, ConfigSourceError> {
    Ok(parse_strict::<ConfigFile>(s)?.agent)
}

/// `parse_config_file_roles` 的解析结果：`[agent]`、角色行、`[tool_registry]`、定时任务行。
pub(super) type ParsedConfigFileRoles = (
    Option<AgentSection>,
    Vec<AgentRoleRow>,
    Option<ToolRegistrySection>,
    Vec<ScheduledAgentTaskRow>,
);

/// 解析完整 TOML（`[agent]` + 可选 `[[agent_roles]]` + 可选 `[tool_registry]` + 可选 `[[scheduled_agent_task]]`）；`agent` 缺失时仍返回角色行供合并。
pub(super) fn parse_config_file_roles(s: &str) -> Result<ParsedConfigFileRoles, ConfigSourceError> {
    let f = parse_strict::<ConfigFile>(s)?;
    Ok((
        f.agent,
        f.agent_roles,
        f.tool_registry,
        f.scheduled_agent_task,
    ))
}

/// 解析 **`config/tools.toml`** 形文件（`[agent]` + 可选 `[tool_registry]`，无 `agent_roles`）。
pub(super) fn parse_tools_config_bundle(
    s: &str,
) -> Result<(Option<AgentSection>, Option<ToolRegistrySection>), ConfigSourceError> {
    let f = parse_strict::<ConfigFile>(s)?;
    Ok((f.agent, f.tool_registry))
}

pub(crate) fn parse_bool_like(s: &str) -> Option<bool> {
    let v = s.trim().to_ascii_lowercase();
    if matches!(v.as_str(), "1" | "true" | "yes" | "on") {
        Some(true)
    } else if matches!(v.as_str(), "0" | "false" | "no" | "off") {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_toml_with_agent_section() {
        let toml = r#"
[agent]
api_base = "https://api.example.com"
model = "deepseek-chat"
"#;
        let result = parse_agent_section(toml).expect("should parse valid TOML");
        let agent = result.expect("should have [agent]");
        assert_eq!(agent.api_base.as_deref(), Some("https://api.example.com"));
        assert_eq!(agent.model.as_deref(), Some("deepseek-chat"));
    }

    #[test]
    fn parse_valid_toml_without_agent_section() {
        // 顶层仅允许 `agent` / `agent_roles` / `tool_registry`；注释与空文档合法且无 `[agent]`。
        let toml = "# no tables\n";
        let result = parse_agent_section(toml).expect("should parse valid TOML");
        assert!(result.is_none(), "no [agent] section should yield None");
    }

    #[test]
    fn parse_rejects_unknown_top_level_table() {
        let toml = r#"
[other]
key = "value"
"#;
        let err = parse_agent_section(toml).expect_err("unknown top-level table should fail");
        assert_eq!(err.unknown_key(), Some(("顶层", "other")), "got: {err}");
    }

    #[test]
    fn parse_empty_toml() {
        let result = parse_agent_section("").expect("empty TOML is valid");
        assert!(result.is_none());
    }

    #[test]
    fn parse_malformed_toml_returns_error() {
        let bad = "[[[ not valid toml !!!";
        let result = parse_agent_section(bad);
        assert!(result.is_err(), "malformed TOML should return Err");
    }

    #[test]
    fn parse_rejects_unknown_key_in_agent_section() {
        let toml = r#"
[agent]
api_base = "https://api.example.com"
model = "m"
typo_unknown_key = 1
"#;
        let err = parse_agent_section(toml).expect_err("unknown key should fail");
        assert_eq!(
            err.unknown_key(),
            Some(("agent", "typo_unknown_key")),
            "got: {err}"
        );
    }

    #[test]
    fn parse_rejects_removed_compat_keys_in_agent_section() {
        for line in [
            "llm_fold_system_into_user = true",
            "intent_mode_bias_enabled = false",
            "intent_l2_enabled = false",
            "intent_l2_min_confidence = 0.7",
            "intent_l2_max_tokens = 384",
            "intent_execute_low_threshold = 0.2",
            "intent_execute_high_threshold = 0.45",
            "intent_non_hier_execute_low_threshold = 0.2",
            "intent_non_hier_execute_high_threshold = 0.45",
            "intent_l0_routing_boost_enabled = true",
            "intent_at_turn_start_enabled = false",
            "tui_load_session_on_start = false",
            "tui_session_max_messages = 400",
            "repl_initial_workspace_messages_enabled = false",
            "final_plan_semantic_check_accept_legacy_text = true",
            "mcp_command = \"npx\"",
            "planner_executor_mode = \"single_agent\"",
            "long_term_memory_scope_mode = \"conversation\"",
            // 已移除：`.cursor/rules` 兼容改为 `agents_md_*`（只认工作区根 `AGENTS.md`）。
            "cursor_rules_enabled = true",
            "cursor_rules_dir = \".cursor/rules\"",
            "cursor_rules_include_agents_md = true",
            "cursor_rules_max_chars = 48000",
            // 已移除：`permission_confirm_tools` 从来没有消费点（确认由工具自身 `confirm` 承担），
            // 留着只会让人以为改它能改变行为；见 #1260 与 CHANGELOG 的 Removed 条。
            "permission_confirm_tools = [\"delete_dir\", \"delete_files\"]",
            // 已移除（#1440）：`crabmate_tool` 信封恒开，关掉会让证据/记忆判定退回正文关键词。
            "tool_result_envelope_v1 = false",
        ] {
            let toml = format!(
                r#"
[agent]
api_base = "https://api.example.com"
model = "m"
{line}
"#
            );
            let expected = line.split('=').next().unwrap_or(line).trim();
            let err = parse_agent_section(&toml)
                .expect_err("removed compat key should fail deny_unknown_fields");
            let (table, found) = err
                .unknown_key()
                .unwrap_or_else(|| panic!("expected UnknownKey for `{line}`, got: {err}"));
            assert_eq!(table, "agent", "got: {err}");
            assert_eq!(found, expected, "got: {err}");
        }
    }

    #[test]
    fn parse_bool_like_truthy() {
        for s in [
            "1", "true", "True", "TRUE", "yes", "YES", "on", "ON", " true ",
        ] {
            assert_eq!(parse_bool_like(s), Some(true), "expected true for {:?}", s);
        }
    }

    #[test]
    fn parse_bool_like_falsy() {
        for s in [
            "0", "false", "False", "FALSE", "no", "NO", "off", "OFF", " false ",
        ] {
            assert_eq!(
                parse_bool_like(s),
                Some(false),
                "expected false for {:?}",
                s
            );
        }
    }

    #[test]
    fn parse_bool_like_invalid() {
        assert_eq!(parse_bool_like("maybe"), None);
        assert_eq!(parse_bool_like(""), None);
    }

    #[test]
    fn edit_distance_counts_a_typo() {
        assert_eq!(edit_distance("modl", "model"), 1);
        assert_eq!(edit_distance("model", "model"), 0);
        assert_eq!(edit_distance("", "abc"), 3);
    }

    /// #1637：未知键默认只给最近似候选，**不**甩 `expected one of …` 的全量键表。
    #[test]
    fn unknown_key_message_suggests_nearest_key_without_candidate_wall() {
        let toml = r#"
[agent]
api_base = "https://api.example.com"
modl = "m"
"#;
        let err = parse_agent_section(toml).expect_err("unknown key should fail");
        let terse = err.message(false);
        assert!(terse.contains("你是不是想写 `model`"), "got: {terse}");
        assert!(!terse.contains("expected one of"), "got: {terse}");
        assert!(terse.contains(ENV_VERBOSE_CONFIG_ERRORS), "got: {terse}");
        // `CM_VERBOSE` 形态仍保留 serde 原文（含候选键表），否则排查靠猜。
        let verbose = err.message(true);
        assert!(verbose.contains("expected one of"), "got: {verbose}");
    }

    /// 距离太远就不猜：宁可不给建议，也不给误导性建议。
    #[test]
    fn unknown_key_message_omits_suggestion_when_nothing_is_close() {
        let toml = r#"
[agent]
zzzzzzzzzzzzzzzz = 1
"#;
        let err = parse_agent_section(toml).expect_err("unknown key should fail");
        let terse = err.message(false);
        assert!(
            terse.contains("未知配置键 `zzzzzzzzzzzzzzzz`"),
            "got: {terse}"
        );
        assert!(!terse.contains("你是不是想写"), "got: {terse}");
    }
}
