//! `read_skill_resource`：按技能包内相对路径读取配套资源（Agent Skills 渐进披露的第二层）。
//!
//! `load_skill` 只返回 `SKILL.md` 正文与资源清单；`references/`、`templates/`、`assets/` 等
//! 配套文件由本工具按需读取。包根来自扫描结果（[`SkillManagedDoc::package_root`]），
//! 因此跨层覆盖后不会误读被遮蔽的低层技能；路径还会经 `canonicalize` 校验，必须仍落在包根内，
//! 拒绝绝对路径、`..` 与指向包外的符号链接。

use std::path::{Component, Path, PathBuf};

use crate::cm_config::SkillsConfigSection;
use crate::cm_config::skills::SkillManagedDoc;
use crate::cm_config::skills_slash::resolve_skill_managed_by_id;
use crate::cm_tool_result::ToolError;
use crate::cm_tools::tools::tool_param_types::ReadSkillResourceArgs;

use super::map_resolve_error;

/// 资源清单最多展示的条目数。
const RESOURCE_LIST_MAX_ITEMS: usize = 50;
/// 扫描上限：多收集 1 项，用于区分「正好达到展示上限」与「确实还有更多」。
const RESOURCE_LIST_SCAN_LIMIT: usize = RESOURCE_LIST_MAX_ITEMS + 1;
/// 资源扫描的最大目录深度（相对技能包根）。
const RESOURCE_LIST_MAX_DEPTH: usize = 3;
/// 单文件资源读取上限，避免把超大日志/二进制塞进上下文。
const MAX_RESOURCE_BYTES: u64 = 2 * 1024 * 1024;

struct PackageFile {
    rel: String,
    size: u64,
}

/// 入口：解析 id → 校验包内相对路径 → 读取文本并截断。
#[allow(clippy::result_large_err)]
pub(crate) fn read_skill_resource(
    args: ReadSkillResourceArgs,
    skills: &SkillsConfigSection,
    working_dir: &Path,
) -> Result<String, ToolError> {
    let id = args.id.trim();
    if id.is_empty() {
        return Err(ToolError::invalid_args(
            "错误：缺少 id 参数（技能可调用 id，例如 api-design）".to_string(),
        ));
    }
    let rel = args.path.trim();
    if rel.is_empty() {
        return Err(ToolError::invalid_args(
            "错误：缺少 path 参数（技能包内相对路径，例如 references/api.md）".to_string(),
        ));
    }

    let managed = resolve_package(id, skills, working_dir)?;
    let candidate = resolve_resource_target(&managed, rel)?;
    let content = read_resource_text(&candidate, rel)?;
    Ok(render_resource(id, rel, &content, skills.skills_max_chars))
}

/// 解析 id 并确认它是目录形态技能包（平铺单文件没有资源目录）。
#[allow(clippy::result_large_err)]
fn resolve_package(
    id: &str,
    skills: &SkillsConfigSection,
    working_dir: &Path,
) -> Result<SkillManagedDoc, ToolError> {
    let managed = resolve_skill_managed_by_id(skills.list_opts(working_dir), id)
        .map_err(|e| map_resolve_error(e, "read_skill_resource_io_failed"))?;
    if managed.package_root.is_none() {
        return Err(ToolError::invalid_args(format!(
            "错误：技能 `{id}` 是平铺 `*.md` 单文件，没有技能包资源目录；只能读取 `<id>/SKILL.md` 目录形态技能的资源。"
        )));
    }
    Ok(managed)
}

/// 规范化相对路径并 `canonicalize`，确保结果仍落在技能包根内。
#[allow(clippy::result_large_err)]
fn resolve_resource_target(managed: &SkillManagedDoc, rel: &str) -> Result<PathBuf, ToolError> {
    let Some(root) = managed.package_root.as_deref() else {
        return Err(ToolError::invalid_args(
            "错误：该技能没有资源目录。".to_string(),
        ));
    };
    let rel_path = normalize_rel_path(rel)?;
    let root_canon = std::fs::canonicalize(root).map_err(|e| {
        ToolError::external_code(
            "read_skill_resource_io_failed",
            format!("错误：技能包根不可访问：{e}"),
        )
    })?;
    let candidate = std::fs::canonicalize(root.join(&rel_path)).map_err(|e| {
        ToolError::invalid_args(format!(
            "错误：技能包内不存在资源 `{rel}`（{e}）。\n\n{}",
            render_package_listing(managed)
        ))
    })?;
    if !candidate.starts_with(&root_canon) {
        return Err(ToolError::invalid_args(format!(
            "错误：资源 `{rel}` 指向技能包之外，已拒绝。"
        )));
    }
    Ok(candidate)
}

/// 读取前校验普通文件与体积上限；非 UTF-8 文本单独报错。
#[allow(clippy::result_large_err)]
fn read_resource_text(candidate: &Path, rel: &str) -> Result<String, ToolError> {
    let meta = std::fs::metadata(candidate).map_err(|e| {
        ToolError::external_code(
            "read_skill_resource_io_failed",
            format!("错误：读取资源 `{rel}` 元信息失败：{e}"),
        )
    })?;
    if !meta.is_file() {
        return Err(ToolError::invalid_args(format!(
            "错误：`{rel}` 不是普通文件，无法作为技能资源读取。"
        )));
    }
    if meta.len() > MAX_RESOURCE_BYTES {
        return Err(ToolError::invalid_args(format!(
            "错误：资源 `{rel}` 过大（{} 字节，上限 {MAX_RESOURCE_BYTES} 字节）。",
            meta.len()
        )));
    }
    std::fs::read_to_string(candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData {
            ToolError::invalid_args(format!(
                "错误：资源 `{rel}` 不是 UTF-8 文本，无法作为技能资源读取。"
            ))
        } else {
            ToolError::external_code(
                "read_skill_resource_io_failed",
                format!("错误：读取资源 `{rel}` 失败：{e}"),
            )
        }
    })
}

/// 只接受包内相对路径：拒绝绝对路径与 `..`（含 `a/../../b`）。
#[allow(clippy::result_large_err)]
fn normalize_rel_path(rel: &str) -> Result<PathBuf, ToolError> {
    let path = Path::new(rel);
    if path.is_absolute() {
        return Err(ToolError::invalid_args(format!(
            "错误：path 必须是技能包内相对路径，不接受绝对路径：`{rel}`"
        )));
    }
    let mut normalized = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(ToolError::invalid_args(format!(
                    "错误：path 不得包含 `..`：`{rel}`"
                )));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(ToolError::invalid_args(format!(
                    "错误：path 必须是技能包内相对路径：`{rel}`"
                )));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(ToolError::invalid_args(
            "错误：path 为空（应指向技能包内文件，例如 references/api.md）".to_string(),
        ));
    }
    Ok(normalized)
}

/// 渲染技能包资源清单；平铺单文件技能显式说明没有资源目录。
pub(crate) fn render_package_listing(managed: &SkillManagedDoc) -> String {
    let Some(root) = managed.package_root.as_deref() else {
        return "技能包资源：无（平铺 `*.md` 单文件技能没有资源目录，`read_skill_resource` 不可用）。"
            .to_string();
    };
    let files = match list_package_files(root) {
        Ok(files) => files,
        Err(e) => {
            return format!("技能包资源：无法列出资源目录（{e}），请检查目录权限后重试。");
        }
    };
    let mut out = String::from("技能包资源（相对技能包根，供 `read_skill_resource` 读取）：");
    if files.is_empty() {
        out.push_str("\n- （无附属资源文件）");
        return out;
    }
    let truncated = files.len() > RESOURCE_LIST_MAX_ITEMS;
    for file in files.iter().take(RESOURCE_LIST_MAX_ITEMS) {
        out.push_str(&format!("\n- `{}`（{} 字节）", file.rel, file.size));
    }
    if truncated {
        out.push_str(&format!(
            "\n- …（仅展示前 {RESOURCE_LIST_MAX_ITEMS} 项，还有更多）"
        ));
    }
    out.push_str("\n\n用 `read_skill_resource`（id + path）读取上述资源。");
    out
}

fn list_package_files(root: &Path) -> std::io::Result<Vec<PackageFile>> {
    let mut out = Vec::new();
    collect_package_files(root, root, 0, &mut out)?;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

fn collect_package_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<PackageFile>,
) -> std::io::Result<()> {
    if out.len() >= RESOURCE_LIST_SCAN_LIMIT {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir)?;
    let mut entries: Vec<_> = entries.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if out.len() >= RESOURCE_LIST_SCAN_LIMIT {
            break;
        }
        push_package_entry(root, entry, depth, out)?;
    }
    Ok(())
}

fn push_package_entry(
    root: &Path,
    entry: std::fs::DirEntry,
    depth: usize,
    out: &mut Vec<PackageFile>,
) -> std::io::Result<()> {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    if name.starts_with('.') {
        return Ok(());
    }
    let file_type = entry.file_type()?;
    if file_type.is_symlink() {
        return Ok(());
    }
    let path = entry.path();
    if file_type.is_dir() {
        if depth < RESOURCE_LIST_MAX_DEPTH {
            collect_package_files(root, &path, depth + 1, out)?;
        }
        return Ok(());
    }
    if !file_type.is_file() {
        return Ok(());
    }
    if depth == 0 && name.eq_ignore_ascii_case("SKILL.md") {
        return Ok(());
    }
    let rel = path
        .strip_prefix(root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
    out.push(PackageFile { rel, size });
    Ok(())
}

fn render_resource(id: &str, rel: &str, content: &str, max_chars: usize) -> String {
    let out = format!("技能资源：{id} / `{rel}`\n\n---\n\n{}", content.trim());
    if out.chars().count() <= max_chars {
        return out;
    }
    let mut truncated = crate::cm_config::text_util::truncate_str_to_max_chars(&out, max_chars);
    truncated.push_str(
        "\n\n[提示] 资源内容已按 skills_max_chars 截断。后续不得假定未出现在本结果中的内容。",
    );
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_file(dir: &Path, rel: &str, body: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(body.as_bytes()).unwrap();
    }

    fn skills_section(max_chars: usize) -> SkillsConfigSection {
        let mut s: SkillsConfigSection =
            crate::cm_config::load_config_test_env::without_cm_env_overrides(|| {
                crate::cm_config::load_config(None).expect("embed default")
            })
            .skills;
        s.skills_dir = ".crabmate/skills".to_string();
        s.skills_user_dir = String::new();
        s.skills_system_dir = String::new();
        s.skills_max_chars = max_chars;
        s
    }

    fn set_up_package(dir: &Path) {
        write_file(
            dir,
            ".crabmate/skills/api-design/SKILL.md",
            "---\nname: api-design\n---\nbody\n",
        );
        write_file(
            dir,
            ".crabmate/skills/api-design/references/api.md",
            "# API reference\n",
        );
    }

    fn args(id: &str, path: &str) -> ReadSkillResourceArgs {
        ReadSkillResourceArgs {
            id: id.to_string(),
            path: path.to_string(),
        }
    }

    #[test]
    fn reads_resource_under_package_root() {
        let tmp = tempfile::tempdir().unwrap();
        set_up_package(tmp.path());
        let out = read_skill_resource(
            args("api-design", "references/api.md"),
            &skills_section(32_000),
            tmp.path(),
        )
        .expect("应读到资源");
        assert!(out.contains("# API reference"), "应含资源正文：{out}");
    }

    #[test]
    fn rejects_parent_dir_and_absolute_paths() {
        let tmp = tempfile::tempdir().unwrap();
        set_up_package(tmp.path());
        let section = skills_section(32_000);
        for bad in ["../SKILL.md", "references/../../SKILL.md", "/etc/passwd"] {
            let err =
                read_skill_resource(args("api-design", bad), &section, tmp.path()).unwrap_err();
            assert!(
                err.to_string().contains("path"),
                "`{bad}` 应被路径校验拒绝：{err}"
            );
        }
    }

    #[test]
    fn flat_skill_has_no_resource_directory() {
        let tmp = tempfile::tempdir().unwrap();
        write_file(
            tmp.path(),
            ".crabmate/skills/flat.md",
            "---\nname: flat\n---\nbody\n",
        );
        let err = read_skill_resource(
            args("flat", "references/api.md"),
            &skills_section(32_000),
            tmp.path(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("平铺"),
            "应说明平铺无资源目录：{err}"
        );
    }

    #[test]
    fn missing_resource_lists_package_files() {
        let tmp = tempfile::tempdir().unwrap();
        set_up_package(tmp.path());
        let err = read_skill_resource(
            args("api-design", "references/nope.md"),
            &skills_section(32_000),
            tmp.path(),
        )
        .unwrap_err();
        // `Display` 只取首行；完整清单在 `message` 正文里。
        let msg = &err.message;
        assert!(msg.contains("不存在资源"), "应提示不存在：{msg}");
        assert!(
            msg.contains("references/api.md"),
            "应附带包内资源清单帮助自愈：{msg}"
        );
    }

    #[test]
    fn truncates_long_resource() {
        let tmp = tempfile::tempdir().unwrap();
        set_up_package(tmp.path());
        write_file(
            tmp.path(),
            ".crabmate/skills/api-design/references/big.md",
            &"y".repeat(4_000),
        );
        let out = read_skill_resource(
            args("api-design", "references/big.md"),
            &skills_section(1_024),
            tmp.path(),
        )
        .unwrap();
        assert!(out.chars().count() < 4_000, "应被截断");
        assert!(out.contains("skills_max_chars"), "应带截断提示");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escaping_package_root() {
        let tmp = tempfile::tempdir().unwrap();
        set_up_package(tmp.path());
        write_file(tmp.path(), "outside/secret.md", "secret\n");
        let link = tmp.path().join(".crabmate/skills/api-design/leak.md");
        std::os::unix::fs::symlink(tmp.path().join("outside/secret.md"), &link).unwrap();

        let err = read_skill_resource(
            args("api-design", "leak.md"),
            &skills_section(32_000),
            tmp.path(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("技能包之外"),
            "指向包外的符号链接应被拒绝：{err}"
        );
    }

    #[test]
    fn shadowed_lower_layer_package_is_not_read() {
        let workspace = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        write_file(
            user.path(),
            "api-design/SKILL.md",
            "---\nname: api-design\n---\nuser body\n",
        );
        write_file(
            user.path(),
            "api-design/references/shared.md",
            "USER_LAYER\n",
        );
        set_up_package(workspace.path());
        write_file(
            workspace.path(),
            ".crabmate/skills/api-design/references/shared.md",
            "WORKSPACE_LAYER\n",
        );
        let mut skills = skills_section(32_000);
        skills.skills_user_dir = user.path().to_string_lossy().into_owned();

        let out = read_skill_resource(
            args("api-design", "references/shared.md"),
            &skills,
            workspace.path(),
        )
        .expect("应读到工作区层的资源");
        assert!(
            out.contains("WORKSPACE_LAYER"),
            "应读取工作区生效的技能包：{out}"
        );
        assert!(
            !out.contains("USER_LAYER"),
            "不应读取被遮蔽的用户层技能包：{out}"
        );
    }

    fn managed_doc(root: &Path) -> SkillManagedDoc {
        use crate::cm_config::skills::{SkillDoc, SkillLayer};
        SkillManagedDoc {
            layer: SkillLayer::Workspace,
            abs_path: root.join("SKILL.md"),
            package_root: Some(root.to_path_buf()),
            doc: SkillDoc {
                display_path: "api-design/SKILL.md".to_string(),
                content: String::new(),
                name: None,
                description: None,
            },
        }
    }

    #[test]
    fn exactly_max_resources_are_not_marked_truncated() {
        let pkg = tempfile::tempdir().unwrap();
        for i in 0..RESOURCE_LIST_MAX_ITEMS {
            write_file(pkg.path(), &format!("references/r{i:02}.md"), "x");
        }
        let out = render_package_listing(&managed_doc(pkg.path()));
        assert!(
            !out.contains("仅展示前"),
            "恰好 {RESOURCE_LIST_MAX_ITEMS} 项时不应提示截断：{out}"
        );
    }

    #[test]
    fn over_max_resources_are_marked_truncated() {
        let pkg = tempfile::tempdir().unwrap();
        for i in 0..RESOURCE_LIST_SCAN_LIMIT {
            write_file(pkg.path(), &format!("references/r{i:02}.md"), "x");
        }
        let out = render_package_listing(&managed_doc(pkg.path()));
        assert!(out.contains("仅展示前"), "超过上限时应提示截断：{out}");
        assert!(!out.contains("r50"), "第 51 项不应出现在清单里：{out}");
    }
}
