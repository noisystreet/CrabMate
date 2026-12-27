//! `crabmate config get` / `crabmate config show --effective` 的渲染（#1640）。
//!
//! 两处数据源，**不混**：
//! - **写入侧**（`config get`，任意 TOML 键）：[`crate::cm_config::written_layers::written_hits`]
//!   —— 哪一层写过、写成什么、写在哪；
//! - **生效值**（`config show --effective`，受监视 5 键）：[`LayerTrace`] + `describe_value`
//!   —— 与 `crabmate doctor` 的「配置层溯源」块**同源**。
//!
//! 这里的「生效值」只对 `WatchedKey::ALL` 承诺（#1640 的范围决策）：任意键的生效值要 AgentConfig
//! 可反射，那是另一个 issue（先定脱敏与派生口径）。

use serde::Serialize;

use crate::cm_config::AgentConfig;
use crate::cm_config::layer_precedence::{self, ConfigLayer, LayerTrace, WatchedKey};
use crate::cm_config::written_layers::{self, WrittenCtx};

/// `config show --effective --json` 的 `schema`（形状变了就换它）。
pub const CONFIG_EFFECTIVE_SCHEMA: &str = "crabmate.config.effective.v1";

/// 受监视键的**生效值** + 来源。
#[derive(Debug, Clone, Serialize)]
pub struct EffectiveRow {
    pub key: &'static str,
    pub value: String,
    /// 最后一跳改了它的层；`null` = 没有任何层改过（沿用内嵌默认）。
    pub layer: Option<&'static str>,
    /// 该层的来源（文件路径 / `CM_*` 变量名 / `llm_overrides.json` / CLI flag / 内嵌分片）；
    /// 没有层改过时为 `null`。
    pub source: Option<String>,
}

fn cli_flag(key: WatchedKey) -> &'static str {
    match key {
        WatchedKey::LlmContextTokens => "--llm-context-tokens",
        _ => "命令行",
    }
}

/// 该层「在哪」。文案里**不放括号**：外层渲染已经是 `（最后由 X：…）`。
fn layer_source(layer: ConfigLayer, key: WatchedKey, trace: &LayerTrace) -> String {
    match layer {
        ConfigLayer::Embedded => "内嵌分片 config/*.toml".to_string(),
        ConfigLayer::UserToml => {
            let paths = trace.user_config_paths();
            if paths.is_empty() {
                "用户 TOML，未读到文件".to_string()
            } else {
                paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" + ")
            }
        }
        ConfigLayer::Env => written_layers::env_source(key.as_str()),
        ConfigLayer::UserData => format!(
            "{}/llm_overrides.json 或系统钥匙串",
            crate::user_data::user_data_root().display()
        ),
        ConfigLayer::Cli => cli_flag(key).to_string(),
    }
}

/// 受监视键的生效值行。
#[must_use]
pub fn effective_rows(cfg: &AgentConfig, trace: &LayerTrace) -> Vec<EffectiveRow> {
    WatchedKey::ALL
        .iter()
        .map(|key| {
            let layer = trace.source_of(*key);
            EffectiveRow {
                key: key.as_str(),
                value: layer_precedence::describe_value(cfg, *key),
                layer: layer.map(ConfigLayer::as_str),
                source: layer.map(|l| layer_source(l, *key, trace)),
            }
        })
        .collect()
}

/// `config show --effective`：人读若干行，或**单行** JSON（`--json`）。
pub fn print_config_show_effective(cfg: &AgentConfig, trace: &LayerTrace, json: bool) {
    let rows = effective_rows(cfg, trace);
    if json {
        let v = serde_json::json!({
            "schema": CONFIG_EFFECTIVE_SCHEMA,
            "version": env!("CARGO_PKG_VERSION"),
            "keys": rows,
        });
        match serde_json::to_string(&v) {
            Ok(s) => println!("{s}"),
            Err(e) => eprintln!("config show --json 序列化失败：{e}"),
        }
        return;
    }
    println!("受监视键的生效值与来源（与 crabmate doctor 的「配置层溯源」同源）：");
    for r in &rows {
        match (r.layer, r.source.as_deref()) {
            (Some(layer), Some(source)) => {
                println!("  {} = {}（最后由 {layer}：{source}）", r.key, r.value);
            }
            _ => println!("  {} = {}（未覆盖，沿用内嵌默认）", r.key, r.value),
        }
    }
    println!("（任意 TOML 键的写入层：crabmate config get <key>；语义见 docs/配置说明.md）");
}

/// 未知键的消息：带「最近似候选」，与「未知配置键」报错同一套（`written_layers::suggest_key`）。
fn unknown_key_message(key: &str) -> String {
    let hint = written_layers::suggest_key(key)
        .map(|h| format!("——你是不是想写 `{h}`？"))
        .unwrap_or_default();
    format!("未知配置键 `{key}`{hint}（键的语义见 docs/配置说明.md）")
}

/// 受监视键的「生效值」那一行（非受监视键返回 `None`）。
fn watched_effective_line(cfg: &AgentConfig, trace: &LayerTrace, key: &str) -> Option<String> {
    let watched = WatchedKey::from_str_exact(key)?;
    let source = match trace.source_of(watched) {
        Some(l) => format!("最后由 {}：{}", l.as_str(), layer_source(l, watched, trace)),
        None => "未覆盖，沿用内嵌默认".to_string(),
    };
    Some(format!(
        "  生效值: {}（{source}）",
        layer_precedence::describe_value(cfg, watched)
    ))
}

/// `config get <key>`：写入侧（哪层写过 / 写成什么 / 写在哪）；受监视键另附生效值。
///
/// 未知键返回 `Err(人读消息)`（调用方映射成 CLI 输入错误）。
pub fn print_config_get(
    cfg: &AgentConfig,
    trace: &LayerTrace,
    ctx: &WrittenCtx,
    key: &str,
) -> Result<(), String> {
    if key.is_empty() {
        return Err("用法：crabmate config get <key>（TOML 键名，如 max_tokens）".to_string());
    }
    let Some(table) = written_layers::classify_key(key) else {
        return Err(unknown_key_message(key));
    };
    println!("键 {key}（{table}）");
    let hits = written_layers::written_hits(key, ctx);
    if hits.is_empty() {
        println!("  写入层: 没有任何层写过它（沿用内嵌默认 / finalize 派生）");
    } else {
        println!("  写入层（低 → 高）:");
        for h in &hits {
            println!("    [{}] {} = {}", h.layer, h.source, h.value);
        }
        if let Some(last) = hits.last() {
            println!("  ⇒ 最后写入: {} · {}", last.layer, last.source);
        }
    }
    if let Some(line) = watched_effective_line(cfg, trace, key) {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_default() -> AgentConfig {
        crate::cm_config::load_config(None).expect("embedded default config")
    }

    /// 生效值行与 `doctor` 的「配置层溯源」同源：键集合 = `WatchedKey::ALL`。
    #[test]
    fn effective_rows_cover_every_watched_key() {
        let cfg = cfg_default();
        let trace = LayerTrace::default();
        let rows = effective_rows(&cfg, &trace);
        let keys: Vec<&str> = rows.iter().map(|r| r.key).collect();
        let want: Vec<&str> = WatchedKey::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(keys, want);
        assert!(
            rows.iter().all(|r| r.layer.is_none()),
            "空 trace 不该有来源层：{rows:?}"
        );
    }

    #[test]
    fn unknown_key_message_carries_a_suggestion() {
        let msg = unknown_key_message("max_token");
        assert!(msg.contains("未知配置键"), "{msg}");
        assert!(msg.contains("max_tokens"), "要有最近似候选：{msg}");
    }
}
