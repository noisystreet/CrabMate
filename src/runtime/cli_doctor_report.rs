//! `crabmate doctor` 的**结论**与两种非全量视图：默认精简视图（≤ 15 行，结论先行）与 `--json`。
//!
//! 块正文全部来自 [`crate::runtime::cli_doctor::doctor_block_lines`] —— 与 `--verbose`
//! 的人读打印**同源**：加块、改文案只改那一处，两边的块与键不会各自漂移。
//!
//! 判定口径（#1639）：只有**硬阻塞**才会让 `ok=false`（配置加载失败另有退出路径：CLI 直接报错退出）；
//! 能跑但会踩坑的写进 `warnings`。`--json` 里 `schema` 形状变了要换 [`DOCTOR_JSON_SCHEMA`]。

use std::path::Path;

use serde::Serialize;

use crate::AgentConfig;
use crate::config::LlmHttpAuthMode;
use crate::config::layer_precedence::LayerTrace;
use crate::runtime::cli_doctor::{
    api_key_line, bearer_token_set, doctor_block_lines, doctor_workflow_fail_count,
    resolve_workspace_dir,
};

/// `--json` 的 `schema` 取值（形状变了就换它，别悄悄加字段）。
pub const DOCTOR_JSON_SCHEMA: &str = "crabmate.doctor.v1";

/// 一条问题：`code` 稳定（脚本可判），`fix` 是一行可复制的下一步。
#[derive(Debug, Clone, Serialize)]
pub struct DoctorIssue {
    pub code: &'static str,
    pub message: String,
    pub fix: Option<String>,
}

/// 「能不能跑」的结论：**只**把硬阻塞算 blocking；`warnings` 不影响 `ok`。
#[derive(Debug, Clone, Serialize)]
pub struct DoctorVerdict {
    pub ok: bool,
    pub summary: String,
    pub blockers: Vec<DoctorIssue>,
    pub warnings: Vec<DoctorIssue>,
    pub next: Vec<String>,
}

/// 硬阻塞：不解决就起不来 / 用不了。
fn blocker_issues(cfg: &AgentConfig, ws: &Path) -> Vec<DoctorIssue> {
    let mut blockers = Vec::new();
    if cfg.web_api.web_api_require_bearer && !bearer_token_set(cfg) {
        blockers.push(DoctorIssue {
            code: "WEB_API_REQUIRE_BEARER_UNSET",
            message: "web_api_require_bearer=true 但 web_api_bearer_token 为空：serve 启动前会拒绝"
                .to_string(),
            fix: Some(
                "export CM_WEB_API_BEARER_TOKEN=…（或把 web_api_require_bearer 设为 false）"
                    .to_string(),
            ),
        });
    }
    if !ws.is_dir() {
        blockers.push(DoctorIssue {
            code: "WORKSPACE_MISSING",
            message: format!("工作区目录不存在：{}", ws.display()),
            fix: Some(format!(
                "mkdir -p {}（或用 --workspace 指向已有目录）",
                ws.display()
            )),
        });
    }
    blockers
}

/// 不影响启动、但会让人踩坑的提示。
fn warning_issues(cfg: &AgentConfig, ws: &Path) -> Vec<DoctorIssue> {
    let mut warnings = Vec::new();
    let api_key_set = std::env::var("API_KEY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if cfg.llm.llm_http_auth_mode == LlmHttpAuthMode::Bearer && !api_key_set {
        warnings.push(DoctorIssue {
            code: "API_KEY_UNSET_BEARER_MODE",
            message: "llm_http_auth_mode=bearer 且未设置 API_KEY：chat 用 Client 设置里的 client_llm.api_key，models / probe 需要环境变量 API_KEY".to_string(),
            fix: Some("export API_KEY=…（本地 Ollama 等可把 llm_http_auth_mode 设为 none）".to_string()),
        });
    }
    if !bearer_token_set(cfg) {
        warnings.push(DoctorIssue {
            code: "WEB_API_BEARER_UNSET",
            message: "未配置 Web API 共享密钥：本机 127.0.0.1 可接受，非本机部署必须配".to_string(),
            fix: Some(
                "export CM_WEB_API_BEARER_TOKEN=…（或 `crabmate web-bearer set`）".to_string(),
            ),
        });
    } else if !cfg.web_api.web_api_require_bearer {
        warnings.push(DoctorIssue {
            code: "WEB_API_REQUIRE_BEARER_OFF",
            message: "已配共享密钥但 web_api_require_bearer=false：生产建议强制".to_string(),
            fix: Some(
                "设 web_api_require_bearer=true（或 CM_WEB_API_REQUIRE_BEARER=1）".to_string(),
            ),
        });
    }
    if !cfg.web_api.web_audit_log_write_tools {
        warnings.push(DoctorIssue {
            code: "AUDIT_LOG_WRITE_TOOLS_OFF",
            message: "web_audit_log_write_tools=false：写副作用工具没有审计记录".to_string(),
            fix: Some("设 web_audit_log_write_tools=true".to_string()),
        });
    }
    let bad_wf = doctor_workflow_fail_count(ws);
    if bad_wf > 0 {
        warnings.push(DoctorIssue {
            code: "WORKFLOW_INVALID",
            message: format!(".crabmate/workflows 有 {bad_wf} 个文件校验失败"),
            fix: Some(
                "`crabmate workflow validate <file>`；明细见 crabmate doctor --verbose".to_string(),
            ),
        });
    }
    warnings
}

/// doctor 的结论（`--json` 的 `verdict`、精简视图的第一行都由它出）。
pub fn doctor_verdict(cfg: &AgentConfig, ws: &Path) -> DoctorVerdict {
    let blockers = blocker_issues(cfg, ws);
    let warnings = warning_issues(cfg, ws);
    let ok = blockers.is_empty();
    let summary = if ok {
        "能跑：serve 可启动、工作区可用".to_string()
    } else {
        format!(
            "不能跑：{} 项阻塞（{}）",
            blockers.len(),
            blockers
                .iter()
                .map(|b| b.code)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let next = if ok {
        vec![
            "crabmate serve --port 8080".to_string(),
            "curl http://127.0.0.1:8080/health".to_string(),
        ]
    } else {
        vec!["先按「修复」解阻塞；全量块看 crabmate doctor --verbose".to_string()]
    };
    DoctorVerdict {
        ok,
        summary,
        blockers,
        warnings,
        next,
    }
}

/// 默认视图（**≤ 15 行**）：第一行就是结论，其后是阻塞 / 提示与关键几行。
///
/// 不需要 `trace`：配置层溯源只在全量视图与 `--json` 的 `config_layers` 块里出现。
pub fn print_doctor_brief(cfg: &AgentConfig, workspace_cli: Option<&str>) {
    let ws = resolve_workspace_dir(cfg, workspace_cli);
    let v = doctor_verdict(cfg, &ws);
    println!(
        "CrabMate doctor {} — 结论: {}",
        env!("CARGO_PKG_VERSION"),
        v.summary
    );
    for b in &v.blockers {
        println!("  阻塞 [{}] {}", b.code, b.message);
        if let Some(fix) = &b.fix {
            println!("    修复: {fix}");
        }
    }
    // 提示最多展开 3 条：超过就把行数预算吃光（默认视图硬上限 15 行）。
    let shown = v.warnings.len().min(3);
    for w in &v.warnings[..shown] {
        println!("  提示 [{}] {}", w.code, w.message);
    }
    if v.warnings.len() > shown {
        println!(
            "  （还有 {} 条提示：crabmate doctor --verbose）",
            v.warnings.len() - shown
        );
    }
    println!(
        "  配置: api_base={} model={} llm_http_auth_mode={}",
        cfg.llm.api_base.trim(),
        cfg.llm.model.trim(),
        cfg.llm.llm_http_auth_mode.as_str()
    );
    println!("  密钥: {}", api_key_line(cfg));
    println!("  工作区: {}", ws.display());
    for n in &v.next {
        println!("  下一步: {n}");
    }
    println!("  更多: crabmate doctor --verbose（全量块） / crabmate doctor --json（机器可读）");
}

/// `--json` 的整个信封：`schema` + `verdict` + `blocks`（键与 `--verbose` 的分块一一对应）。
pub fn doctor_json(
    cfg: &AgentConfig,
    workspace_cli: Option<&str>,
    trace: &LayerTrace,
) -> serde_json::Value {
    let ws = resolve_workspace_dir(cfg, workspace_cli);
    let verdict = doctor_verdict(cfg, &ws);
    let blocks = doctor_block_lines(cfg, &ws, trace);
    let mut map = serde_json::Map::new();
    let mut order: Vec<&str> = Vec::new();
    for (id, title, lines) in &blocks {
        order.push(id);
        map.insert(
            (*id).to_string(),
            serde_json::json!({ "title": title, "lines": lines }),
        );
    }
    serde_json::json!({
        "schema": DOCTOR_JSON_SCHEMA,
        "version": env!("CARGO_PKG_VERSION"),
        "verdict": verdict,
        "block_order": order,
        "blocks": map,
    })
}

/// 打印 `--json`：**单行** JSON（`| jq` 与 CI 直接取；密钥只有「是否设置」）。
pub fn print_doctor_json(cfg: &AgentConfig, workspace_cli: Option<&str>, trace: &LayerTrace) {
    let v = doctor_json(cfg, workspace_cli, trace);
    match serde_json::to_string(&v) {
        Ok(s) => println!("{s}"),
        Err(e) => eprintln!("doctor --json 序列化失败：{e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_default() -> AgentConfig {
        crate::cm_config::load_config(None).expect("embedded default config")
    }

    /// 默认配置：bearer 未强制 ⇒ 没有阻塞，只有「未配共享密钥」之类提示。
    #[test]
    fn default_config_has_no_blocker() {
        let cfg = cfg_default();
        let ws = std::env::temp_dir();
        let v = doctor_verdict(&cfg, &ws);
        assert!(v.ok, "{:?}", v.blockers);
        assert!(v.summary.contains("能跑"), "{}", v.summary);
    }

    /// `web_api_require_bearer=true` + 空密钥 ⇒ 硬阻塞（serve 会拒启动）。
    #[test]
    fn require_bearer_without_token_is_a_blocker() {
        let mut cfg = cfg_default();
        cfg.web_api.web_api_require_bearer = true;
        cfg.web_api.web_api_bearer_token = "".to_string().into();
        let v = doctor_verdict(&cfg, &std::env::temp_dir());
        assert!(!v.ok);
        assert!(
            v.blockers
                .iter()
                .any(|b| b.code == "WEB_API_REQUIRE_BEARER_UNSET"),
            "{:?}",
            v.blockers
        );
        assert!(v.summary.contains("不能跑"), "{}", v.summary);
    }

    /// 工作区不存在 ⇒ 硬阻塞，并给出可复制的 `mkdir`。
    #[test]
    fn missing_workspace_is_a_blocker() {
        let cfg = cfg_default();
        let ws = Path::new("/nonexistent/crabmate-doctor-test");
        let v = doctor_verdict(&cfg, ws);
        assert!(
            v.blockers.iter().any(|b| b.code == "WORKSPACE_MISSING"),
            "{:?}",
            v.blockers
        );
        let fix = v
            .blockers
            .iter()
            .find(|b| b.code == "WORKSPACE_MISSING")
            .and_then(|b| b.fix.clone())
            .unwrap_or_default();
        assert!(fix.contains("mkdir -p"), "{fix}");
    }

    /// `--json` 的 `blocks` 键与 `--verbose` 的分块同源（同一个 `doctor_block_lines`）。
    #[test]
    fn json_blocks_match_verbose_block_ids() {
        let cfg = cfg_default();
        let ws = std::env::temp_dir();
        let trace = LayerTrace::default();
        let v = doctor_json(&cfg, Some(&ws.to_string_lossy()), &trace);
        let order: Vec<&str> = v["block_order"]
            .as_array()
            .expect("block_order")
            .iter()
            .filter_map(|x| x.as_str())
            .collect();
        let ids: Vec<&str> = doctor_block_lines(&cfg, &ws, &trace)
            .iter()
            .map(|(id, _, _)| *id)
            .collect();
        assert_eq!(order, ids);
        for id in &ids {
            assert!(v["blocks"][id]["lines"].is_array(), "缺少块 {id}");
        }
        assert_eq!(v["schema"], DOCTOR_JSON_SCHEMA);
        assert!(v["verdict"]["ok"].is_boolean());
    }
}
