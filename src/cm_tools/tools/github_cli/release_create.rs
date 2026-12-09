//! `gh release create`（写远端 Release）。

use super::common::GhCtx;
use crate::cm_tool_result::ToolError;
use std::path::Path;

use serde_json::Value as JsonValue;

use super::common::{
    gh_allowed, push_bool_flag, push_extra_args_from_json, push_repo_arg, push_trimmed_string_flag,
    run_gh_vec, validate_pr_body, validate_release_tag, write_workspace_temp_markdown,
};

/// 已由 [`GhReleaseCreateArgs`](crate::cm_tool_registry::param_types::GhReleaseCreateArgs) 字段
/// 负责的 flag（`gh release create --help` 实测的短形式）。`-n` / `--notes` 与我们的
/// `--notes-file` 同槽，一并拒。`--generate-notes` / `--latest` / `--verify-tag` 等仍放行。
const RESERVED_EXTRA_FLAGS: [&str; 15] = [
    "-t",
    "--title",
    "-n",
    "--notes",
    "-F",
    "--notes-file",
    "-R",
    "--repo",
    "--target",
    "-d",
    "--draft",
    "-p",
    "--prerelease",
    "-w",
    "--web",
];

fn git_notes_since_last_tag(working_dir: &Path, max_commits: usize) -> Result<String, ToolError> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["describe", "--tags", "--abbrev=0"])
        .current_dir(working_dir);
    let tag_out = cmd.output().map_err(|e| {
        ToolError::external_code("gh_git_failed", format!("错误：无法执行 git: {e}"))
    })?;
    let since = if tag_out.status.success() {
        let t = String::from_utf8_lossy(&tag_out.stdout).trim().to_string();
        if t.is_empty() {
            String::new()
        } else {
            format!("{t}..HEAD")
        }
    } else {
        String::new()
    };

    let mut log_cmd = std::process::Command::new("git");
    log_cmd.current_dir(working_dir);
    log_cmd.arg("log");
    if since.is_empty() {
        log_cmd.args(["--max-count", &max_commits.to_string(), "--format=- %h %s"]);
    } else {
        log_cmd.args([
            since.as_str(),
            &format!("--max-count={max_commits}"),
            "--format=- %h %s",
        ]);
    }
    let out = log_cmd.output().map_err(|e| {
        ToolError::external_code("gh_git_failed", format!("错误：无法执行 git log: {e}"))
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(ToolError::invalid_args(format!(
            "git log 失败: {}",
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn resolve_release_notes(v: &JsonValue, working_dir: &Path) -> Result<String, ToolError> {
    let explicit = v.get("notes").and_then(|x| x.as_str()).unwrap_or("").trim();
    if !explicit.is_empty() {
        return Ok(explicit.to_string());
    }
    if !v
        .get("auto_notes")
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
    {
        return Ok(String::new());
    }
    let max = v
        .get("max_commits")
        .and_then(|x| x.as_u64())
        .unwrap_or(100)
        .clamp(1, 500) as usize;
    match git_notes_since_last_tag(working_dir, max) {
        Ok(s) if !s.is_empty() => Ok(format!("## Changes\n\n{s}")),
        Ok(_) => Ok("## Changes\n\n_无新提交._".to_string()),
        Err(e) => Ok(format!("## Changes\n\n_无法生成 notes：{e}_")),
    }
}

fn gh_release_create_build_argv(
    v: &JsonValue,
    tag: &str,
    notes_path: String,
) -> Result<Vec<String>, ToolError> {
    let mut argv = vec![
        "release".into(),
        "create".into(),
        tag.to_string(),
        "--notes-file".into(),
        notes_path,
    ];
    push_trimmed_string_flag(v, "title", "--title", &mut argv);
    push_repo_arg(v, &mut argv)?;
    push_trimmed_string_flag(v, "target", "--target", &mut argv);
    push_bool_flag(v, "draft", "--draft", &mut argv);
    push_bool_flag(v, "prerelease", "--prerelease", &mut argv);
    push_bool_flag(v, "web", "--web", &mut argv);
    push_extra_args_from_json(v, &mut argv, &RESERVED_EXTRA_FLAGS)?;
    Ok(argv)
}

/// `gh release create`（notes 经工作区临时 `--notes-file`）
pub fn gh_release_create_try(args_json: &str, ctx: &GhCtx<'_>) -> Result<String, ToolError> {
    gh_allowed(ctx.allowed_commands)?;
    let v = crate::cm_tools::tools::parse_args_json(args_json).map_err(ToolError::invalid_args)?;
    let tag = match v.get("tag").and_then(|x| x.as_str()) {
        Some(s) => s.trim(),
        None => return Err(ToolError::invalid_args("错误：缺少 tag".to_string())),
    };
    validate_release_tag(tag)?;

    let notes = resolve_release_notes(&v, ctx.working_dir)?;
    validate_pr_body(&notes)?;

    let (dir, notes_path) = write_workspace_temp_markdown(
        ctx.working_dir,
        "crabmate_release_notes.md",
        notes.as_bytes(),
        "release notes",
    )?;
    let argv = gh_release_create_build_argv(&v, tag, notes_path)?;
    let out = run_gh_vec(argv, ctx);
    drop(dir);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_tools::tools::github_cli::reject_reserved_extra;
    use serde_json::json;

    /// 钉住 `GhReleaseCreateArgs` 字段 doc 里写明的 flag 映射。
    /// 这个文件此前没有测试，而字段 doc 是模型唯一能看到的语义。
    #[test]
    fn argv_maps_documented_fields_to_flags() {
        let v = json!({
            "title": "My Release",
            "repo": "owner/repo",
            "target": "main",
            "draft": true,
            "prerelease": true,
            // `false` 不应拼出 `--web`
            "web": false
        });
        let argv =
            gh_release_create_build_argv(&v, "v0.9.1", "notes.md".into()).expect("argv 应可构造");
        assert_eq!(
            argv,
            [
                "release",
                "create",
                "v0.9.1",
                "--notes-file",
                "notes.md",
                "--title",
                "My Release",
                "-R",
                "owner/repo",
                "--target",
                "main",
                "--draft",
                "--prerelease",
            ]
        );
    }

    /// #1595：保留表要与 builder 实际发出的 flag 对齐，且确实拦得住（含短形式）。
    #[test]
    fn reserved_flags_cover_emitted_fields_and_reject_them() {
        let v = json!({
            "title": "My Release",
            "repo": "owner/repo",
            "target": "main",
            "draft": true,
            "prerelease": true,
            "web": true
        });
        let argv =
            gh_release_create_build_argv(&v, "v0.9.1", "notes.md".into()).expect("argv 应可构造");
        for f in [
            "--title",
            "--notes-file",
            "-R",
            "--target",
            "--draft",
            "--prerelease",
            "--web",
        ] {
            assert!(argv.iter().any(|a| a == f), "{f} 不在 {argv:?}");
            assert!(
                reject_reserved_extra(&[f.to_string()], &RESERVED_EXTRA_FLAGS).is_err(),
                "{f} 未列入保留表"
            );
        }
        // `--generate-notes` / `--notes-from-tag` / `--notes-start-tag` 没有对应字段，仍放行
        for ok in ["--generate-notes", "--notes-from-tag", "--notes-start-tag"] {
            assert!(
                reject_reserved_extra(&[ok.to_string()], &RESERVED_EXTRA_FLAGS).is_ok(),
                "{ok} 被误拒：长形式须精确比对，`--notes` 不能吃掉同前缀的合法旗标"
            );
        }
    }
}
