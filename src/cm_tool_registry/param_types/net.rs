//! 网络类工具的入参类型（`http_fetch` / `http_request`）。
//!
//! #1583 P1：这两个结构原本落在 `cm_tools/tools/http_fetch/args.rs`，但那里同时住着
//! 依赖 `reqwest` 的解析逻辑（`FetchMethod` / `RequestMethod` / `parse_*`）。按 `AGENTS.md` §4.9
//! 「Args 与 spec 同源、Args 类型住 `param_types/`」的约定，纯 `Deserialize + JsonSchema`
//! 的入参结构归位到这里；`http_fetch/args.rs` 侧保留 `pub use` 再导出，既有路径不变。
//!
//! 归位的直接收益：`summary_args` 里为这两个 Args 写的 `impl ToolArgsSummary` 不再需要
//! 反向引用工具层（那会让 `cm_tool_registry ↛ crate::cm_tools` 的禁边报错）。

use schemars::JsonSchema;
use serde::Deserialize;

/// `http_fetch` 工具入参（与发给模型的 `parameters` 同源，见 `tool_specs_registry` 中 `schema_of::<HttpFetchArgs>`）。
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HttpFetchArgs {
    /// 完整 http(s) URL
    pub url: String,
    /// `GET` / `HEAD`（大小写均可），默认 `GET`
    pub method: Option<String>,
    /// `raw`（默认）或 `html_text` 等
    pub text_format: Option<String>,
}

/// `http_request` 工具入参。
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HttpRequestArgs {
    pub url: String,
    pub method: String,
    /// 可选 JSON 请求体
    pub json_body: Option<serde_json::Value>,
    pub text_format: Option<String>,
}
