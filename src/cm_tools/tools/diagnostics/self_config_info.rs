//! 只读工具 `self_config_info`：把**运行时合并后**的 [`AgentConfig`]（环境变量覆盖、
//! 热重载、Web 密钥注入等均已生效）序列化为模型可读文本，供模型回答「自身配置」
//! 类问题（用什么模型 / 网关地址 / 采样参数 / 超时 / 工作区根等）。
//!
//! 与 [`super::diagnostic_summary_try`]（环境与工具链状态）互补。
//! **密钥类字段一律只报是否已设置，绝不输出值**（沿用 `diagnostic_summary` 的脱敏约定）。

use crate::cm_config::{AgentConfig, ExposeSecret};

/// 全部可用小节名（唯一真源：过滤、空输出提示、实现分发与一致性测试均由此派生）。
pub const SECTION_NAMES: &[&str] = &[
    "env_override",
    "llm",
    "sampling",
    "vendor_flags",
    "http_retry",
    "command_exec",
    "web_search",
    "http_fetch",
    "per_plan_policy",
    "subagent",
    "roles",
    "workspace",
    "paths",
    "web_api",
    "context_pipeline",
    "turn_budget",
    "long_term_memory",
    "conversation",
    "mcp",
    "tool_registry",
    "sandbox",
    "permission",
];

/// 汇总运行时配置为模型可读文本。
///
/// `sections` 为 `None` 时输出全部小节；否则仅输出指定小节名（未知名被忽略，
/// 输出为空时调用方应提示可用小节名）。
pub fn self_config_info(cfg: &AgentConfig, sections: Option<&[String]>) -> String {
    let mut out = String::new();
    for name in SECTION_NAMES {
        if sections.is_none_or(|s| s.iter().any(|x| x == name))
            && let Some(body) = section_body(cfg, name)
        {
            out.push_str(&format!("[{name}]\n{body}"));
        }
    }
    out.trim_end().to_string()
}

/// 按小节名取正文；未知名返回 `None`。
fn section_body(cfg: &AgentConfig, name: &str) -> Option<String> {
    match name {
        "env_override" => Some(env_override_section(cfg)),
        "llm" => Some(llm_section(cfg)),
        "sampling" => Some(sampling_section(cfg)),
        "vendor_flags" => Some(vendor_flags_section(cfg)),
        "http_retry" => Some(http_retry_section(cfg)),
        "command_exec" => Some(command_exec_section(cfg)),
        "web_search" => Some(web_search_section(cfg)),
        "http_fetch" => Some(http_fetch_section(cfg)),
        "per_plan_policy" => Some(per_plan_policy_section(cfg)),
        "subagent" => Some(subagent_section(cfg)),
        "roles" => Some(roles_section(cfg)),
        "workspace" => Some(workspace_section(cfg)),
        "paths" => Some(paths_section(cfg)),
        "web_api" => Some(web_api_section(cfg)),
        "context_pipeline" => Some(context_pipeline_section(cfg)),
        "turn_budget" => Some(turn_budget_section(cfg)),
        "long_term_memory" => Some(long_term_memory_section(cfg)),
        "conversation" => Some(conversation_section(cfg)),
        "mcp" => Some(mcp_section(cfg)),
        "tool_registry" => Some(tool_registry_section(cfg)),
        "sandbox" => Some(sandbox_section(cfg)),
        "permission" => Some(permission_section(cfg)),
        _ => None,
    }
}

/// 全部 `CM_*` 环境覆盖键（编译期嵌入 `fixtures/env_override_keys.txt`）。
///
/// 该清单由 `scripts/env_override_guard.py` 与 `src/cm_config/env_overrides/` 双向钉住，
/// 所以这里**不是**第二份真源，只是把同一份 golden 搬到运行时可见处（#1526 A2-lite）。
/// 因而不需要维护「配置键 → `CM_*`」映射表：模型看到某键已设置，结合对应小节的取值
/// 就能判断「TOML 里写的是否被盖掉」。
const ENV_OVERRIDE_KEYS: &str = include_str!("../../../../fixtures/env_override_keys.txt");

/// 环境变量层覆盖线索：只列**已设置**的 `CM_*` 键。
///
/// 刻意**不**输出全量键（100+ 项灌进上下文是净负担，且绝大多数未设置时毫无信息量）。
fn env_override_section(_cfg: &AgentConfig) -> String {
    let mut out = String::from(
        "`CM_*` 环境变量优先于 TOML 与 user-data；下列键已设置，若与你在 config.toml 写的值不符，\
         以这里的状态为准（只报状态，永不输出取值）。\n",
    );
    let mut listed = 0usize;
    for key in ENV_OVERRIDE_KEYS
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let Some(state) = env_override_state(key) else {
            continue;
        };
        listed += 1;
        out.push_str(&format!("  {key}: {state}\n"));
    }
    if listed == 0 {
        out.push_str("  （无已设置的 `CM_*` 键：当前取值来自 TOML / user-data / 内嵌默认）\n");
    }
    out
}

/// 单键状态；`None` = 未设置（不列出）。
///
/// 密钥类键只报「已设置」、**不报字符数**——长度对随机 token 也是信息量。
/// 与 `diagnostic_summary` 共用 [`super::is_strict_secret_env`] 口径，
/// 避免同一批 `CM_*` 在两个工具里按两种脱敏标准输出。
fn env_override_state(key: &str) -> Option<String> {
    match std::env::var(key) {
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => Some("已设置(非 Unicode，不展示)".to_string()),
        Ok(v) if v.is_empty() => Some("已设置(空)".to_string()),
        Ok(_) if super::is_strict_secret_env(key) => Some("已设置(非空，密钥值不展示)".to_string()),
        Ok(v) => Some(format!("已设置(非空, {} 字符)", v.len())),
    }
}

fn llm_section(cfg: &AgentConfig) -> String {
    let l = &cfg.llm;
    format!(
        "model = {}\napi_base = {}\nauth_mode = {}\nplanner_model = {}\nexecutor_model = {}\n",
        l.model,
        l.api_base,
        l.llm_http_auth_mode.as_str(),
        l.planner_model.as_deref().unwrap_or("(继承 model)"),
        l.executor_model.as_deref().unwrap_or("(继承 model)"),
    )
}

fn sampling_section(cfg: &AgentConfig) -> String {
    let s = &cfg.llm_sampling;
    format!(
        "max_tokens = {}\ntemperature = {}\ncontext_tokens = {}\nseed = {}\n",
        s.max_tokens,
        s.temperature,
        s.llm_context_tokens,
        s.llm_seed.map_or("(未设置)".to_string(), |v| v.to_string()),
    )
}

fn vendor_flags_section(cfg: &AgentConfig) -> String {
    let v = &cfg.llm_vendor_flags;
    format!(
        "llm_reasoning_split = {}\nllm_bigmodel_thinking = {}\nllm_kimi_thinking_disabled = {}\n",
        v.llm_reasoning_split, v.llm_bigmodel_thinking, v.llm_kimi_thinking_disabled,
    )
}

fn http_retry_section(cfg: &AgentConfig) -> String {
    let r = &cfg.llm_http_retry;
    format!(
        "api_timeout_secs = {}\napi_max_retries = {}\napi_retry_delay_secs = {}\n",
        r.api_timeout_secs, r.api_max_retries, r.api_retry_delay_secs,
    )
}

fn command_exec_section(cfg: &AgentConfig) -> String {
    let c = &cfg.command_exec;
    format!(
        "command_timeout_secs = {}\ncommand_max_output_len = {}\nrun_command_working_dir = {}\nallowed_commands_count = {}\n",
        c.command_timeout_secs,
        c.command_max_output_len,
        c.run_command_working_dir,
        c.allowed_commands.len(),
    )
}

fn web_search_section(cfg: &AgentConfig) -> String {
    let w = &cfg.web_search;
    let api_key = if w.web_search_api_key.expose_secret().is_empty() {
        "未设置"
    } else {
        "已设置(值隐藏)"
    };
    format!(
        "provider = {}\napi_key = {}\ntimeout_secs = {}\nmax_results = {}\n",
        w.web_search_provider.as_str(),
        api_key,
        w.web_search_timeout_secs,
        w.web_search_max_results,
    )
}

fn http_fetch_section(cfg: &AgentConfig) -> String {
    let h = &cfg.http_fetch;
    let prefixes = h
        .http_fetch_allowed_prefixes
        .iter()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "allowed_prefixes = [{prefixes}]\ntimeout_secs = {}\nmax_response_bytes = {}\nuser_agent = {}\n",
        h.http_fetch_timeout_secs, h.http_fetch_max_response_bytes, h.http_fetch_user_agent,
    )
}

fn per_plan_policy_section(cfg: &AgentConfig) -> String {
    let p = &cfg.per_plan_policy;
    format!(
        "reflection_default_max_rounds = {}\nfinal_plan_requirement = {:?}\nplan_rewrite_max_attempts = {}\n",
        p.reflection_default_max_rounds, p.final_plan_requirement, p.plan_rewrite_max_attempts,
    )
}

/// 子 Agent 委托（#839 P1）。
///
/// 刻意不打印 `max_tool_calls`——该键不存在（`TurnBudgetCounter` 无工具调用维度），
/// 打印一个不存在的键会误导排查。
fn subagent_section(cfg: &AgentConfig) -> String {
    let s = &cfg.subagent;
    format!(
        "enabled = {}\nmax_depth = {}\nmax_llm_calls = {}\nmax_wall_secs = {}\nmax_report_chars = {}\n",
        s.enabled, s.max_depth, s.max_llm_calls, s.max_wall_secs, s.max_report_chars,
    )
}

fn roles_section(cfg: &AgentConfig) -> String {
    let r = &cfg.roles_prompts;
    format!(
        "default_agent_role_id = {}\ncoding_workbench_enabled = {}\ndefault_session_mode = {:?}\nagent_roles_count = {}\n",
        r.default_agent_role_id.as_deref().unwrap_or("(未设置)"),
        r.coding_workbench_enabled,
        r.default_session_mode,
        r.agent_roles.len(),
    )
}

fn workspace_section(cfg: &AgentConfig) -> String {
    let w = &cfg.workspace_roots;
    let roots = w
        .workspace_allowed_roots
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let pool = w
        .web_workspace_pool
        .as_ref()
        .map_or("(未设置)".to_string(), |p| p.display().to_string());
    let chat_root = cfg
        .chat_workspace_root
        .as_ref()
        .map_or("(未设置)".to_string(), |p| p.display().to_string());
    format!(
        "allowed_roots = [{roots}]\nweb_workspace_pool = {pool}\nchat_workspace_root = {chat_root}\n"
    )
}

/// 配置与会话的**实际保存位置**（解析后的绝对路径）。
///
/// 与 `conversation` 小节的差别是刻意的：那边回配置原值（可能是 `.crabmate/conversations.db`
/// 这种相对路径），本小节回「它到底落在哪」。相对路径的基准是**进程 cwd** —— ctl 起的实例
/// cwd 就是实例目录，所以同一份配置在不同启动方式下会落到不同位置，`cwd` 必须一起给出。
fn paths_section(cfg: &AgentConfig) -> String {
    let cwd = std::env::current_dir()
        .map_or_else(|e| format!("(不可用: {e})"), |p| p.display().to_string());
    let workspace = match cfg.chat_workspace_root.as_deref() {
        None => "(未设置)".to_string(),
        // 待绑定实例以 `--workspace-unset` 启动时会回落到 `run_command_working_dir`（"."），
        // 裸一个 `.` 既不像路径也不像「未设置」，会被误读成「工作区就在实例目录里」。
        Some(p) if !p.is_absolute() => format!(
            "{}（相对值/待绑定：客户端 `POST /workspace` 之后才确定）",
            p.display()
        ),
        Some(p) => p.display().to_string(),
    };

    let raw_conv = cfg
        .conversation_persistence
        .conversation_store_sqlite_path
        .trim();
    let (conv, conv_src) = resolve_path_against_cwd(raw_conv);

    let uploads = if raw_conv.is_empty() {
        "(内存模式，无上传目录)".to_string()
    } else {
        let fallback = cfg
            .chat_workspace_root
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new("."));
        let beside = crate::web::chat_uploads_dir_beside_session_store(raw_conv, fallback);
        resolve_path_against_cwd(&beside.display().to_string()).0
    };

    let ltm = if !cfg.long_term_memory.long_term_memory_enabled {
        "(未启用)".to_string()
    } else {
        let raw = cfg
            .long_term_memory
            .long_term_memory_store_sqlite_path
            .trim();
        if raw.is_empty() {
            "共用会话库".to_string()
        } else {
            resolve_path_against_cwd(raw).0
        }
    };

    let runtime = crate::cm_xdg::runtime_dir().map_or_else(
        || "(不可用：ctl 会退到 state 目录)".to_string(),
        |p| p.display().to_string(),
    );

    format!(
        "cwd = {cwd}\n\
         workspace = {workspace}\n\
         config_dir = {config}\n\
         data_dir = {data}\n\
         state_dir = {state}\n\
         cache_dir = {cache}\n\
         runtime_dir = {runtime}\n\
         conversation_db = {conv}\n\
         conversation_db_source = {conv_src}\n\
         chat_uploads = {uploads}\n\
         long_term_memory_db = {ltm}\n",
        config = crate::cm_xdg::config_dir().display(),
        data = crate::cm_xdg::data_dir().display(),
        state = crate::cm_xdg::state_dir().display(),
        cache = crate::cm_xdg::cache_dir().display(),
    )
}

/// 把配置里的（可能相对的）SQLite 路径解析成绝对路径，并说明来由。
fn resolve_path_against_cwd(raw: &str) -> (String, String) {
    let t = raw.trim();
    if t.is_empty() {
        return (
            "(内存模式)".to_string(),
            "配置为空 ⇒ 纯内存，重启即丢".to_string(),
        );
    }
    let p = std::path::Path::new(t);
    if p.is_absolute() {
        return (
            p.display().to_string(),
            "配置为绝对路径（与 cwd 无关）".to_string(),
        );
    }
    match std::env::current_dir() {
        Ok(cwd) => (
            cwd.join(p).display().to_string(),
            format!("相对路径 ⇒ 按进程 cwd 解析（配置值 {t}）"),
        ),
        Err(_) => (
            format!("{t}（cwd 不可用，未解析）"),
            "相对路径但取不到 cwd".to_string(),
        ),
    }
}

fn web_api_section(cfg: &AgentConfig) -> String {
    let w = &cfg.web_api;
    let bearer = if w.web_api_bearer_token.expose_secret().is_empty() {
        "未设置"
    } else {
        "已设置(值隐藏)"
    };
    let origins = w
        .web_cors_allowed_origins
        .iter()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "bearer_token = {bearer}\nrequire_bearer = {}\ncors_allowed_origins = [{origins}]\nallow_insecure_no_auth_for_non_loopback = {}\n",
        w.web_api_require_bearer, w.allow_insecure_no_auth_for_non_loopback,
    )
}

fn context_pipeline_section(cfg: &AgentConfig) -> String {
    let c = &cfg.context_pipeline;
    format!(
        "context_char_budget = {}\ncontext_summary_trigger_chars = {}\ncontext_summary_max_tokens = {}\n",
        c.context_char_budget, c.context_summary_trigger_chars, c.context_summary_max_tokens,
    )
}

fn turn_budget_section(cfg: &AgentConfig) -> String {
    let t = &cfg.turn_budget;
    format!(
        "max_turn_duration_seconds = {}\nmax_turn_tokens = {}\nmax_llm_calls_per_turn = {}\n",
        t.max_turn_duration_seconds, t.max_turn_tokens, t.max_llm_calls_per_turn,
    )
}

fn long_term_memory_section(cfg: &AgentConfig) -> String {
    let m = &cfg.long_term_memory;
    format!(
        "enabled = {}\nvector_backend = {}\nmax_entries = {}\nstore_sqlite_path = {}\n",
        m.long_term_memory_enabled,
        m.long_term_memory_vector_backend.as_str(),
        m.long_term_memory_max_entries,
        m.long_term_memory_store_sqlite_path,
    )
}

fn conversation_section(cfg: &AgentConfig) -> String {
    format!(
        "conversation_store_sqlite_path = {}\nscheduled_agent_tasks_count = {}\n",
        cfg.conversation_persistence.conversation_store_sqlite_path,
        cfg.conversation_persistence.scheduled_agent_tasks.len(),
    )
}

fn mcp_section(cfg: &AgentConfig) -> String {
    let m = &cfg.mcp_client;
    format!(
        "enabled = {}\ntool_timeout_secs = {}\n",
        m.mcp_enabled, m.mcp_tool_timeout_secs,
    )
}

fn tool_registry_section(cfg: &AgentConfig) -> String {
    let t = &cfg.tool_registry_policy;
    // 白名单排序后输出，保证同一配置下文本稳定（便于测试与人工比对）。
    let mut async_tools: Vec<&str> = t
        .tool_registry_background_job_async_tools
        .iter()
        .map(String::as_str)
        .collect();
    async_tools.sort_unstable();
    format!(
        "background_jobs_enabled = {}\n\
         background_job_async_tools = [{}]\n\
         background_job_max_concurrent = {}\n\
         background_job_max_queued = {}\n\
         background_job_ttl_secs = {}\n\
         background_job_result_grace_secs = {}\n\
         background_job_max_entries = {}\n\
         background_job_output_buffer_bytes = {}\n\
         parallel_wall_timeout_overrides_count = {}\n",
        t.tool_registry_background_jobs_enabled,
        async_tools.join(", "),
        t.tool_registry_background_job_max_concurrent,
        t.tool_registry_background_job_max_queued,
        t.tool_registry_background_job_ttl_secs,
        t.tool_registry_background_job_result_grace_secs,
        t.tool_registry_background_job_max_entries,
        t.tool_registry_background_job_output_buffer_bytes,
        t.tool_registry_parallel_wall_timeout_secs.len(),
    )
}

fn sandbox_section(cfg: &AgentConfig) -> String {
    let s = &cfg.sync_tool_sandbox;
    let docker_user = s
        .sync_default_tool_sandbox_docker_user
        .as_docker_user_string()
        .map_or("(镜像默认)".to_string(), |u| u.to_string());
    format!(
        "sync_default_tool_sandbox_mode = {}\ndocker_image = {}\ndocker_network = {}\ndocker_timeout_secs = {}\ndocker_user = {docker_user}\n",
        s.sync_default_tool_sandbox_mode.as_str(),
        s.sync_default_tool_sandbox_docker_image,
        s.sync_default_tool_sandbox_docker_network,
        s.sync_default_tool_sandbox_docker_timeout_secs,
    )
}

/// 权限等级（L0–L4）与六轴投影（设计 §11.1 的观测出口，与 `GET /permission` 同源形态）。
///
/// 六轴取 [`crate::cm_types::PermissionLevel::caps_view`]（`cm_types` 层的「等级 → 轴名」映射）：
/// 本模块是叶子层（不依赖 `cm_agent`），权威投影 `project_caps(...).view()` 的一致性由
/// `cm_agent::permission::tests::level_caps_view_matches_projection` 逐等级钉住。
/// **只报等级与轴名**：白名单 / 前缀本身属内部数据且长度不可控，不进任何对外视图。
fn permission_section(cfg: &AgentConfig) -> String {
    let p = &cfg.permission;
    // S7：路径轴按「等级 + 是否配了多根」分档，与 `project_caps` 同源
    // （`cm_types::path_scope_for`）。不传根集合会让自检对着一个**实际生效**
    // `allowed_roots` 的实例报 `session_root`——静态视图与运行时漂移。
    let has_allowed_roots = !cfg.workspace_roots.workspace_allowed_roots.is_empty();
    let caps = p
        .permission_level
        .caps_view_with_allowed_roots(has_allowed_roots);
    format!(
        "permission_level_default = {}\n\
         permission_level_max_effective = {}\n\
         permission_level_max_source = {}\n\
         allow_unrestricted_permission_for_non_loopback = {}\n\
         caps.tool_visibility = {}\n\
         caps.external_tools = {}\n\
         caps.path_scope = {}\n\
         caps.command_scope = {}\n\
         caps.net_scope = {}\n\
         caps.approval = {}\n",
        p.permission_level.as_str(),
        p.effective_ceiling().as_str(),
        p.permission_level_max_source.as_str(),
        p.allow_unrestricted_permission_for_non_loopback,
        caps.tool_visibility,
        caps.external_tools,
        caps.path_scope,
        caps.command_scope,
        caps.net_scope,
        caps.approval,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        ENV_OVERRIDE_KEYS, SECTION_NAMES, env_override_state, paths_section, permission_section,
        resolve_path_against_cwd, section_body, self_config_info,
    };

    /// S7：配了非空 `workspace_allowed_roots` ⇒ 自检的 `caps.path_scope` 必须是
    /// `allowed_roots`。走 `caps_view()`（等价空根）会报 `session_root`，
    /// 让运维以为白名单没生效——这条钉住「静态视图与 `project_caps` 同源」。
    #[test]
    fn permission_section_reports_allowed_roots_when_configured() {
        let mut cfg = crate::config::load_config(None).expect("embed default config");
        cfg.workspace_roots.workspace_allowed_roots = vec![std::path::PathBuf::from("/tmp/roots")];
        let out = permission_section(&cfg);
        assert!(out.contains("caps.path_scope = allowed_roots"), "{out}");

        // 空根时必须退回 `session_root`（fail-closed）。
        let mut empty = crate::config::load_config(None).expect("embed default config");
        empty.workspace_roots.workspace_allowed_roots.clear();
        let out = permission_section(&empty);
        assert!(out.contains("caps.path_scope = session_root"), "{out}");
    }

    #[test]
    fn default_config_lists_llm_and_redacts_secrets() {
        let cfg = crate::config::load_config(None).expect("embed default config");
        let out = self_config_info(&cfg, None);
        assert!(out.contains("[llm]"));
        assert!(out.contains("model ="));
        assert!(out.contains("api_base ="));
        assert!(out.contains("[web_search]"));
        assert!(
            out.contains("api_key = 未设置") || out.contains("api_key = 已设置(值隐藏)"),
            "api_key 只允许报状态，输出: {out}"
        );
    }

    #[test]
    fn sections_filter_limits_output() {
        let cfg = crate::config::load_config(None).expect("embed default config");
        let out = self_config_info(&cfg, Some(&["llm".to_string()]));
        assert!(out.contains("[llm]"));
        assert!(!out.contains("[sampling]"));
        assert!(!out.contains("[web_api]"));
    }

    #[test]
    fn unknown_section_yields_empty_output() {
        let cfg = crate::config::load_config(None).expect("embed default config");
        let out = self_config_info(&cfg, Some(&["no_such_section".to_string()]));
        assert!(out.is_empty());
    }

    /// S3 观测出口：`permission` 小节要给出默认等级、生效上限、上限来源与六轴轴名。
    ///
    /// 轴名与 `GET /permission` 的 `caps` 同形（同源映射），但**不含**白名单 / 前缀本身。
    #[test]
    fn permission_section_reports_level_and_axes() {
        let mut cfg = crate::config::load_config(None).expect("embed default config");
        cfg.permission.permission_level = crate::cm_types::PermissionLevel::Unrestricted;

        let out = self_config_info(&cfg, Some(&["permission".to_string()]));
        assert!(out.contains("[permission]"), "{out}");
        assert!(
            out.contains("permission_level_default = unrestricted"),
            "{out}"
        );
        assert!(out.contains("permission_level_max_effective ="), "{out}");
        assert!(out.contains("permission_level_max_source ="), "{out}");
        assert!(out.contains("caps.tool_visibility = full"), "{out}");
        assert!(out.contains("caps.external_tools = allowed"), "{out}");
        assert!(out.contains("caps.path_scope = any"), "{out}");
        assert!(out.contains("caps.command_scope = any"), "{out}");
        assert!(out.contains("caps.net_scope = any"), "{out}");
        assert!(out.contains("caps.approval = audit_only"), "{out}");
        // 白名单是内部数据：只报轴名，不把命令清单灌进模型上下文。
        assert!(!out.contains("allowed_commands"), "{out}");
    }

    #[test]
    fn every_section_name_has_an_implementation() {
        let cfg = crate::config::load_config(None).expect("embed default config");
        for name in SECTION_NAMES {
            assert!(
                section_body(&cfg, name).is_some(),
                "小节 {name} 缺少 section_body 实现"
            );
        }
    }

    /// `env_override` 小节：只列**已设置**的键，且密钥类不报长度。
    ///
    /// 不依赖真实环境（`std::env::set_var` 在 edition 2024 是 `unsafe`，本仓不写 `unsafe`）：
    /// 钉的是两条结构性质——嵌入的 golden 确实有可观规模（`include_str!` 路径没写错）、
    /// 未设置的键**不出现**在清单里（否则 100+ 项全量灌进上下文就失去「只列覆盖」的意义）。
    #[test]
    fn env_override_section_lists_only_set_keys() {
        let golden_keys = ENV_OVERRIDE_KEYS
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .count();
        assert!(
            golden_keys > 50,
            "嵌入的 CM_* golden 规模异常（{golden_keys} 项），检查 include_str! 路径"
        );

        assert!(
            env_override_state("CM_CRABMATE_SURELY_UNSET_1526_PROBE").is_none(),
            "未设置的键不应被列出"
        );

        let cfg = crate::config::load_config(None).expect("embed default config");
        let out = self_config_info(&cfg, Some(&["env_override".to_string()]));
        assert!(out.contains("[env_override]"), "{out}");
        assert!(
            out.contains("优先于 TOML") || out.contains("（无已设置的"),
            "应给出覆盖说明或「无已设置键」提示: {out}"
        );
    }

    #[test]
    fn tool_spec_description_mentions_every_section_name() {
        let specs = crate::cm_tools::tools::tool_specs_registry::tool_specs();
        let spec = specs
            .iter()
            .find(|s| s.name == "self_config_info")
            .expect("self_config_info 应已在工具注册表登记");
        for name in SECTION_NAMES {
            assert!(
                spec.description.contains(name),
                "工具 description 未提及小节 {name}"
            );
        }
    }

    /// `SelfConfigInfoArgs` 的 `sections` doc 会随 JSON Schema 发给模型，因此**必须**列全小节：
    /// 漏项时模型会以为该小节不存在，转而凭记忆编造（#1526 实测漏过 `subagent` / `permission`）。
    ///
    #[test]
    fn self_config_info_args_doc_mentions_every_section_name() {
        let schema =
            schemars::schema_for!(crate::cm_tool_registry::param_types::SelfConfigInfoArgs);
        let text = serde_json::to_string(&schema).expect("schema 应可序列化");
        for name in SECTION_NAMES {
            assert!(
                text.contains(name),
                "sections 参数的 schema 未提及小节 {name}（模型会以为它不可查）"
            );
        }
    }

    /// 空配置值 ⇒ 内存模式，而不是"未设置"（两者语义不同：前者不落盘）。
    #[test]
    fn empty_store_path_reports_memory_mode() {
        let (path, source) = resolve_path_against_cwd("   ");
        assert_eq!(path, "(内存模式)");
        assert!(source.contains("纯内存"), "应说明是内存模式：{source}");
    }

    /// 绝对路径与 cwd 无关，必须原样返回。
    #[test]
    fn absolute_store_path_is_returned_verbatim() {
        let (path, source) = resolve_path_against_cwd("/var/lib/crabmate/c.db");
        assert_eq!(path, "/var/lib/crabmate/c.db");
        assert!(source.contains("绝对路径"), "{source}");
    }

    /// 相对路径以**进程 cwd** 为基准解析，并在来源行回显配置原值。
    #[test]
    fn relative_store_path_resolves_against_cwd() {
        let cwd = std::env::current_dir().expect("cwd");
        let (path, source) = resolve_path_against_cwd(".crabmate/conversations.db");
        assert_eq!(
            std::path::Path::new(&path),
            cwd.join(".crabmate/conversations.db"),
            "相对路径应拼到 cwd 上，实际 {path}"
        );
        assert!(
            source.contains(".crabmate/conversations.db"),
            "来源行应回显配置原值：{source}"
        );
    }

    /// `paths` 小节的组装：续行不能把缩进漏进输出，关键行必须齐。
    ///
    /// `format!` 的 `\` 续行会跳过下一行的前导空白——一旦漏写 `\`，模型看到的就是
    /// 每行前面带一串空格的值（类型上没错，读起来全是噪声）。这条把它钉住。
    #[test]
    fn paths_section_emits_flat_lines() {
        let cfg = crate::config::load_config(None).expect("embed default config");
        let out = paths_section(&cfg);
        for line in out.lines() {
            assert!(
                !line.starts_with(' '),
                "续行缩进漏进了输出（`\\` 续行写错？）：{line:?}"
            );
        }
        for key in [
            "cwd = ",
            "workspace = ",
            "config_dir = ",
            "data_dir = ",
            "state_dir = ",
            "cache_dir = ",
            "runtime_dir = ",
            "conversation_db = ",
            "conversation_db_source = ",
            "chat_uploads = ",
            "long_term_memory_db = ",
        ] {
            assert!(out.contains(key), "paths 小节缺少 {key}：\n{out}");
        }
    }

    /// 会话库配置为空 ⇒ 内存模式：展示层不该再给上传目录的绝对路径。
    #[test]
    fn paths_section_reports_memory_mode_for_empty_store() {
        let mut cfg = crate::config::load_config(None).expect("embed default config");
        cfg.conversation_persistence.conversation_store_sqlite_path = String::new();
        let out = paths_section(&cfg);
        assert!(out.contains("conversation_db = (内存模式)"), "{out}");
        assert!(out.contains("(内存模式，无上传目录)"), "{out}");
    }

    /// 相对 workspace（待绑定实例的 `.`）必须标注，否则会被读成「工作区就在实例目录」。
    #[test]
    fn paths_section_marks_relative_workspace() {
        let mut cfg = crate::config::load_config(None).expect("embed default config");
        cfg.chat_workspace_root = Some(std::path::PathBuf::from("."));
        let out = paths_section(&cfg);
        assert!(out.contains("待绑定"), "相对 workspace 应被标注：\n{out}");
    }
}
