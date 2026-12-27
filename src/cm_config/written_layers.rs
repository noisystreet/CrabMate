//! 「这个键是哪一层写的」——**写入侧**溯源（#1640）。
//!
//! 与 [`super::layer_precedence::LayerTrace`] 的分工：
//! - `LayerTrace` 记的是**受监视键**（5 个）在最终 [`crate::cm_config::AgentConfig`] 上「谁最后改了它」
//!   （`doctor` 的「配置层溯源」块与 `config show --effective` 用）；
//! - 这里按 [`ConfigLayer`] 顺序读各层**原始载体**（内嵌 TOML 分片 / 用户 TOML / `CM_*` /
//!   `llm_overrides.json` / CLI flag），回答「**任意** TOML 键：哪一层写过、写成什么、写在哪」。
//!
//! **不解释 `finalize()` 的派生 / 夹取**：这里给的是「写入值」，不是「生效值」；键的语义仍以
//! `docs/配置说明.md` 为准。

use std::path::PathBuf;

use serde::Serialize;

use super::assembly::EMBEDDED_SHARDS;
use super::layer_precedence::{ConfigLayer, LAYERS, SECRET_SET_HIDDEN};

/// 一次「该层写过这个键」的命中。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WrittenHit {
    /// 层标识（= [`ConfigLayer::as_str`]）。
    pub layer: &'static str,
    /// 该层的来源：内嵌分片文件名 / 配置文件路径 / `CM_*` 变量名 / `llm_overrides.json` / CLI flag。
    pub source: String,
    /// 原样值（密钥类只写「已设置（值已隐藏）」）。
    pub value: String,
}

/// 查写入层需要的外部上下文（加载阶段已解析出来的两样）。
#[derive(Debug, Clone, Default)]
pub struct WrittenCtx {
    /// user TOML 层**实际加载**的文件（[`super::layer_precedence::LayerTrace::user_config_paths`]）。
    pub user_config_paths: Vec<PathBuf>,
    /// CLI `--llm-context-tokens` 的原始值（`0` = 不覆盖）。
    pub cli_llm_context_tokens: Option<u32>,
}

/// 键是否已知（返回所属表名）；**同一套**表 = 「未知配置键」报错用的那套（不做第二份）。
pub fn classify_key(key: &str) -> Option<&'static str> {
    super::source::classify_known_toml_key(key)
}

/// 未知键的最近似候选（用的就是报错路径那条逻辑）。
#[must_use]
pub fn suggest_key(key: &str) -> Option<String> {
    super::source::suggest_known_toml_key(key)
}

/// 名字像密钥的键：只报状态，不输出值。
///
/// 特别注意 `*_tokens`（`llm_context_tokens` / `max_tokens`）是 token **数**，不是密钥——
/// 早先按 `contains("token")` 判会把它们一起隐掉（#1640 实测踩到）。
fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    if k.ends_with("_tokens") {
        return false;
    }
    ["secret", "password", "passwd", "api_key", "bearer", "token"]
        .iter()
        .any(|needle| k.contains(needle))
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// 把 TOML 值渲染成一行（密钥类只看「有没有值」）。
fn render_toml_value(key: &str, v: &toml::Value) -> String {
    let empty_str = matches!(v, toml::Value::String(s) if s.trim().is_empty());
    if is_secret_key(key) {
        return if empty_str {
            super::layer_precedence::VALUE_UNSET.to_string()
        } else {
            SECRET_SET_HIDDEN.to_string()
        };
    }
    let rendered = match v {
        toml::Value::String(s) => s.clone(),
        other => other.to_string().replace('\n', " "),
    };
    truncate_chars(&rendered, 80)
}

/// 在 TOML 文档里找 `key`：先看 `[agent]` / `[tool_registry]` 两个表，再退到顶层。
fn lookup_toml<'a>(doc: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    for table in ["agent", "tool_registry"] {
        if let Some(v) = doc.get(table).and_then(|t| t.get(key)) {
            return Some(v);
        }
    }
    doc.get(key)
}

fn embedded_hits(key: &str, hits: &mut Vec<WrittenHit>) {
    for (shard, text) in EMBEDDED_SHARDS {
        let Ok(doc) = toml::from_str::<toml::Value>(text) else {
            continue;
        };
        if let Some(v) = lookup_toml(&doc, key) {
            hits.push(WrittenHit {
                layer: ConfigLayer::Embedded.as_str(),
                source: (*shard).to_string(),
                value: render_toml_value(key, v),
            });
        }
    }
}

fn user_toml_hits(key: &str, ctx: &WrittenCtx, hits: &mut Vec<WrittenHit>) {
    for path in &ctx.user_config_paths {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let Ok(doc) = toml::from_str::<toml::Value>(&text) else {
            continue;
        };
        if let Some(v) = lookup_toml(&doc, key) {
            hits.push(WrittenHit {
                layer: ConfigLayer::UserToml.as_str(),
                source: path.display().to_string(),
                value: render_toml_value(key, v),
            });
        }
    }
}

/// user-data 层（`llm_overrides.json`）里这个键对应的字段，以及它在 JSON 里的路径。
fn user_data_slot<'a>(
    disk: &'a crate::user_data::LlmOverridesFile,
    key: &str,
) -> Option<(&'static str, &'a str)> {
    match key {
        "api_base" => disk
            .client_llm
            .api_base
            .as_deref()
            .map(|v| ("client_llm.api_base", v)),
        "model" => disk
            .client_llm
            .model
            .as_deref()
            .map(|v| ("client_llm.model", v)),
        "temperature" => disk
            .client_llm
            .temperature
            .as_deref()
            .map(|v| ("client_llm.temperature", v)),
        "llm_context_tokens" => disk
            .client_llm
            .llm_context_tokens
            .as_deref()
            .map(|v| ("client_llm.llm_context_tokens", v)),
        "executor_model" => disk
            .executor_llm
            .model
            .as_deref()
            .map(|v| ("executor_llm.model", v)),
        _ => None,
    }
}

fn user_data_hits(key: &str, hits: &mut Vec<WrittenHit>) {
    if key == "web_api_bearer_token" {
        let set = crate::user_data::read_secret_web_api_bearer()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if set {
            hits.push(WrittenHit {
                layer: ConfigLayer::UserData.as_str(),
                source: "系统钥匙串（user-data）".to_string(),
                value: SECRET_SET_HIDDEN.to_string(),
            });
        }
        return;
    }
    let disk = crate::user_data::load_llm_overrides();
    let Some((pointer, raw)) = user_data_slot(&disk, key) else {
        return;
    };
    if raw.trim().is_empty() {
        return;
    }
    hits.push(WrittenHit {
        layer: ConfigLayer::UserData.as_str(),
        source: format!(
            "{}（{pointer}）",
            crate::user_data::user_data_root()
                .join("llm_overrides.json")
                .display()
        ),
        value: if is_secret_key(key) {
            SECRET_SET_HIDDEN.to_string()
        } else {
            truncate_chars(raw, 80)
        },
    });
}

fn cli_hits(key: &str, ctx: &WrittenCtx, hits: &mut Vec<WrittenHit>) {
    if key == "llm_context_tokens"
        && let Some(v) = ctx.cli_llm_context_tokens.filter(|v| *v != 0)
    {
        hits.push(WrittenHit {
            layer: ConfigLayer::Cli.as_str(),
            source: "--llm-context-tokens".to_string(),
            value: v.to_string(),
        });
    }
}

/// `CM_*` 环境变量键的 golden（`scripts/env_override_guard.py` 守着，与代码里的覆盖点对齐）。
///
/// env 层的**键 → 变量名**用约定（`CM_` + 键名大写）+ 这张表校验：名字不在表里就不当作覆盖，
/// 免得把随手设的无关变量当成命中。**不做**「`env_overrides` 表驱动化」的大重构（follow-up）。
const ENV_OVERRIDE_KEYS: &str = include_str!("../../fixtures/env_override_keys.txt");

/// 约定：`CM_` + 键名大写，且该名在 [`ENV_OVERRIDE_KEYS`] 里。
fn env_var_for_key(key: &str) -> Option<String> {
    let cand = format!("CM_{}", key.to_ascii_uppercase());
    ENV_OVERRIDE_KEYS
        .lines()
        .any(|l| l.trim() == cand)
        .then_some(cand)
}

fn env_hits(key: &str, hits: &mut Vec<WrittenHit>) {
    let Some(var) = env_var_for_key(key) else {
        return;
    };
    let Ok(raw) = std::env::var(&var) else {
        return;
    };
    if raw.trim().is_empty() {
        return;
    }
    hits.push(WrittenHit {
        layer: ConfigLayer::Env.as_str(),
        source: var,
        value: if is_secret_key(key) {
            SECRET_SET_HIDDEN.to_string()
        } else {
            truncate_chars(raw.trim(), 80)
        },
    });
}

/// env 层「来源」文案：点名 `CM_*` 变量名（约定内的键），否则指 docs 的 `CM_*` 表。
#[must_use]
pub fn env_source(key: &str) -> String {
    env_var_for_key(key).unwrap_or_else(|| "环境变量 CM_* —— 见 docs/配置说明.md".to_string())
}

/// 逐层找 `key`（TOML 平铺键名）的写入命中；顺序 = [`LAYERS`]（低 → 高），最后一跳即「最后写它」的那层。
#[must_use]
pub fn written_hits(key: &str, ctx: &WrittenCtx) -> Vec<WrittenHit> {
    let mut hits = Vec::new();
    for layer in LAYERS {
        match layer {
            ConfigLayer::Embedded => embedded_hits(key, &mut hits),
            ConfigLayer::UserToml => user_toml_hits(key, ctx, &mut hits),
            ConfigLayer::Env => env_hits(key, &mut hits),
            ConfigLayer::UserData => user_data_hits(key, &mut hits),
            ConfigLayer::Cli => cli_hits(key, ctx, &mut hits),
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hit_reports_shard_and_value() {
        let ctx = WrittenCtx::default();
        let hits = written_hits("max_tokens", &ctx);
        assert!(
            hits.iter()
                .any(|h| h.layer == "embedded" && h.source.ends_with(".toml")),
            "内嵌层应命中外加值：{hits:?}"
        );
    }

    #[test]
    fn secret_shaped_values_are_hidden() {
        let v = toml::Value::String("super-secret".to_string());
        let rendered = render_toml_value("web_api_bearer_token", &v);
        assert_eq!(rendered, SECRET_SET_HIDDEN);
        assert!(!rendered.contains("super-secret"));
    }

    #[test]
    fn cli_hit_only_for_llm_context_tokens() {
        let ctx = WrittenCtx {
            user_config_paths: Vec::new(),
            cli_llm_context_tokens: Some(4096),
        };
        let hits = written_hits("llm_context_tokens", &ctx);
        assert!(hits.iter().any(|h| h.layer == "cli" && h.value == "4096"));
        assert!(
            written_hits("max_tokens", &ctx)
                .iter()
                .all(|h| h.layer != "cli")
        );
    }

    #[test]
    fn env_var_candidate_comes_from_the_golden_table() {
        // 约定：CM_ + 键名大写；名字不在 `fixtures/env_override_keys.txt` 里就不是覆盖。
        assert_eq!(
            env_var_for_key("llm_context_tokens").as_deref(),
            Some("CM_LLM_CONTEXT_TOKENS")
        );
        assert_eq!(
            env_var_for_key("max_tokens").as_deref(),
            Some("CM_MAX_TOKENS")
        );
        assert!(
            env_var_for_key("definitely_not_a_key").is_none(),
            "不在 golden 里的名字不算环境变量覆盖"
        );
        assert_eq!(
            env_source("llm_context_tokens"),
            "CM_LLM_CONTEXT_TOKENS",
            "来源要能点名变量名"
        );
    }

    #[test]
    fn unknown_key_is_reported_with_a_suggestion() {
        assert!(classify_key("max_tokens").is_some());
        assert!(classify_key("definitely_not_a_key").is_none());
        assert_eq!(
            suggest_key("max_token").as_deref(),
            Some("max_tokens"),
            "候选必须与「未知配置键」报错同一套"
        );
    }
}
