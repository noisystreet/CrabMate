//! `crabmate doctor` / `models` / `probe`：面向终端的一页诊断与网关探测（输出脱敏，不打印密钥）。
//! 子命令 [`print_doctor_report`]、[`run_probe_cli`]、[`run_models_cli`] 供 CLI 入口调用（进程内 REPL slash 已移除）。

use std::path::{Path, PathBuf};

use reqwest::Client;

use crate::AgentConfig;
use crate::cm_tools::tools::{canonical_workspace_root, capture_trimmed};
use crate::config::layer_precedence::LayerTrace;
use crate::config::{ExposeSecret, LlmHttpAuthMode};
use crate::llm::fetch_models_report;

pub(crate) fn resolve_workspace_dir(cfg: &AgentConfig, workspace_cli: Option<&str>) -> PathBuf {
    let raw = workspace_cli
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(cfg.command_exec.run_command_working_dir.trim()));
    raw.canonicalize().unwrap_or(raw)
}

pub(crate) fn api_key_line(cfg: &AgentConfig) -> String {
    match std::env::var("API_KEY") {
        Err(std::env::VarError::NotPresent) => {
            if cfg.llm.llm_http_auth_mode == LlmHttpAuthMode::None {
                "API_KEY: 未设置（llm_http_auth_mode=none 时 chat / models / probe 可不依赖密钥）"
                    .to_string()
            } else {
                "API_KEY: 未设置（llm_http_auth_mode=bearer：chat 靠 Client 的 client_llm.api_key；models / probe 需本环境变量）"
                    .to_string()
            }
        }
        Err(std::env::VarError::NotUnicode(_)) => "API_KEY: 已设置(非 Unicode，不展示)".to_string(),
        Ok(s) if s.trim().is_empty() => {
            if cfg.llm.llm_http_auth_mode == LlmHttpAuthMode::None {
                "API_KEY: 已设置但为空（llm_http_auth_mode=none 时可继续）".to_string()
            } else {
                "API_KEY: 已设置但为空".to_string()
            }
        }
        Ok(_) => "API_KEY: 已设置(非空，值已隐藏)".to_string(),
    }
}

/// `web_api_bearer_token` 是否非空（**只回答是否**，值永不外泄）。
pub(crate) fn bearer_token_set(cfg: &AgentConfig) -> bool {
    !cfg.web_api
        .web_api_bearer_token
        .expose_secret()
        .trim()
        .is_empty()
}

fn path_status_line(label: &str, p: &Path) -> String {
    let st = if p.is_file() {
        "文件存在"
    } else if p.is_dir() {
        "目录存在"
    } else {
        "不存在"
    };
    format!("  {}: {} ({})", label, st, p.display())
}

/// 配置摘要块正文（不含标题）。
fn doctor_config_lines(cfg: &AgentConfig) -> Vec<String> {
    let mut lines = vec![
        format!("  api_base: {}", cfg.llm.api_base.trim()),
        format!("  model: {}", cfg.llm.model.trim()),
        format!(
            "  llm_http_auth_mode: {}",
            cfg.llm.llm_http_auth_mode.as_str()
        ),
    ];
    if crate::cm_tools::tools::allowlist_allows_all(&cfg.command_exec.allowed_commands) {
        lines.push(
            "  allowed_commands: 全部放行（`*`；命令名不做校验，通常来自 `serve --yes` 或 CM_ALLOWED_COMMANDS=*）"
                .to_string(),
        );
    } else {
        lines.push(format!(
            "  allowed_commands: {} 条（默认见 config/tools.toml；可被覆盖配置或 CM_ALLOWED_COMMANDS 替换）",
            cfg.command_exec.allowed_commands.len()
        ));
    }
    lines.push(format!(
        "  run_command_working_dir: {}",
        cfg.command_exec.run_command_working_dir.trim()
    ));
    lines.push(format!(
        "  command_timeout_secs / command_max_output_len: {} / {}",
        cfg.command_exec.command_timeout_secs, cfg.command_exec.command_max_output_len
    ));
    lines.push(format!(
        "  mcp_enabled: {}  mcp_tool_timeout_secs: {}",
        cfg.mcp_client.mcp_enabled, cfg.mcp_client.mcp_tool_timeout_secs
    ));
    lines.push(format!(
        "  api_timeout_secs: {}",
        cfg.llm_http_retry.api_timeout_secs
    ));
    lines.push(format!(
        "  web_api_bearer_token: {}",
        if bearer_token_set(cfg) {
            "已配置（值已隐藏）"
        } else {
            "未配置"
        }
    ));
    lines.push(format!(
        "  web_api_require_bearer: {}",
        if cfg.web_api.web_api_require_bearer {
            "true（serve 须配非空 web_api_bearer_token）"
        } else {
            "false"
        }
    ));
    lines.push("  orchestration_profile: react（运行时固定；对应配置键已移除）".to_string());
    lines.push(
        "  有效编排路径（静态）: react outer loop（session_mode / Act 句启发式 → ReAct 外循环）"
            .to_string(),
    );
    lines
}

/// serve 单独部署（安全）块正文。
fn doctor_serve_deployment_lines(cfg: &AgentConfig) -> Vec<String> {
    let bearer_set = bearer_token_set(cfg);
    let require = cfg.web_api.web_api_require_bearer;
    let audit = cfg.web_api.web_audit_log_write_tools;
    let mut lines = vec![
        format!(
            "  web_api_bearer_token: {}",
            if bearer_set {
                "已配置（值已隐藏）"
            } else {
                "未配置"
            }
        ),
        format!("  web_api_require_bearer: {require}"),
        format!("  web_audit_log_write_tools: {audit}"),
    ];
    if !bearer_set {
        lines.push(
            "  [!] 非本机部署：须配置 CM_WEB_API_BEARER_TOKEN，并建议 web_api_require_bearer=true"
                .to_string(),
        );
        lines.push(
            "  [!] TLS 反代 + systemd 示例：docs/个人VPS部署指南.md；按用户账号/配额在网关/BFF（docs/未来规划功能.md）"
                .to_string(),
        );
    } else if !require {
        lines.push(
            "  [i] 已配共享密钥但未强制 require_bearer；生产建议 CM_WEB_API_REQUIRE_BEARER=1"
                .to_string(),
        );
    } else {
        lines.push("  OK  Bearer 启动校验已启用（进程内为共享密钥，非按用户账号）".to_string());
    }
    if !audit {
        lines.push("  [!] 建议开启 web_audit_log_write_tools 记录写副作用工具".to_string());
    }
    lines
}

/// 工作区路径块正文。
fn doctor_workspace_lines(ws: &Path) -> Vec<String> {
    let mut lines = vec![
        format!("  当前目录: {}", ws.display()),
        path_status_line("Cargo.toml", &ws.join("Cargo.toml")),
        path_status_line("target", &ws.join("target")),
        path_status_line(".crabmate/workflows", &ws.join(".crabmate/workflows")),
    ];
    if let Ok(root) = canonical_workspace_root(ws)
        && root != *ws
    {
        lines.push(format!("  （解析到的仓库根）: {}", root.display()));
    }
    lines
}

fn doctor_validate_workflow_file(path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取失败: {e}"))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let yaml = if ext == "md" || ext == "markdown" {
        crate::agent::workflow::extract_first_crabmate_workflow_block(&text)?
    } else {
        text
    };
    let compiled = crate::agent::workflow::compile_workflow_author_yaml(&yaml)?;
    let args_json =
        serde_json::to_string(&compiled).map_err(|e| format!("JSON 序列化失败: {e}"))?;
    let spec = crate::agent::workflow::parse_workflow_spec_from_json(&args_json)?;
    // 与 `crabmate workflow validate` / `workflow_execute` 加载期同源：本函数问的就是
    // 「这个工作流文件能加载吗」，拼错的 `tool_name` 与未知依赖都须在这里暴露。
    // 编排走 `validate_workflow_spec`（#1383 的唯一实现），doctor 只报它的 `detail`。
    crate::agent::workflow::validate_workflow_spec(&spec).map_err(|fail| fail.detail)?;
    Ok(())
}

/// `.crabmate/workflows` 下的可校验文件（已排序）；目录不存在返回空表。
fn doctor_workflow_files(ws: &Path) -> Result<Vec<PathBuf>, String> {
    let wf_dir = ws.join(".crabmate/workflows");
    if !wf_dir.is_dir() {
        return Ok(Vec::new());
    }
    let rd = std::fs::read_dir(&wf_dir).map_err(|e| format!("  无法读取目录: {e}"))?;
    let is_workflow = |p: &Path| {
        p.is_file()
            && p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|ext| matches!(ext, "yaml" | "yml" | "md"))
    };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_workflow(p))
        .collect();
    files.sort();
    Ok(files)
}

/// 校验失败的工作流文件数（**结论**用，不打印）。
pub(crate) fn doctor_workflow_fail_count(ws: &Path) -> usize {
    let Ok(files) = doctor_workflow_files(ws) else {
        return 0;
    };
    files
        .iter()
        .filter(|p| doctor_validate_workflow_file(p).is_err())
        .count()
}

/// 工作流作者层块正文。
fn doctor_workflows_lines(ws: &Path) -> Vec<String> {
    if !ws.join(".crabmate/workflows").is_dir() {
        return vec![
            "  目录不存在（可选；可添加 .crabmate/workflows/*.yaml，见 docs/工具说明.md）"
                .to_string(),
        ];
    }
    let files = match doctor_workflow_files(ws) {
        Ok(f) => f,
        Err(e) => return vec![e],
    };
    if files.is_empty() {
        return vec!["  （目录为空）".to_string()];
    }

    let mut lines = Vec::new();
    let (mut ok, mut fail) = (0usize, 0usize);
    for path in &files {
        let rel = path
            .strip_prefix(ws)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| path.display().to_string());
        match doctor_validate_workflow_file(path) {
            Ok(()) => {
                ok += 1;
                lines.push(format!("  OK  {rel}"));
            }
            Err(e) => {
                fail += 1;
                lines.push(format!("  FAIL {rel}: {e}"));
            }
        }
    }
    lines.push(format!(
        "  合计: {ok} 通过, {fail} 失败（compile + DAG 校验）"
    ));
    lines
}

/// Rust 工具链块正文。
fn doctor_rust_toolchain_lines() -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(match capture_trimmed("rustc", &["-V"]) {
        Some(s) => format!("  rustc -V: {s}"),
        None => "  rustc -V: 无法执行或失败".to_string(),
    });
    lines.push(match capture_trimmed("cargo", &["-V"]) {
        Some(s) => format!("  cargo -V: {s}"),
        None => "  cargo -V: 无法执行或失败".to_string(),
    });
    lines.push(match capture_trimmed("rustup", &["default"]) {
        Some(s) => format!(
            "  rustup default: {}",
            s.lines().next().unwrap_or(s.as_str()).trim()
        ),
        None => "  rustup default: 不可用或未安装".to_string(),
    });
    lines
}

/// 提示 UI 托管边界：`serve` 永远纯 API，UI 由 Client 仓自行托管。
fn doctor_frontend_lines() -> Vec<String> {
    vec![
        "  官方 UI：同级 crabmate-client（cd ../crabmate-client && make frontend）".to_string(),
        "  serve：永远纯 API，不托管 SPA；Client 经 CORS（web_cors_allowed_origins）接入"
            .to_string(),
    ]
}

/// 说明块正文（`models` / `probe` 与 `diagnostic_summary` 的分工）。
fn doctor_note_lines() -> Vec<String> {
    vec![
        "  模型侧自动排障请用工具 **diagnostic_summary**（与本命令互补）。 **models** / **probe**：`llm_http_auth_mode=bearer` 时需有效 **API_KEY**；`none` 时可不设。部分网关不提供 OpenAI 兼容 GET /models。"
            .to_string(),
    ]
}

/// 工具审批（Web SSE）块正文。
fn doctor_tool_approval_lines(cfg: &AgentConfig) -> Vec<String> {
    let prefixes = &cfg.http_fetch.http_fetch_allowed_prefixes;
    let allow_any = crate::cm_tools::tools::http_fetch::prefixes_include_allow_any(prefixes);
    vec![
        "  非白名单 **run_command** 与未匹配前缀的 **http_fetch** / **http_request**：仅 **Web** `/chat/stream`（`approval_session_id`）经 SSE 人工审批；运维 CLI 无同进程对话审批。".to_string(),
        "  官方对话请用 Client **crabmate-tui** / Web；或扩大 **allowed_commands** / 匹配 **http_fetch_allowed_prefixes**（仅可信环境）。同进程 **chat** / 终端审批已移除（D2.2）。".to_string(),
        format!(
            "  http_fetch_allowed_prefixes: {} 条{}（未匹配时需 Web SSE 审批通道）",
            prefixes.len(),
            if allow_any {
                "（含 `*`：任意 http/https 直接执行）"
            } else {
                ""
            }
        ),
        "  退出码与 JSON 行协议摘要：**docs/命令行契约.md**；SSE 流错误码：**docs/SSE协议.md**。".to_string(),
    ]
}

/// 全部诊断块：`(id, 标题, 正文行)`，固定顺序。
///
/// `--verbose` 的人读打印与 `--json` 的 `blocks` 键**共用这一份**，两边的块与文案不会各自漂移
/// （加块 / 改文案只改这里）。
pub fn doctor_block_lines(
    cfg: &AgentConfig,
    ws: &Path,
    trace: &LayerTrace,
) -> Vec<(&'static str, &'static str, Vec<String>)> {
    vec![
        ("config", "配置摘要", doctor_config_lines(cfg)),
        (
            "serve_deployment",
            "serve 单独部署（安全）",
            doctor_serve_deployment_lines(cfg),
        ),
        (
            "secrets",
            "密钥状态",
            vec![format!("  {}", api_key_line(cfg))],
        ),
        ("workspace", "工作区路径", doctor_workspace_lines(ws)),
        (
            "workflows",
            "工作流作者层（.crabmate/workflows）",
            doctor_workflows_lines(ws),
        ),
        (
            "rust_toolchain",
            "Rust 工具链",
            doctor_rust_toolchain_lines(),
        ),
        (
            "frontend",
            "Web UI（由 Client 仓托管）",
            doctor_frontend_lines(),
        ),
        ("user_data", "本机用户数据", doctor_user_data_lines()),
        (
            "context_gates",
            "上下文双闸对照（#1342）",
            doctor_context_gates_lines(cfg),
        ),
        (
            "conversation_layout",
            "会话布局覆盖率（B4/P4 门禁）",
            doctor_conversation_layout_lines(cfg),
        ),
        (
            "config_layers",
            "配置层溯源（#1342）",
            doctor_config_layer_lines(cfg, trace),
        ),
        ("note", "说明", doctor_note_lines()),
        (
            "tool_approval",
            "工具审批（Web SSE）",
            doctor_tool_approval_lines(cfg),
        ),
    ]
}

/// `--verbose`：打印**全量**诊断块（默认的精简视图见 `cli_doctor_report::print_doctor_brief`）。
///
/// `trace` 为配置层溯源（#1342 P2），由调用方用
/// `cm_cli::config_load::load_cli_agent_config_traced` 一并取回。
pub fn print_doctor_report(cfg: &AgentConfig, workspace_cli: Option<&str>, trace: &LayerTrace) {
    let ws = resolve_workspace_dir(cfg, workspace_cli);
    println!("CrabMate doctor（全量；密钥与令牌永不打印）");
    println!("版本: {}", env!("CARGO_PKG_VERSION"));
    println!();
    let blocks = doctor_block_lines(cfg, &ws, trace);
    let last = blocks.len().saturating_sub(1);
    for (i, (_, title, lines)) in blocks.iter().enumerate() {
        println!("【{title}】");
        for line in lines {
            println!("{line}");
        }
        if i != last {
            println!();
        }
    }
}

/// 本机用户数据块正文。
fn doctor_user_data_lines() -> Vec<String> {
    use crate::user_data::{load_meta, secrets_status, user_data_root};
    let root = user_data_root();
    let meta = load_meta();
    let st = secrets_status();
    let mut lines = vec![format!("  根目录: {}", root.display())];
    if meta.migrated_from.is_empty() {
        lines.push(format!(
            "  meta: schema_version={}（尚未记录迁移来源）",
            meta.schema_version
        ));
    } else {
        lines.push(format!(
            "  meta: schema_version={} migrated_from={:?}",
            meta.schema_version, meta.migrated_from
        ));
    }
    lines.push(format!(
        "  system-keyring/web_api_bearer: {}",
        if st.web_api_bearer.set {
            "已设置（值已隐藏）"
        } else {
            "未设置"
        }
    ));
    lines.push("  模型密钥：权威在 Client（请求体 client_llm.api_key）；服务端不再持有 client_llm/executor_llm/saved_model 钥匙串槽".to_string());
    lines.push("  详见 docs/design/user_data_dir.md".to_string());
    lines
}

/// `crabmate models`：打印模型 id 列表。
pub async fn run_models_cli(
    client: &Client,
    cfg: &AgentConfig,
    api_key: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let r = fetch_models_report(
        client,
        cfg.llm.api_base.trim(),
        api_key.trim(),
        cfg.llm.llm_http_auth_mode,
    )
    .await
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    println!("请求: {}", r.url_display);
    println!("HTTP {}  耗时 {} ms", r.http_status, r.elapsed_ms);
    if let Some(ref n) = r.note {
        println!("{}", n);
    }
    if r.model_ids.is_empty() {
        if r.note.is_none() {
            println!("（无模型 id；响应可能非标准）");
        }
    } else {
        for id in &r.model_ids {
            println!("  {}", id);
        }
        println!("共 {} 个模型 id", r.model_ids.len());
    }
    Ok(())
}

/// `crabmate probe`：仅报告连通性与 HTTP 状态。
pub async fn run_probe_cli(
    client: &Client,
    cfg: &AgentConfig,
    api_key: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let r = fetch_models_report(
        client,
        cfg.llm.api_base.trim(),
        api_key.trim(),
        cfg.llm.llm_http_auth_mode,
    )
    .await
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    println!("探测 URL: {}", r.url_display);
    println!("HTTP {}  耗时 {} ms", r.http_status, r.elapsed_ms);
    match r.http_status {
        200..=299 => {
            if r.model_ids.is_empty() {
                println!("连通性: 可达（成功响应，但未解析出模型列表）");
            } else {
                println!(
                    "连通性: 可达（成功解析 {} 个模型 id，详表请用 crabmate models）",
                    r.model_ids.len()
                );
            }
        }
        401 | 403 => println!("连通性: 鉴权失败（请检查 API_KEY 是否有效）"),
        404 => {
            println!("连通性: 404 — 部分供应商不提供 OpenAI 兼容 /models，可改用实际 chat 请求验证")
        }
        _ => println!("连通性: 非 2xx，请核对 api_base 与网络"),
    }
    if let Some(n) = r.note {
        println!("{}", n);
    }
    Ok(())
}

/// 上下文「双闸」对照（#1342）：token 预算与条数闸的等效水位，并指出先到者（**不含**标题）。
///
/// 目的：让「为什么上下文才两三成就丢历史」不必读源码就能回答（#1339）。
/// 假定 token/条 的取值与配置自检同源（`cm_config::context_gates`），不参与任何裁剪判定。
/// 返回行而不是直接打印：`--verbose` 与 `--json` 共用同一份数据，测试也不必抓 stdout
/// （`cargo test` 默认吞掉 `println!`）。
fn doctor_context_gates_lines(cfg: &AgentConfig) -> Vec<String> {
    let Some(alignment) = crate::cm_config::context_gates::context_gate_alignment(cfg) else {
        return vec![
            "  llm_context_tokens = 0（token 预算未启用，走 context_char_budget 降级路径）".to_string(),
            "  口径：预算推导，非回合实测（回合用量看 `context_trim` 与 SSE `tiktokenPromptTokens`）"
                .to_string(),
        ];
    };
    let b = alignment.budget;
    let mut lines = vec![
        "  口径：预算推导，非回合实测（回合用量看 `context_trim` 与 SSE `tiktokenPromptTokens`）"
            .to_string(),
        format!(
            "  窗口 {} → 输出预留 {} − 安全余量 {} = 输入预算 {}",
            b.context_window_tokens,
            b.reserved_output_tokens,
            b.safety_margin_tokens,
            b.max_input_tokens
        ),
        format!(
            "  token 闸: trigger {} / target {}",
            b.trigger_tokens, b.target_tokens
        ),
        format!(
            "  条数闸: max_message_history={} 条 × 假定 {} token/条 ≈ {} token",
            alignment.max_message_history,
            alignment.assumed_tokens_per_message,
            alignment.count_gate_tokens
        ),
    ];
    if alignment.count_gate_wins() {
        let suggested = alignment.suggested_max_message_history();
        lines.push(format!(
            "  先到: 条数闸 [!] 上下文水位还很低就会按条数裁剪；建议 max_message_history ≥ {suggested}"
        ));
        if let Some(hint) = crate::cm_config::context_gates::unreachable_suggestion_hint(suggested)
        {
            lines.push(format!("  {hint}"));
        }
    } else {
        lines.push("  先到: token 闸（条数闸为高位兜底）".to_string());
    }
    lines
}

/// 配置层溯源（#1342 P2）：关键键最终被哪一层改动，以及层序表本身（**不含**标题）。
///
/// 目的：回答「这个值到底谁定的」不必再读调用序列（#1340）。密钥类键只显示
/// 「已设置/未设置」，永不打印明文。
fn doctor_config_layer_lines(cfg: &AgentConfig, trace: &LayerTrace) -> Vec<String> {
    let layers: Vec<&str> = crate::config::layer_precedence::LAYERS
        .iter()
        .map(|layer| layer.as_str())
        .collect();
    let mut lines = vec![format!("  层序（低 → 高）: {}", layers.join(" → "))];
    lines.extend(trace.doctor_lines(cfg));
    lines
}

/// 会话库 `layout` 覆盖率（B4/P4 门禁）：**只读**统计 legacy 行占比，不建表、不写盘。
///
/// 用途是给「删 legacy 读路径」提供数据（Issue #1333 关闭条件 4）。阈值**不**在代码里硬编码：
/// 数据出来后在 Issue 与 `docs/Turn布局设计.md` §16.5 回填，避免把一次拍板写死进程序。
/// 会话布局覆盖率块正文。
fn doctor_conversation_layout_lines(cfg: &AgentConfig) -> Vec<String> {
    let raw = cfg
        .conversation_persistence
        .conversation_store_sqlite_path
        .trim();
    if raw.is_empty() {
        return vec![
            "  conversation_store_sqlite_path 未配置（纯内存后端，无持久化行可统计）".to_string(),
        ];
    }
    let path = std::path::Path::new(raw);
    if !path.exists() {
        return vec![format!(
            "  会话库尚不存在: {}（首次落盘后才有数据）",
            path.display()
        )];
    }
    let mut lines = Vec::new();
    match crate::conversation_store::layout_coverage(path) {
        Ok(cov) => {
            lines.push(if cov.total == 0 {
                "  会话行 0（空库，占比无意义）".to_string()
            } else {
                format!(
                    "  会话行 {} / 无 layout 行 {}（{:.1}%）/ 损坏或 v1 {}",
                    cov.total,
                    cov.without_layout,
                    cov.legacy_ratio().unwrap_or(0.0) * 100.0,
                    cov.unusable_layout
                )
            });
            lines.push(if cov.unusable() == 0 {
                "  [#1338 S3] 库内无不可用 layout 行：删读路径的数据侧前置满足".to_string()
            } else {
                format!(
                    "  [#1338 S3] 仍有 {} 行不可用：先跑 `crabmate backfill-layout`",
                    cov.unusable()
                )
            });
        }
        Err(e) => lines.push(format!("  [!] 无法读取会话库 {}: {e}", path.display())),
    }
    lines.push(
        "  口径: layout_meta_json 为 NULL / 空白（缺失），或坏 JSON / layout_schema_version < 2（不可用）"
            .to_string(),
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(window: u32, history: usize) -> AgentConfig {
        let mut cfg = crate::cm_config::load_config(None).expect("embedded default config");
        cfg.llm_sampling.llm_context_tokens = window;
        cfg.llm_sampling.max_tokens = 16_384;
        cfg.session_ui.max_message_history = history;
        cfg
    }

    /// 1M 窗口 + 256 条：块里必须同时出现两条线的数值，并指出条数闸先到。
    #[test]
    fn gates_block_reports_both_values_and_winner() {
        let lines = doctor_context_gates_lines(&cfg_with(1_000_000, 256)).join("\n");
        assert!(lines.contains("trigger 834332"), "{lines}");
        assert!(lines.contains("≈ 307200 token"), "{lines}");
        assert!(lines.contains("先到: 条数闸 [!]"), "{lines}");
        assert!(lines.contains("max_message_history ≥ 696"), "{lines}");
        assert!(!lines.contains("上界"), "696 可达成，不该提上界: {lines}");
    }

    /// 默认（1024 条 × 262,144 窗口）：token 闸先到，条数闸只是高位兜底。
    #[test]
    fn gates_block_reports_token_gate_winner_at_default() {
        let lines = doctor_context_gates_lines(&cfg_with(262_144, 1_024)).join("\n");
        assert!(lines.contains("先到: token 闸"), "{lines}");
        assert!(!lines.contains("[!]"), "{lines}");
    }

    /// 超大窗口 + 上界条数：建议值不可达，块里要给出替代路径。
    #[test]
    fn gates_block_flags_unreachable_suggestion() {
        let lines = doctor_context_gates_lines(&cfg_with(2_000_000, 1_024)).join("\n");
        assert!(lines.contains("先到: 条数闸 [!]"), "{lines}");
        assert!(lines.contains("上界"), "{lines}");
        assert!(lines.contains("context_token_trigger_percent"), "{lines}");
    }

    /// `llm_context_tokens = 0`：明确说明走字符预算降级，而不是静默省略整块。
    #[test]
    fn gates_block_states_disabled_budget() {
        let lines = doctor_context_gates_lines(&cfg_with(0, 1_024)).join("\n");
        assert!(lines.contains("token 预算未启用"), "{lines}");
        assert!(lines.contains("context_char_budget"), "{lines}");
    }

    /// #1347 S3b：doctor 是离线命令、没有回合，块里必须自报「预算推导，非回合实测」，
    /// 否则很容易被当成「本会话用了多少」的权威数字（issue 原验收曾这样要求过）。
    #[test]
    fn gates_block_declares_estimate_not_turn_measurement() {
        for lines in [
            doctor_context_gates_lines(&cfg_with(262_144, 1_024)).join("\n"),
            doctor_context_gates_lines(&cfg_with(0, 1_024)).join("\n"),
        ] {
            assert!(lines.contains("非回合实测"), "{lines}");
            assert!(
                lines.contains("context_trim"),
                "应指向真正的用量出口: {lines}"
            );
        }
    }

    /// 溯源块必须同时给出层序表与「谁定的」，且 bearer 只显示状态（#1342 P2）。
    #[test]
    fn config_layer_block_reports_order_and_sources() {
        use crate::config::layer_precedence::LayerTrace;

        let cfg = cfg_with(262_144, 1_024);
        let trace = LayerTrace::default();
        let lines = doctor_config_layer_lines(&cfg, &trace).join("\n");
        assert!(
            lines.contains("embedded → user_toml → env → user_data → cli"),
            "{lines}"
        );
        assert!(lines.contains("llm_context_tokens = 262144"), "{lines}");
        assert!(lines.contains("沿用内嵌默认"), "{lines}");
        let bearer_line = lines
            .lines()
            .find(|line| line.contains("web_api_bearer_token"))
            .expect("溯源块必须列出 bearer 一行");
        assert!(
            bearer_line.contains(crate::config::layer_precedence::VALUE_UNSET)
                || bearer_line.contains(crate::config::layer_precedence::SECRET_SET_HIDDEN),
            "bearer 只允许这两种展示: {bearer_line}"
        );
        // 值描述与外层括号曾叠成 `（未设置）（未覆盖（沿用内嵌默认））`——这里正面守住。
        assert!(!lines.contains("（（"), "括号不得叠: {lines}");
        assert!(!lines.contains("））"), "括号不得叠: {lines}");
    }
}
