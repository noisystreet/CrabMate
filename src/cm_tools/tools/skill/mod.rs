//! 技能工具：`skill_manage`（写）、`load_skill`（读正文）与 `read_skill_resource`（读包内资源）。
//!
//! `#1530` Step 2：`skill_manage` / 读取端原先在 `tools/` 顶层平铺，按域归位后由本模块统一声明。
//! 读取端按 Agent Skills 的渐进披露拆成两步：`load_skill` 拿 `SKILL.md` 正文与资源清单，
//! `read_skill_resource` 再按包内相对路径取配套文件。

use crate::cm_config::skills_slash::SkillSlashError;
use crate::cm_tool_result::ToolError;

pub(crate) mod manage;
pub(crate) mod read;
pub(crate) mod resource;

/// skill 解析失败一律归类为「参数/目标不合法」；只有扫描目录的 IO 失败算外部错误。
pub(crate) fn map_resolve_error(e: SkillSlashError, tool: &'static str) -> ToolError {
    match e {
        SkillSlashError::Io(msg) => ToolError::external_code(tool, format!("错误：{msg}")),
        other => ToolError::invalid_args(format!("错误：{other}")),
    }
}
