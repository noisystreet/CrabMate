//! `crabmate doctor` 的三视图契约（#1639）。
//!
//! 真进程驱动（`CARGO_BIN_EXE_crabmate`），沙箱把 XDG / HOME 指到 tempdir、`CM_*` 与 `API_KEY`
//! 全部剔除（本机配置不该影响断言）：
//!
//! 1. 默认视图**结论先行**且 **≤ 15 行**；
//! 2. `--verbose` 是**全量块**（明显更长，且带块标题）；
//! 3. `--json` 是**单行**合法 JSON，带 `schema` / `verdict` / `blocks`（键与 `--verbose` 的块同源）；
//! 4. 两个视图都**不打印** `web_api_bearer_token` 的明文。
#![cfg(all(unix, feature = "server"))]

use std::path::PathBuf;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_crabmate");

/// 默认视图的行数硬上限（#1639）：超了就是回归。
const BRIEF_MAX_LINES: usize = 15;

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
        cmd.output().expect("crabmate 应可执行")
    }
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn doctor_default_view_is_short_and_conclusion_first() {
    let sb = Sandbox::new();
    let out = sb.run(&["doctor"]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let text = stdout_of(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines.len() <= BRIEF_MAX_LINES,
        "默认视图必须 ≤ {BRIEF_MAX_LINES} 行，实际 {}：\n{text}",
        lines.len()
    );
    let first = lines.first().copied().unwrap_or_default();
    assert!(first.contains("结论"), "第一行必须是结论：{first}");
    assert!(
        first.contains("能跑") || first.contains("不能跑"),
        "第一行要给出能跑 / 不能跑：{first}"
    );
    assert!(
        text.contains("crabmate doctor --verbose") && text.contains("crabmate doctor --json"),
        "默认视图要指向另外两个视图：{text}"
    );
}

#[test]
fn doctor_verbose_prints_every_block() {
    let sb = Sandbox::new();
    let brief = stdout_of(&sb.run(&["doctor"]));
    let out = sb.run(&["doctor", "--verbose"]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let verbose = stdout_of(&out);
    assert!(
        verbose.lines().count() > brief.lines().count() + 10,
        "--verbose 应是全量块：brief {} 行 / verbose {} 行",
        brief.lines().count(),
        verbose.lines().count()
    );
    for title in [
        "【配置摘要】",
        "【工作区路径】",
        "【配置层溯源（#1342）】",
        "【上下文双闸对照（#1342）】",
    ] {
        assert!(verbose.contains(title), "--verbose 少了块 {title}");
    }
}

#[test]
fn doctor_json_is_single_line_with_verdict_and_blocks() {
    let sb = Sandbox::new();
    let out = sb.run(&["doctor", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let text = stdout_of(&out);
    assert_eq!(
        text.lines().count(),
        1,
        "--json 必须是单行（脚本直接取）：{text}"
    );
    let v: serde_json::Value = serde_json::from_str(text.trim()).expect("--json 必须是合法 JSON");
    assert_eq!(v["schema"], "crabmate.doctor.v1");
    assert!(v["verdict"]["ok"].is_boolean(), "{v}");
    assert!(v["verdict"]["summary"].is_string(), "{v}");
    assert!(v["verdict"]["blockers"].is_array(), "{v}");
    assert!(v["block_order"].is_array(), "{v}");
    assert!(
        v["blocks"]["config"]["lines"].is_array(),
        "blocks 要按块 id 给正文：{v}"
    );

    // `--json` 与 `--verbose` 同给时仍是单行 JSON（`--json` 优先，见 docs/命令行契约.md）。
    let both = stdout_of(&sb.run(&["doctor", "--json", "--verbose"]));
    assert_eq!(
        both.lines().count(),
        1,
        "--json 优先：同给时仍是单行 JSON：{both}"
    );
}

/// 两个视图都只允许「是否已设置」，**绝不**出现 bearer 明文。
#[test]
fn doctor_json_and_brief_never_leak_the_bearer_token() {
    let sb = Sandbox::new();
    let secret = "crabmate-test-secret-token-9f3a";
    let path = sb.write_config(
        "cfg.toml",
        &format!("[agent]\nweb_api_bearer_token = \"{secret}\"\n"),
    );

    let json = stdout_of(&sb.run(&["--config", &path, "doctor", "--json"]));
    assert!(
        !json.contains(secret),
        "--json 里出现了 bearer 明文：{json}"
    );

    let brief = stdout_of(&sb.run(&["--config", &path, "doctor"]));
    assert!(
        !brief.contains(secret),
        "默认视图里出现 bearer 明文：{brief}"
    );

    let verbose = stdout_of(&sb.run(&["--config", &path, "doctor", "--verbose"]));
    assert!(
        !verbose.contains(secret),
        "--verbose 里出现了 bearer 明文：{verbose}"
    );
}
