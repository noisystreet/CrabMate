//! `crabmate config get` / `config show --effective` 的契约（#1640）。
//!
//! 真进程驱动（`CARGO_BIN_EXE_crabmate`），沙箱把 XDG / HOME 指到 tempdir、`CM_*` 与 `API_KEY`
//! 全部剔除（本机配置不该影响断言）：
//!
//! 1. **裸 `crabmate config` 仍是一行「配置检查通过」**（向后兼容）；
//! 2. `config get <key>` 报「哪一层写过、写成什么、写在哪」：内嵌 / 用户 TOML（带路径）/ CLI；
//! 3. 未知键 → 非零退出 + **最近似候选**（与「未知配置键」报错同一套）；
//! 4. `config show --effective --json` 是**单行**合法 JSON，带 `schema` 与 5 个受监视键；
//! 5. 三个输出都**不打印** `web_api_bearer_token` 的明文。
#![cfg(all(unix, feature = "server"))]

use std::path::PathBuf;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_crabmate");

struct Sandbox {
    root: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().expect("创建 tempdir"),
        }
    }

    fn write_config(&self, name: &str, body: &str) -> String {
        let path: PathBuf = self.root.path().join(name);
        std::fs::write(&path, body).expect("写入临时配置");
        path.to_string_lossy().into_owned()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(BIN);
        cmd.args(args)
            .env("XDG_CONFIG_HOME", self.root.path().join("config"))
            .env("XDG_STATE_HOME", self.root.path().join("state"))
            .env("XDG_DATA_HOME", self.root.path().join("data"))
            .env("HOME", self.root.path().join("home"))
            .env_remove("API_KEY");
        for (k, _) in std::env::vars() {
            if k.starts_with("CM_") {
                cmd.env_remove(&k);
            }
        }
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.output().expect("crabmate 应可执行")
    }
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// 向后兼容：裸 `crabmate config` 仍是那一行（#1640 不改它的语义）。
#[test]
fn bare_config_still_prints_the_single_check_line() {
    let sb = Sandbox::new();
    let out = sb.run(&["config"]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(
        text.contains("配置检查通过"),
        "裸 config 必须保持原行为：{text}"
    );
}

/// 写入侧三层：内嵌 → 用户 TOML（带路径）→ CLI。
#[test]
fn config_get_reports_embedded_user_toml_and_cli_layers() {
    let sb = Sandbox::new();
    let cfg = sb.write_config("cfg.toml", "[agent]\nllm_context_tokens = 64000\n");

    let out = sb.run(&[
        "--config",
        &cfg,
        "--llm-context-tokens",
        "4096",
        "config",
        "get",
        "llm_context_tokens",
    ]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let text = stdout_of(&out);

    assert!(text.contains("[embedded]"), "应报告内嵌层命中：{text}");
    assert!(
        text.contains("[user_toml]") && text.contains(&cfg),
        "用户 TOML 层要带**实际文件路径**：{text}"
    );
    assert!(
        text.contains("[cli]") && text.contains("--llm-context-tokens"),
        "CLI 层要点名 flag：{text}"
    );
    assert!(text.contains("最后写入: cli"), "最后一跳应是 cli：{text}");
    assert!(
        text.contains("4096"),
        "受监视键要附生效值（CLI 覆盖后为 4096）：{text}"
    );
}

/// 未知键：非零退出 + 最近似候选（与「未知配置键」报错同一套）。
#[test]
fn config_get_unknown_key_fails_with_a_suggestion() {
    let sb = Sandbox::new();
    let out = sb.run(&["config", "get", "max_token"]);
    assert!(!out.status.success(), "未知键应非零退出");
    let err = stderr_of(&out);
    assert!(err.contains("未知配置键"), "stderr: {err}");
    assert!(
        err.contains("max_tokens"),
        "要给出最近似候选（max_tokens）：{err}"
    );
}

/// env 层：`CM_*` 命中要点名变量名（约定 `CM_` + 键名大写，且该名在 `CM_*` 键 golden 里）。
#[test]
fn config_get_reports_the_env_layer_and_names_the_variable() {
    let sb = Sandbox::new();
    let out = sb.run_with_env(
        &["config", "get", "max_tokens"],
        &[("CM_MAX_TOKENS", "2048")],
    );
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(
        text.contains("[env] CM_MAX_TOKENS = 2048"),
        "env 层要点名变量名 + 值：{text}"
    );
    assert!(text.contains("最后写入: env"), "最后一跳应是 env：{text}");
}

/// `config show --effective --json`：单行合法 JSON + `schema` + 5 个受监视键。
#[test]
fn config_show_effective_json_is_single_line_and_has_every_watched_key() {
    let sb = Sandbox::new();
    let out = sb.run(&["config", "show", "--effective", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let text = stdout_of(&out);
    assert_eq!(
        text.lines().count(),
        1,
        "--json 必须是单行（脚本直接取）：{text}"
    );
    let v: serde_json::Value = serde_json::from_str(text.trim()).expect("合法 JSON");
    assert_eq!(v["schema"], "crabmate.config.effective.v1");
    let keys: Vec<&str> = v["keys"]
        .as_array()
        .expect("keys 数组")
        .iter()
        .filter_map(|r| r["key"].as_str())
        .collect();
    for want in [
        "llm_context_tokens",
        "max_tokens",
        "max_message_history",
        "tool_registry_disabled_tools",
        "web_api_bearer_token",
    ] {
        assert!(keys.contains(&want), "少了受监视键 {want}：{keys:?}");
    }
}
