//! 诊断类子命令：`doctor` / `config`（配置检查）/ `models` / `probe`。
//!
//! 四者都不初始化会话句柄：不建工具表、不建 `ProcessHandles`、不起后台任务。

use std::env;

use crate::cm_config::cli::CliGlobals;
use crate::cm_config::cli::definitions::{ConfigCmd, ConfigSubCmd, DoctorCmd};
use crate::config;
use crate::http_client;

/// `crabmate doctor`：一页本地诊断（人读、脱敏）。
///
/// 视图选择（#1639）：默认**精简**（结论先行、≤ 15 行）；`--verbose` 全量块；
/// `--json` 机器可读（本身就是全量，与 `--verbose` 正交；两者同给时 `--json` 优先）。
pub(super) fn run_doctor(
    global: &CliGlobals,
    args: &DoctorCmd,
) -> Result<(), Box<dyn std::error::Error>> {
    let (cfg, trace) = super::config_load::load_cli_agent_config_traced(
        global.config_path.as_deref(),
        global.llm_context_tokens,
    )?;
    let ws = global.workspace.as_deref();
    if args.json {
        crate::runtime::cli_doctor_report::print_doctor_json(&cfg, ws, &trace);
    } else if args.verbose {
        crate::runtime::cli_doctor::print_doctor_report(&cfg, ws, &trace);
    } else {
        crate::runtime::cli_doctor_report::print_doctor_brief(&cfg, ws);
    }
    Ok(())
}

/// `crabmate config`：不带子命令 = 配置加载与密钥状态检查；`get` / `show` 见 [`ConfigSubCmd`]（#1640）。
pub(super) fn run_config(
    global: &CliGlobals,
    cmd: &ConfigCmd,
) -> Result<(), Box<dyn std::error::Error>> {
    match cmd.sub.as_ref() {
        None => {
            let cfg = super::config_load::load_cli_agent_config(
                global.config_path.as_deref(),
                global.llm_context_tokens,
            )?;
            println!(
                "配置检查通过：{}（纯 API，不托管 UI）",
                key_status_line(&cfg)
            );
            Ok(())
        }
        Some(ConfigSubCmd::Get(g)) => {
            let (cfg, trace) = super::config_load::load_cli_agent_config_traced(
                global.config_path.as_deref(),
                global.llm_context_tokens,
            )?;
            let ctx = crate::cm_config::written_layers::WrittenCtx {
                user_config_paths: trace.user_config_paths().to_vec(),
                cli_llm_context_tokens: global.llm_context_tokens,
            };
            crate::runtime::cli_config_report::print_config_get(&cfg, &trace, &ctx, g.key.trim())
                .map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidInput, msg).into())
        }
        Some(ConfigSubCmd::Show(s)) => {
            let (cfg, trace) = super::config_load::load_cli_agent_config_traced(
                global.config_path.as_deref(),
                global.llm_context_tokens,
            )?;
            crate::runtime::cli_config_report::print_config_show_effective(&cfg, &trace, s.json);
            Ok(())
        }
    }
}

/// `config` 那一行里的「密钥状态」短语（原 `run_dry_run` 的 `key_note`）。
fn key_status_line(cfg: &crate::cm_config::AgentConfig) -> String {
    match cfg.llm.llm_http_auth_mode {
        config::LlmHttpAuthMode::None => "llm_http_auth_mode=none（API_KEY 可选）".to_string(),
        config::LlmHttpAuthMode::Bearer => {
            let env_ok = env::var("API_KEY")
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if env_ok {
                "llm_http_auth_mode=bearer 且 API_KEY 非空".to_string()
            } else {
                "llm_http_auth_mode=bearer：当前未设置 API_KEY（对话靠 Client client_llm.api_key；models/probe 仍须环境变量）"
                    .to_string()
            }
        }
    }
}

/// `crabmate models` / `crabmate probe`：探测 `GET {api_base}/models`。
pub(super) async fn run_models_or_probe(
    global: &CliGlobals,
    probe: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = super::config_load::load_cli_agent_config(
        global.config_path.as_deref(),
        global.llm_context_tokens,
    )?;
    let api_key = super::config_load::require_api_key_for_cli_models_probe(&cfg)?;
    let client = http_client::build_shared_api_client(&cfg.llm_http_retry)?;
    if probe {
        crate::runtime::cli_doctor::run_probe_cli(&client, &cfg, api_key.trim()).await?;
    } else {
        crate::runtime::cli_doctor::run_models_cli(&client, &cfg, api_key.trim()).await?;
    }
    Ok(())
}
