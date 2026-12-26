//! CLI 人读错误信息契约（#1637）。
//!
//! 两条只能在 `stderr` 上验的性质（真进程驱动，`CARGO_BIN_EXE_crabmate`）：
//!
//! 1. **一条错误只打印一次**——`cm_cli/config_load` 与 `main.rs` 都打过一次时，stderr 会出现两条一模一样的。
//! 2. **未知配置键给最近似候选**，默认不甩 `expected one of …` 的全量键表（`CM_VERBOSE=1` 才展开）。
#![cfg(all(unix, feature = "server"))]

use std::path::PathBuf;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_crabmate");

/// 隔离沙箱：XDG / HOME 指向 tempdir，`CM_*` 全部剔除——本机配置不应影响断言。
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

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

const TYPO_CONFIG: &str = r#"
[agent]
api_base = "https://api.example.com"
modl = "m"
"#;

/// 未知键：stderr 只出现一次，且给最近似候选、默认不展开全量键表。
#[test]
fn unknown_key_error_is_printed_once_with_a_suggestion() {
    let sb = Sandbox::new();
    let cfg = sb.write_config("typo.toml", TYPO_CONFIG);
    let out = sb.run(&["--config", &cfg, "config"]);

    assert!(!out.status.success(), "未知配置键应导致非零退出码");
    let err = stderr_of(&out);
    assert_eq!(
        err.matches("未知配置键").count(),
        1,
        "同一条错误只应打印一次；实际 stderr:\n{err}"
    );
    assert!(
        err.contains("你是不是想写 `model`"),
        "应给最近似候选:\n{err}"
    );
    assert!(
        !err.contains("expected one of"),
        "默认不应展开全量候选键表:\n{err}"
    );
}

/// `CM_VERBOSE=1` 才展开 serde 原文（含候选键表）——排查时仍拿得到。
#[test]
fn cm_verbose_expands_the_candidate_key_table() {
    let sb = Sandbox::new();
    let cfg = sb.write_config("typo.toml", TYPO_CONFIG);
    let out = sb.run_with_env(&["--config", &cfg, "config"], &[("CM_VERBOSE", "1")]);

    let err = stderr_of(&out);
    assert_eq!(
        err.matches("未知配置键").count(),
        1,
        "verbose 也只是同一条消息，不是多打一遍:\n{err}"
    );
    assert!(
        err.contains("expected one of"),
        "verbose 应展开候选键表:\n{err}"
    );
}

/// 配置文件不存在：同一条错误只出现一次（此路径此前与 `main.rs` 各打一次）。
#[test]
fn missing_config_file_is_reported_once() {
    let sb = Sandbox::new();
    let missing = sb
        .root
        .path()
        .join("nope.toml")
        .to_string_lossy()
        .into_owned();
    let out = sb.run(&["--config", &missing, "config"]);

    assert!(!out.status.success(), "配置文件不存在应导致非零退出码");
    let err = stderr_of(&out);
    assert_eq!(
        err.matches("不存在").count(),
        1,
        "同一条错误只应打印一次；实际 stderr:\n{err}"
    );
}
