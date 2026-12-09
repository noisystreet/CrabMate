use super::common::GhCtx;
use crate::cm_tool_result::ToolError;
use std::path::Path;

use serde_json::Value as JsonValue;

use super::common::{
    command_formatted_exit_code, extract_stderr_from_formatted, gh_allowed, push_bool_flag,
    push_extra_args_from_json, push_repo_arg, push_trimmed_string_flag, run_gh_vec,
    run_gh_vec_allow_exit, validate_pr_body, validate_pr_ref_token, validate_pr_title,
    validate_repo, write_workspace_temp_markdown,
};
use super::pr_body::build_pr_body_draft;
use super::run_ci::{
    PR_CHECKS_STRUCTURED_JSON_FIELDS, finalize_structured_pr_checks, gh_pr_checks_rejects_json_flag,
};

/// 已由 `GhPrArgs` 的 `pr create` 字段负责的 flag（`gh pr create --help` 实测短形式）。
/// `-f` / `--fill` 等没有对应字段的仍放行。
const RESERVED_PR_CREATE_FLAGS: [&str; 18] = [
    "-t",
    "--title",
    "-b",
    "--body",
    "-F",
    "--body-file",
    "-B",
    "--base",
    "-H",
    "--head",
    "-d",
    "--draft",
    "-w",
    "--web",
    "-R",
    "--repo",
    "-e",
    "--editor",
];

/// `gh pr checks` 只读，但 `--json` 决定 structured 模式的字段集、`-R` 与已校验的 `repo` 同槽。
const RESERVED_PR_CHECKS_FLAGS: [&str; 3] = ["-R", "--repo", "--json"];

fn build_pr_checks_argv(
    v: &JsonValue,
    with_structured_json: bool,
) -> Result<Vec<String>, ToolError> {
    let mut argv = vec!["pr".into(), "checks".into()];
    if let Some(r) = v.get("repo").and_then(|x| x.as_str()) {
        validate_repo(r)?;
        argv.push("-R".into());
        argv.push(r.trim().to_string());
    }
    if let Some(n) = v.get("number").and_then(|x| x.as_u64()) {
        if n == 0 || n > 999_999 {
            return Err(ToolError::invalid_args(
                "错误：number 须为 1～999999 的正整数或省略".to_string(),
            ));
        }
        argv.push(n.to_string());
    }
    if with_structured_json {
        argv.push("--json".into());
        argv.push(PR_CHECKS_STRUCTURED_JSON_FIELDS.into());
    }
    push_extra_args_from_json(v, &mut argv, &RESERVED_PR_CHECKS_FLAGS)?;
    Ok(argv)
}

fn gh_pr_checks_table_fallback(v: &JsonValue, ctx: &GhCtx<'_>) -> Result<String, ToolError> {
    let argv = build_pr_checks_argv(v, false)?;
    let table = run_gh_vec_allow_exit(argv, ctx, &[0, 1, 8])?;
    Ok(format!(
        "{}\n\n---\n提示：本机 `gh` 不支持 `pr checks --json`（需 GitHub CLI ≥ 2.50）。已回退为表格输出；请升级 `gh` 后再用 `structured: true`。\n",
        table.trim_end()
    ))
}

/// `gh pr checks`（只读）：CI 检查状态；省略 `number` 时使用当前分支关联的 PR（与 `gh` 默认一致）。
pub fn gh_pr_checks_try(args_json: &str, ctx: &GhCtx<'_>) -> Result<String, ToolError> {
    gh_allowed(ctx.allowed_commands)?;
    let v = crate::cm_tools::tools::parse_args_json(args_json).map_err(ToolError::invalid_args)?;
    let structured = v.get("structured").and_then(|x| x.as_bool()) == Some(true);
    let argv = build_pr_checks_argv(&v, structured)?;
    // `gh pr checks` 对「有检查失败」返回 1、对「仍有 pending」返回 8，stdout 仍可能是合法
    // JSON —— 这两种退出码不算工具失败，故走 `run_gh_vec_allow_exit`。
    let out = run_gh_vec_allow_exit(argv, ctx, &[0, 1, 8])?;
    if !structured {
        return Ok(out);
    }
    // `gh` < 2.50 会报 `unknown flag: --json` 并以 1 退出：这条回退表格的兼容路径要保留。
    if gh_pr_checks_rejects_json_flag(&out) {
        return gh_pr_checks_table_fallback(&v, ctx);
    }
    Ok(finalize_structured_pr_checks(out))
}

fn resolve_pr_create_body(v: &JsonValue, working_dir: &Path) -> Result<String, ToolError> {
    let auto_body = v.get("auto_body").and_then(|x| x.as_bool()).unwrap_or(true);
    match v.get("body").and_then(|x| x.as_str()) {
        Some(s) if !s.trim().is_empty() => Ok(s.to_string()),
        _ if auto_body => {
            let base = v.get("base").and_then(|x| x.as_str());
            build_pr_body_draft(working_dir, base, 30, true, true)
        }
        _ => Ok(String::new()),
    }
}

fn gh_pr_create_validate_repo_base_head(v: &JsonValue) -> Result<(), ToolError> {
    if let Some(r) = v.get("repo").and_then(|x| x.as_str()) {
        validate_repo(r)?;
    }
    if let Some(b) = v.get("base").and_then(|x| x.as_str()) {
        validate_pr_ref_token(b)?;
    }
    if let Some(h) = v.get("head").and_then(|x| x.as_str()) {
        validate_pr_ref_token(h)?;
    }
    Ok(())
}

fn gh_pr_create_build_argv(
    v: &JsonValue,
    title: &str,
    body_path_str: String,
) -> Result<Vec<String>, ToolError> {
    let mut argv = vec![
        "pr".into(),
        "create".into(),
        "--title".into(),
        title.trim().to_string(),
        "--body-file".into(),
        body_path_str,
    ];
    push_repo_arg(v, &mut argv)?;
    push_trimmed_string_flag(v, "base", "--base", &mut argv);
    push_trimmed_string_flag(v, "head", "--head", &mut argv);
    push_bool_flag(v, "draft", "--draft", &mut argv);
    push_bool_flag(v, "web", "--web", &mut argv);
    push_extra_args_from_json(v, &mut argv, &RESERVED_PR_CREATE_FLAGS)?;
    Ok(argv)
}

/// `gh pr create` 失败时对常见 GraphQL / gh 错误归类，追加可操作提示（LLM 可据此纠正后重试）。
/// 退出码 0 时原样返回；无法识别的失败也原样返回（避免误报）。
fn annotate_gh_pr_create_failure(formatted: String) -> String {
    if command_formatted_exit_code(&formatted) == Some(0) {
        return formatted;
    }
    let stderr = extract_stderr_from_formatted(&formatted).to_ascii_lowercase();
    let hint = if stderr.contains("no commits between")
        || stderr.contains("head sha can't be blank")
        || stderr.contains("base sha can't be blank")
    {
        "head 分支与 base 分支之间没有提交差异，或 head 分支尚未推送到远端。请先用 `git push -u origin <head>` 推送包含至少一个提交的分支，并确认 head/base 分支名拼写无误后再重试。"
    } else if stderr.contains("base ref must be a branch") {
        "`base` 必须是仓库中已存在的分支（如 main/master）。请确认 base 分支名拼写后再重试。"
    } else if stderr.contains("a pull request already exists") {
        "该 head 分支已有关联 PR。请改用 `gh pr view` 查看现有 PR，而非重复创建。"
    } else if stderr.contains("repository not found")
        || stderr.contains("could not resolve to a repository")
    {
        "仓库不存在或当前 `gh` 身份无权访问。请确认 `repo` 参数（owner/repo）拼写与 `gh auth status` 的权限。"
    } else {
        return formatted;
    };
    format!("{}\n\n---\n提示：{}\n", formatted.trim_end(), hint)
}

fn gh_pr_create_inputs(
    args_json: &str,
    working_dir: &Path,
) -> Result<(JsonValue, String, String), ToolError> {
    let v = crate::cm_tools::tools::parse_args_json(args_json).map_err(ToolError::invalid_args)?;
    let title = v
        .get("title")
        .and_then(|x| x.as_str())
        .ok_or_else(|| ToolError::invalid_args("错误：缺少 title".to_string()))?
        .to_string();
    validate_pr_title(&title)?;
    let body_str = resolve_pr_create_body(&v, working_dir)?;
    validate_pr_body(&body_str)?;
    gh_pr_create_validate_repo_base_head(&v)?;
    Ok((v, title, body_str))
}

/// `gh pr create`（在远端创建 PR；**写操作**）。`title` + `body` 经工作区内临时文件以 `--body-file` 传入，避免 shell 转义问题。
pub fn gh_pr_create_try(args_json: &str, ctx: &GhCtx<'_>) -> Result<String, ToolError> {
    gh_allowed(ctx.allowed_commands)?;
    let (v, title, body_str) = gh_pr_create_inputs(args_json, ctx.working_dir)?;
    // 临时文件失败的类别与文案统一由 `write_workspace_temp_markdown` 给出
    // （`gh_temp_file_failed` + 「错误：{label} …」），此处**不再**按 message 二次判类别（#1494）。
    let (dir, body_path_str) = write_workspace_temp_markdown(
        ctx.working_dir,
        "crabmate_pr_body.md",
        body_str.as_bytes(),
        "PR 正文",
    )?;
    let argv = gh_pr_create_build_argv(&v, &title, body_path_str)?;
    // 失败时仍要追加「如何自救」的提示，所以走 match 而不是 `?`。
    let out = match run_gh_vec(argv, ctx) {
        Ok(s) => s,
        Err(mut e) => {
            drop(dir);
            e.message = annotate_gh_pr_create_failure(std::mem::take(&mut e.message));
            return Err(e);
        }
    };
    drop(dir);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::annotate_gh_pr_create_failure;
    use crate::cm_tools::tools::github_cli::GhCtx;
    use crate::cm_tools::tools::github_cli::reject_reserved_extra;

    fn gh_create_err(stderr: &str) -> String {
        format!(
            "命令：gh pr create --title t --body-file /tmp/b.md --base main --head feat/x\n退出码：1\n标准错误：\n{stderr}"
        )
    }

    #[test]
    fn annotate_no_commits_between_suggests_push() {
        let raw = gh_create_err(
            "pull request create failed: GraphQL: Head sha can't be blank, Base sha can't be blank, \
             No commits between main and feat/avx-example, Base ref must be a branch (createPullRequest)",
        );
        let out = annotate_gh_pr_create_failure(raw);
        assert!(out.contains("push -u origin"), "{}", out);
        assert!(out.contains("提示"), "{}", out);
    }

    #[test]
    fn annotate_base_ref_must_be_branch() {
        let raw = gh_create_err("GraphQL: Base ref must be a branch (createPullRequest)");
        let out = annotate_gh_pr_create_failure(raw);
        assert!(out.contains("必须") && out.contains("base"), "{}", out);
    }

    #[test]
    fn annotate_pr_already_exists_points_to_view() {
        let raw = gh_create_err("a pull request already exists for feat/x (createPullRequest)");
        let out = annotate_gh_pr_create_failure(raw);
        assert!(out.contains("gh pr view"), "{}", out);
    }

    #[test]
    fn gh_pr_checks_requires_gh_in_allowlist() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = super::gh_pr_checks_try("{}", &GhCtx::new(4096, &[], dir.path()))
            .expect_err("白名单无 gh 时必须失败");
        assert_eq!(err.code, "command_not_allowed");
        assert!(err.message.contains("未包含 gh"), "{}", err.message);
    }

    #[test]
    fn annotate_repo_not_found() {
        let raw =
            gh_create_err("GraphQL: Could not resolve to a Repository with the name 'no/such'");
        let out = annotate_gh_pr_create_failure(raw);
        assert!(out.contains("仓库"), "{}", out);
    }

    #[test]
    fn annotate_bare_not_found_is_left_untouched() {
        // 裸 "not found" 不命中任何分类，避免误判为「仓库不存在」。
        let raw = gh_create_err("GraphQL: Some other thing not found (createPullRequest)");
        let out = annotate_gh_pr_create_failure(raw.clone());
        assert_eq!(out, raw);
    }

    #[test]
    fn annotate_keeps_success_output_untouched() {
        let raw =
            "命令：gh pr create --title t\n退出码：0\n标准输出：\nhttps://github.com/o/r/pull/1\n";
        let out = annotate_gh_pr_create_failure(raw.to_string());
        assert_eq!(out, raw);
    }

    #[test]
    fn annotate_leaves_unrecognized_failure_untouched() {
        let raw = gh_create_err("some unrelated error");
        let out = annotate_gh_pr_create_failure(raw.clone());
        assert_eq!(out, raw);
    }

    /// #1595：`pr create` 的保留表要与 builder 实际发出的 flag 对齐。
    #[test]
    fn pr_create_reserved_flags_cover_emitted_fields() {
        let v = serde_json::json!({
            "repo": "owner/repo",
            "base": "main",
            "head": "feat/x",
            "draft": true,
            "web": true
        });
        let argv = super::gh_pr_create_build_argv(&v, "t", "body.md".into()).expect("ok");
        for f in [
            "--title",
            "--body-file",
            "-R",
            "--base",
            "--head",
            "--draft",
            "--web",
        ] {
            assert!(argv.iter().any(|a| a == f), "{f} 不在 {argv:?}");
            assert!(
                reject_reserved_extra(&[f.to_string()], &super::RESERVED_PR_CREATE_FLAGS).is_err(),
                "{f} 未列入保留表"
            );
        }
        // `--fill` 没有对应字段，仍放行
        assert!(
            reject_reserved_extra(&["--fill".to_string()], &super::RESERVED_PR_CREATE_FLAGS)
                .is_ok()
        );
    }

    /// `structured` 模式下 `--json` 由工具发出，不能被 `extra_args` 顶掉。
    #[test]
    fn pr_checks_reserved_flags_cover_json_and_repo() {
        let v = serde_json::json!({"repo": "owner/repo", "number": 7});
        let argv = super::build_pr_checks_argv(&v, true).expect("ok");
        for f in ["-R", "--json"] {
            assert!(argv.iter().any(|a| a == f), "{f} 不在 {argv:?}");
            assert!(
                reject_reserved_extra(&[f.to_string()], &super::RESERVED_PR_CHECKS_FLAGS).is_err(),
                "{f} 未列入保留表"
            );
        }
        // `--watch` 没有对应字段，仍放行
        assert!(
            reject_reserved_extra(&["--watch".to_string()], &super::RESERVED_PR_CHECKS_FLAGS)
                .is_ok()
        );
    }
}
