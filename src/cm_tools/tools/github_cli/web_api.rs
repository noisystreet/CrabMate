//! GitHub Web API 共享逻辑：结构化 JSON，供 HTTP handler 与日后 CLI/TUI 复用。

use super::check_bucket::CheckBucket;
use super::common::GhCtx;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use super::common::{
    command_formatted_exit_code, extract_stdout_from_formatted, gh_allowed, run_gh_vec,
};
use super::pr_workflow::gh_pr_checks_try;

const REPO_VIEW_FIELDS: &str = "nameWithOwner,url,defaultBranchRef";
const PR_VIEW_FIELDS: &[&str] = &[
    "number",
    "title",
    "state",
    "url",
    "headRefName",
    "baseRefName",
    "isDraft",
];

fn gh_exit_code(formatted: &str) -> Option<i32> {
    command_formatted_exit_code(formatted)
}

fn gh_tool_error(formatted: &str) -> String {
    let t = formatted.trim();
    if t.is_empty() {
        return "gh 命令失败".to_string();
    }
    let stdout = extract_stdout_from_formatted(t).trim();
    if !stdout.is_empty() {
        return stdout.to_string();
    }
    t.lines()
        .skip(1)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Web 侧「尽力取数」：`gh` 失败时退回 `Err.message` 当正文（里面仍有退出码与 stderr），
/// 让调用方按「没有数据」处理，而不是把整页拉红。
///
/// 抽出来还顺手压低了 `github_pr_checks` 的分支数（lizard CCN≤10）。
fn run_gh_vec_lenient(argv: Vec<String>, ctx: &GhCtx<'_>) -> String {
    match run_gh_vec(argv, ctx) {
        Ok(s) => s,
        Err(e) => e.message,
    }
}

/// 同上，用于 `gh_pr_checks_try`（Web 侧只取其中的 JSON 与退出码）。
fn gh_pr_checks_lenient(args_json: &str, ctx: &GhCtx<'_>) -> String {
    match gh_pr_checks_try(args_json, ctx) {
        Ok(s) => s,
        Err(e) => e.message,
    }
}

fn parse_gh_json_stdout(formatted: &str) -> Result<JsonValue, String> {
    parse_gh_json_stdout_exits(formatted, &[0])
}

/// 允许的退出码下解析 stdout JSON（`gh pr checks`：0 全过 / 1 有失败 / 8 仍有 pending）。
fn parse_gh_json_stdout_exits(formatted: &str, ok_exits: &[i32]) -> Result<JsonValue, String> {
    match gh_exit_code(formatted) {
        Some(c) if ok_exits.contains(&c) => {}
        _ => {
            if formatted.contains("不支持 `pr checks --json`") {
                return Err(
                    "本机 GitHub CLI 不支持 `gh pr checks --json`（需 ≥ 2.50）。请升级 `gh`。"
                        .to_string(),
                );
            }
            return Err(gh_tool_error(formatted));
        }
    }
    let stdout = extract_stdout_from_formatted(formatted).trim();
    if stdout.is_empty() {
        return Err("gh 未返回 JSON 输出".to_string());
    }
    serde_json::from_str(stdout).map_err(|e| format!("解析 gh JSON 失败：{e}"))
}

fn current_git_branch(working_dir: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(working_dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if branch.is_empty() || branch == "HEAD" {
        None
    } else {
        Some(branch)
    }
}

fn is_git_repo(working_dir: &Path) -> bool {
    if working_dir.join(".git").exists() {
        return true;
    }
    std::process::Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(working_dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "true")
}

fn git_remote_get_url(working_dir: &Path, remote: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["remote", "get-url", remote])
        .current_dir(working_dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

/// 常见 GitHub remote 前缀（大小写不敏感匹配；顺序即优先级）。
const GITHUB_REMOTE_PREFIXES: &[&str] = &[
    "https://github.com/",
    "https://www.github.com/",
    "git@github.com:",
    "ssh://git@github.com/",
    "ssh://github.com/",
];

/// 将常见 GitHub remote 转为浏览器可打开的 HTTPS 页与 `owner/repo`。
///
/// 支持 `https://github.com/…`、`git@github.com:…`、`ssh://git@github.com/…`。
/// 路径大小写保留自原始 remote（仅对 scheme/host 做大小写不敏感匹配）。
fn github_web_from_remote_url(raw: &str) -> Option<(String, String)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let prefix_len = GITHUB_REMOTE_PREFIXES
        .iter()
        .find(|p| lower.starts_with(**p))
        .map(|p| p.len())?;
    // 上述前缀均为 ASCII，字节长度与原串一致。
    let path = s.get(prefix_len..)?;
    let path = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
        return None;
    }
    let name = format!("{owner}/{repo}");
    let url = format!("https://github.com/{name}");
    Some((name, url))
}

fn fill_repo_from_git_remotes(working_dir: &Path, out: &mut GithubRepoContextData) {
    if out
        .url
        .as_deref()
        .map(str::trim)
        .is_some_and(|u| !u.is_empty())
    {
        return;
    }
    for remote in ["origin", "upstream"] {
        let Some(raw) = git_remote_get_url(working_dir, remote) else {
            continue;
        };
        let Some((repo, url)) = github_web_from_remote_url(&raw) else {
            continue;
        };
        if out
            .repo
            .as_deref()
            .map(str::trim)
            .is_none_or(|r| r.is_empty())
        {
            out.repo = Some(repo);
        }
        out.url = Some(url);
        return;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct GithubRepoContextData {
    pub connected: bool,
    pub is_git_repo: bool,
    pub gh_available: bool,
    pub repo: Option<String>,
    pub url: Option<String>,
    pub default_branch: Option<String>,
    pub current_branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "GithubPrCheckItem")]
pub struct GithubPrCheckItemData {
    pub name: String,
    pub state: String,
    pub bucket: Option<String>,
    pub link: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
#[schemars(rename = "GithubChecksSummary")]
pub struct GithubChecksSummaryData {
    pub total: usize,
    pub passing: usize,
    pub failing: usize,
    pub pending: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct GithubPrCurrentChecksData {
    pub pr_number: Option<u64>,
    pub pr_title: Option<String>,
    pub pr_url: Option<String>,
    pub checks: Vec<GithubPrCheckItemData>,
    pub summary: GithubChecksSummaryData,
}

fn json_str(v: &JsonValue, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn json_u64(v: &JsonValue, key: &str) -> Option<u64> {
    v.get(key).and_then(|x| x.as_u64())
}
fn summarize_checks(items: &[GithubPrCheckItemData]) -> GithubChecksSummaryData {
    let mut summary = GithubChecksSummaryData {
        total: items.len(),
        ..Default::default()
    };
    for item in items {
        // `bucket` 优先（稳定机器枚举），`state` 只作 fallback；见 `CheckBucket` 模块文档。
        match CheckBucket::of(&item.state, item.bucket.as_deref()) {
            CheckBucket::Fail => summary.failing += 1,
            CheckBucket::Pending => summary.pending += 1,
            CheckBucket::Pass => summary.passing += 1,
            // 跳过 / 取消既不算通过也不算待完成：`total` 仍计入，故 `total >= 三者之和`。
            CheckBucket::Skipping | CheckBucket::Cancel => {}
        }
    }
    summary
}

fn parse_check_items(v: &JsonValue) -> Vec<GithubPrCheckItemData> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let name = json_str(item, "name")?;
            // 两个字段各读各的：`bucket` 是稳定枚举（判定优先用它），`state` 只用于展示；
            // 之前把 `state.or(bucket)` 揉成一份，等于让易变字段当主依据（#1478 B-α）。
            let bucket = json_str(item, "bucket");
            let state = json_str(item, "state")
                .or_else(|| bucket.clone())
                .unwrap_or_else(|| "?".to_string());
            Some(GithubPrCheckItemData {
                name,
                state,
                bucket,
                link: json_str(item, "link"),
            })
        })
        .collect()
}

/// 解析当前工作区的 GitHub 仓库上下文（只读）。
///
/// `connected` 表示本机 `gh repo view` 成功（CLI 已认证）。即使未连接，仍可能从
/// `git remote`（`origin` / `upstream`）解析出可打开的仓库 HTTPS URL。
pub fn github_repo_context(ctx: &GhCtx<'_>) -> Result<GithubRepoContextData, String> {
    let gh_available = gh_allowed(ctx.allowed_commands).is_ok();
    let is_git_repo = is_git_repo(ctx.working_dir);
    let current_branch = current_git_branch(ctx.working_dir);
    let mut out = GithubRepoContextData {
        connected: false,
        is_git_repo,
        gh_available,
        current_branch,
        ..Default::default()
    };
    if !is_git_repo {
        return Ok(out);
    }
    if gh_available {
        let argv = vec![
            "repo".into(),
            "view".into(),
            "--json".into(),
            REPO_VIEW_FIELDS.into(),
        ];
        let formatted = run_gh_vec_lenient(argv, ctx);
        if let Ok(v) = parse_gh_json_stdout(&formatted) {
            out.connected = true;
            out.repo = json_str(&v, "nameWithOwner");
            out.url = json_str(&v, "url");
            out.default_branch = v.get("defaultBranchRef").and_then(|b| json_str(b, "name"));
        }
    }
    fill_repo_from_git_remotes(ctx.working_dir, &mut out);
    Ok(out)
}

/// 指定 PR（或当前分支关联 PR）的 checks。
pub fn github_pr_checks(
    ctx: &GhCtx<'_>,
    number: Option<u64>,
) -> Result<GithubPrCurrentChecksData, String> {
    gh_allowed(ctx.allowed_commands).map_err(|e| e.message)?;
    let mut out = GithubPrCurrentChecksData::default();

    let mut view_argv = vec!["pr".into(), "view".into()];
    if let Some(n) = number {
        if n == 0 || n > 999_999 {
            return Err("number 须为 1～999999".to_string());
        }
        view_argv.push(n.to_string());
    }
    view_argv.push("--json".into());
    view_argv.push(PR_VIEW_FIELDS.join(","));
    let view_formatted = run_gh_vec_lenient(view_argv, ctx);
    if gh_exit_code(&view_formatted) == Some(0)
        && let Ok(v) = parse_gh_json_stdout(&view_formatted)
    {
        out.pr_number = json_u64(&v, "number");
        out.pr_title = json_str(&v, "title");
        out.pr_url = json_str(&v, "url");
    }

    let mut checks_args = serde_json::json!({ "structured": true });
    if let Some(n) = number {
        checks_args["number"] = serde_json::json!(n);
    }
    let checks_formatted = gh_pr_checks_lenient(&checks_args.to_string(), ctx);
    let checks_v = parse_gh_json_stdout_exits(&checks_formatted, &[0, 1, 8])?;
    out.checks = parse_check_items(&checks_v);
    out.summary = summarize_checks(&out.checks);
    Ok(out)
}

/// 当前分支关联 PR 的 checks（省略 PR number 时与 `gh pr checks` 默认一致）。
pub fn github_pr_current_checks(ctx: &GhCtx<'_>) -> Result<GithubPrCurrentChecksData, String> {
    github_pr_checks(ctx, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// `Skipping` / `Cancel` 不计入 passing / pending / failing（`total` 仍计入），
    /// 且 `bucket` 优先于 `state` —— #1478 B-α 的核心语义。
    #[test]
    fn summarize_checks_counts_by_bucket_and_ignores_skips() {
        let item = |state: &str, bucket: Option<&str>, name: &str| GithubPrCheckItemData {
            name: name.to_string(),
            state: state.to_string(),
            bucket: bucket.map(str::to_string),
            link: None,
        };
        let items = vec![
            item("SUCCESS", Some("pass"), "a"),
            // state 说 SUCCESS，但 bucket 说 skipping → 以 bucket 为准，不计数。
            item("SUCCESS", Some("skipping"), "b"),
            item("NEUTRAL", None, "c"),
            item("FAILURE", Some("fail"), "d"),
            item("IN_PROGRESS", Some("pending"), "e"),
            item("CANCELLED", Some("cancel"), "f"),
        ];
        let s = summarize_checks(&items);
        assert_eq!(s.total, 6);
        assert_eq!(s.passing, 1, "只有 a");
        assert_eq!(s.failing, 1, "只有 d");
        assert_eq!(s.pending, 1, "只有 e");
        // 跳过 / 取消不进任何一档：三档之和可以小于 total。
        assert!(s.total > s.passing + s.failing + s.pending);
    }

    #[test]
    fn github_web_from_remote_url_parses_common_forms() {
        let cases = [
            (
                "https://github.com/octocat/Hello-World.git",
                "octocat/Hello-World",
                "https://github.com/octocat/Hello-World",
            ),
            (
                "git@github.com:octocat/Hello-World.git",
                "octocat/Hello-World",
                "https://github.com/octocat/Hello-World",
            ),
            (
                "ssh://git@github.com/octocat/Hello-World",
                "octocat/Hello-World",
                "https://github.com/octocat/Hello-World",
            ),
        ];
        for (raw, repo, url) in cases {
            let got = github_web_from_remote_url(raw).expect(raw);
            assert_eq!(got.0, repo, "repo for {raw}");
            assert_eq!(got.1, url, "url for {raw}");
        }
        assert!(github_web_from_remote_url("https://gitlab.com/a/b").is_none());
        assert!(github_web_from_remote_url("").is_none());
    }

    #[test]
    fn github_repo_context_treats_subdir_as_git_repo() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        if !dir.is_dir() {
            return;
        }
        let allowed = vec!["gh".to_string()];
        match github_repo_context(&GhCtx::new(65536, &allowed, &dir)) {
            Ok(ctx) => assert!(ctx.is_git_repo, "subdir inside repo should count as git"),
            Err(e) => {
                // gh CLI not installed or not authenticated; skip
                eprintln!("skipping: gh CLI unavailable ({e})");
            }
        }
    }

    #[test]
    fn github_checks_from_git_subdir_parses_structured_json() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        if !dir.is_dir() {
            return;
        }
        let allowed = vec!["gh".to_string()];
        match github_pr_current_checks(&GhCtx::new(65536, &allowed, &dir)) {
            Ok(result) => assert!(!result.checks.is_empty(), "expected CI checks from gh"),
            Err(e) => {
                // gh CLI not installed or not authenticated; skip
                eprintln!("skipping: gh CLI unavailable ({e})");
            }
        }
    }

    #[test]
    fn summarize_checks_counts_buckets() {
        let items = vec![
            GithubPrCheckItemData {
                name: "ci".into(),
                state: "SUCCESS".into(),
                bucket: None,
                link: None,
            },
            GithubPrCheckItemData {
                name: "lint".into(),
                state: "FAILURE".into(),
                bucket: None,
                link: None,
            },
            GithubPrCheckItemData {
                name: "deploy".into(),
                state: "IN_PROGRESS".into(),
                bucket: None,
                link: None,
            },
        ];
        let s = summarize_checks(&items);
        assert_eq!(s.total, 3);
        assert_eq!(s.passing, 1);
        assert_eq!(s.failing, 1);
        assert_eq!(s.pending, 1);
    }
}
