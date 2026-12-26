//! `mcp_client.*` 的 `CM_*` 覆盖。
//!
//! 文件名沿用旧名（曾同时承载已删除的 `codebase_semantic.*`）；`mcp_client` 是
//! 可选的外部工具通道，字段顺序不影响结果。

use crate::cm_config::builder::ConfigBuilder;
use crate::cm_config::env_override_apply::{apply_bool, apply_parse};

pub(super) fn apply(b: &mut ConfigBuilder) {
    mcp_client_fields(b);
}

fn mcp_client_fields(b: &mut ConfigBuilder) {
    apply_bool(&mut b.mcp_client.mcp_enabled, "CM_MCP_ENABLED");
    apply_parse(
        &mut b.mcp_client.mcp_tool_timeout_secs,
        "CM_MCP_TOOL_TIMEOUT_SECS",
    );
}
