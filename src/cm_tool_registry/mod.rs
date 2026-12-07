//! 工具**注册面**的中立部分（#1510 P3-3 第一批）。
//!
//! 装的是「参数类型（`param_types`）+ JSON Schema 生成（`json_schema`）」这两块
//! **零 `crate::` 依赖**的纯数据/纯函数：它们既被注册表（`specs_registry` 的
//! `builtin_tool!` 从 Args 派生 schema）用，也被各工具实现用。
//!
//! 之所以要出工具层：`cm_tools` 被上层广泛依赖，任何「谁都要用」的东西留在里面，
//! 迟早逼出反向依赖。这里两块自身零依赖，搬出来成本最低、收益明确。
//!
//! **已搬**（#1583 P1）：`args_coerce`（原 `cm_tools/tools/tool_args_coerce.rs`）——
//! 策略是纯数据，且 `impl ArgsCoercion for XArgs` 的目标类型本来就在本模块的 `param_types`，
//! 搬进来后两者同树；`cm_tools` 侧**不留**兼容别名（原 10 处引用已直连本模块，
//! 避免同一模块出现两条合法路径）。
//!
//! **已搬**（#1583 P1）：`summary_args`（原 `cm_tools/tools/tool_summary_args/`，2173 行）——
//! `impl ToolArgsSummary for XArgs` 全在 `param_types` 的 Args 上，搬进来后同树。
//! 唯一的外部依赖是 `http_fetch::args` 里那两个入参结构，按 §4.9「Args 住 `param_types`」
//! 一并归位到 `param_types::net`（`http_fetch/args.rs` 保留 `pub use` 再导出）。
//! 引用面只有 2 处（`registry_macro` 的 `summary: dynamic` 展开、`tool_specs_registry` 的 `as ts`），
//! 同样**不留**别名。
//!
//! **未搬**：`tools/tool_specs_registry/`。它经 `use super::*` 用到 `ToolSpec`
//! （定义在 `tools/runners.rs`，与 `runner_*` 实现混居），需先拆 `runners.rs` 才能干净下沉 ——
//! 属后续批次。
//! `tools/tool_args_validate/` 排在它**之后**：该模块是 spec 注册表的**消费者**
//! （`cached_params_for_tool_name` / `tool_specs` / `find_spec` / `ToolSpec` / `parse_args`），
//! 先搬会立刻触发 `cm_tool_registry ↛ crate::cm_tools` 禁边。

pub mod args_coerce;
pub mod json_schema;
pub mod param_types;
pub mod summary_args;
