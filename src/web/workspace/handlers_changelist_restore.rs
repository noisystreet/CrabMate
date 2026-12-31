//! `POST /workspace/changelog/restore`：把会话变更集里路径的 **`baseline`** 写回磁盘（issue #1655）。
//!
//! 语义（与 issue 讨论定案，见 `docs/命令行与路由.md` 的表行）：
//!
//! - **不碰 git**：直接按 `WorkspaceChangelist` 记的 `baseline` 写回；非 git 工作区同样可用。
//! - **只还原变更集里的路径**：`run_command` 之类没走 `record_mutation` 的改动不在范围内
//!   （响应里的 `residual` 用来说明「工作区里还有别的 dirty」，别把它当「已回到会话开始前」）。
//! - `baseline` 不存在（会话内新建）→ **删除**该文件；`current` 不存在（会话内删除）→ 写回基线；
//!   磁盘已等于基线（还原过）→ `skipped`（幂等）。
//! - **防过期**：`expected_revision` 必须是 `GET /workspace/changelog` 给的那份 `revision`；
//!   对不上 409 `CHANGELIST_REVISION_MISMATCH`。
//! - **要么全做要么不做**：先逐路径校验磁盘现状（必须等于记录的 `current`，或已等于 `baseline`），
//!   任何一条对不上就 409 `RESTORE_CONFLICT` 且**一个文件都不写**。
//! - **权限**：与既有工作区写路由同档（受保护 API 的 Bearer + 路径沙箱），**不**看 `permission_level`
//!   —— 那是 agent 回合的工具面（`PUT /workspace/file/raw` 先例）。

use std::sync::Arc;

use axum::extract::{Json, State};
use axum::http::StatusCode;

use super::handlers::effective_workspace_base_canonical;
use super::handlers_file_raw::{RawErr, raw_err, reject_unsafe_rel_path};
#[cfg(unix)]
use super::handlers_sync::{workspace_delete_file_sync_unix, workspace_file_write_sync_unix};
use crate::cm_api_contract::workspace::{
    WorkspaceChangelogRestoreBody, WorkspaceChangelogRestoreHunk, WorkspaceChangelogRestoreResponse,
};
use crate::web::app_state_facets::WebChangelogAppFacet;
use crate::web::normalize_client_conversation_id;
use crate::workspace::changelist::{
    ChangelistRestoreItem, WorkspaceChangelist, grouped_hunk_count, revert_hunks,
};

/// 一条路径的还原步骤（**已在校验阶段定好**；落盘阶段不再做判断）。
enum Step<'a> {
    /// 磁盘已等于基线：无需动作（幂等）。
    Skip(&'a str),
    /// 写回基线。
    Write { path: &'a str, content: &'a str },
    /// 基线不存在（会话内新建）：删掉。
    Delete(&'a str),
}

pub async fn workspace_changelist_restore_handler(
    State(facet): State<WebChangelogAppFacet>,
    Json(body): Json<WorkspaceChangelogRestoreBody>,
) -> Result<Json<WorkspaceChangelogRestoreResponse>, RawErr> {
    let cid = normalize_client_conversation_id(body.conversation_id.as_deref())
        .map_err(|msg| raw_err(StatusCode::BAD_REQUEST, "INVALID_CONVERSATION_ID", msg))?;
    ensure_single_restore_mode(&body)?;
    let scope = changelist_scope(cid.as_deref());
    {
        let cfg = facet.http.cfg.read().await;
        ensure_changelist_enabled(
            cfg.session_workspace_changelist
                .session_workspace_changelist_enabled,
        )?;
    }
    let cl = facet
        .process_handles
        .workspace_changelist_registry
        .changelist_for_scope(scope);
    let (rev, items) = cl.restore_items();
    ensure_revision(rev, body.expected_revision)?;
    let base = effective_workspace_base_canonical(&facet.http)
        .await
        .map_err(|e| {
            raw_err(
                StatusCode::BAD_REQUEST,
                "WORKSPACE_UNAVAILABLE",
                e.user_message(),
            )
        })?;
    // 两种粒度二选一（同时给已在上面的 `ensure_single_restore_mode` 拦掉）：
    // 给了 `hunks` 走 hunk 级；否则 `paths`（缺省 = 变更集里全部路径）。
    if let Some(hunks) = body.hunks.as_deref() {
        return hunk_restore(&cl, &items, &base, rev, hunks).await;
    }
    restore_whole_files(&cl, &items, &base, rev, body.paths.as_deref()).await
}

/// 整文件还原（`paths` 模式）：全量校验 → 复核 `revision` → 落盘 → 同步内存。
async fn restore_whole_files(
    cl: &Arc<WorkspaceChangelist>,
    items: &[ChangelistRestoreItem],
    base: &std::path::Path,
    rev: u64,
    paths: Option<&[String]>,
) -> Result<Json<WorkspaceChangelogRestoreResponse>, RawErr> {
    let selected = select_items(items, paths)?;
    // ① 全量校验（只读盘）：任何一条对不上 → 409，一个文件都不写。
    let steps = plan_restore(base, &selected)?;
    // 校验期间变更集若又前进（并发的写工具 / 另一个还原），**按过期处理**再走一次 409：
    // 上面比对的是旧 `current`，照旧落盘会把别人刚写的内容当「会话写的」删掉。
    ensure_revision(cl.restore_items().0, rev)?;
    // ② 落盘。
    let outcome = apply_steps(base, steps).await?;
    let touched: Vec<String> = outcome
        .restored
        .iter()
        .chain(outcome.deleted.iter())
        .cloned()
        .collect();
    let new_rev = cl.mark_restored(&touched);
    let residual = residual_paths(base, cl).await;
    Ok(Json(WorkspaceChangelogRestoreResponse {
        revision: new_rev,
        restored: outcome.restored,
        deleted: outcome.deleted,
        skipped: outcome.skipped,
        hunks_restored: Vec::new(),
        residual,
    }))
}

/// `conversation_id` → 变更集作用域（空 / 纯空白 / 缺省 → `__default__`，与 `GET /workspace/changelog` 同口径）。
///
/// `pub(crate)`：`GET /workspace/changelog/diff`（`handlers_changelist_diff.rs`）必须与它取
/// **同一个**作用域，否则「列表里看到的路径在 diff 端点查不到」。
pub(crate) fn changelist_scope(cid: Option<&str>) -> &str {
    cid.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("__default__")
}

/// `paths` 与 `hunks` 二选一（整文件还原 / 按 hunk 还原）；同时给 → 400。
///
/// 「给了个空数组」也按 400：空 `hunks` 没有任何可还原的东西，回 200 只会掩盖 Client 的 bug
/// （`paths` 的缺省语义是「全部」，而 `hunks` 没有缺省——空就是空）。
fn ensure_single_restore_mode(body: &WorkspaceChangelogRestoreBody) -> Result<(), RawErr> {
    if body.paths.is_some() && body.hunks.is_some() {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            "INVALID_RESTORE_PATHS",
            "paths 与 hunks 只能给一个（整文件还原 / 按 hunk 还原二选一）",
        ));
    }
    if body.hunks.as_ref().is_some_and(Vec::is_empty) {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            "INVALID_RESTORE_PATHS",
            "hunks 不能是空数组（整文件还原请用 paths）",
        ));
    }
    Ok(())
}

/// 变更集在配置里关掉时没有可还原 / 可看 diff 的对象 → 400（两个路由同一句话、同一个码）。
pub(crate) fn ensure_changelist_enabled(enabled: bool) -> Result<(), RawErr> {
    if enabled {
        return Ok(());
    }
    Err(raw_err(
        StatusCode::BAD_REQUEST,
        "WORKSPACE_CHANGELIST_DISABLED",
        "会话工作区变更集已在配置中关闭（session_workspace_changelist_enabled）",
    ))
}

/// 防过期：请求里的 `expected_revision` 必须等于当前 `revision`（**校验期间又前进也算**）。
fn ensure_revision(current: u64, expected: u64) -> Result<(), RawErr> {
    if current == expected {
        return Ok(());
    }
    Err(raw_err(
        StatusCode::CONFLICT,
        "CHANGELIST_REVISION_MISMATCH",
        format!(
            "变更集已变化（当前 revision={current}，请求 {expected}）：请重新 GET /workspace/changelog 后再确认"
        ),
    ))
}

/// 磁盘被改过的统一 409（整文件与 hunk 两级共用同一段文案）。
fn restore_conflict(conflicts: &[&str]) -> RawErr {
    raw_err(
        StatusCode::CONFLICT,
        "RESTORE_CONFLICT",
        format!(
            "这些文件在会话写入后被改动过（磁盘现状与记录的当前内容不符），未做任何还原：{}",
            conflicts.join(", ")
        ),
    )
}

/// 选中要还原的路径：`paths` 缺省 = 全部；给了就必须**都在变更集里**（错一个整批拒绝）。
/// 重复写的路径**去重**（`["a","a"]` 只算一条）：不然后面的 `steps` 与响应里的
/// `restored` 会各出现两次，读起来像「还原了两遍」。
fn select_items<'a>(
    items: &'a [ChangelistRestoreItem],
    paths: Option<&[String]>,
) -> Result<Vec<&'a ChangelistRestoreItem>, RawErr> {
    let Some(wanted) = paths else {
        return Ok(items.iter().collect());
    };
    let mut out: Vec<&'a ChangelistRestoreItem> = Vec::with_capacity(wanted.len());
    let mut unknown: Vec<&str> = Vec::new();
    for raw in wanted {
        let p = raw.trim();
        reject_unsafe_rel_path(p)?;
        match items.iter().find(|it| it.path == p) {
            Some(it) => {
                if !out.iter().any(|seen| seen.path == it.path) {
                    out.push(it);
                }
            }
            None => unknown.push(p),
        }
    }
    if !unknown.is_empty() {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            "INVALID_RESTORE_PATHS",
            format!("这些路径不在本会话变更集里：{}", unknown.join(", ")),
        ));
    }
    Ok(out)
}

/// 逐路径的还原步骤（**只读盘、不写盘**）：磁盘现状必须等于记录的 `current`，或已等于
/// `baseline`（幂等）。两者都不是 = 会话写入之后被改过 → 冲突，不猜。
fn plan_restore<'a>(
    base: &std::path::Path,
    items: &[&'a ChangelistRestoreItem],
) -> Result<Vec<Step<'a>>, RawErr> {
    let mut steps = Vec::with_capacity(items.len());
    let mut conflicts: Vec<&str> = Vec::new();
    for it in items {
        let disk = read_disk_text(base, &it.path);
        let step = match (&it.baseline, &it.current, disk.as_deref()) {
            // 磁盘已等于基线（含「会话新建后又被删掉」）：幂等跳过。
            (None, _, None) => Step::Skip(&it.path),
            (Some(b), _, Some(d)) if b == d => Step::Skip(&it.path),
            // 会话新建、磁盘上仍是那次写入的内容 → 删掉。
            //
            // **必须**带 `current: Some(_)`：`(None, None, Some(_))`（会话里新建又删掉、现在
            // 磁盘上又有内容）是**别人**放的，删它就是删不属于本会话的东西 → 落到下面的 `_` 判冲突。
            (None, Some(_), Some(_)) => Step::Delete(&it.path),
            // 会话改过 / 删过，且磁盘等于记录的 `current`（会话删过时两边都是 `None`）→ 写回基线。
            (Some(b), _, d) if d == it.current.as_deref() => Step::Write {
                path: &it.path,
                content: b,
            },
            // 其余 = 被外部改过（或读不出 / 非 UTF-8）：冲突，不猜。
            _ => {
                conflicts.push(it.path.as_str());
                continue;
            }
        };
        steps.push(step);
    }
    if !conflicts.is_empty() {
        return Err(restore_conflict(&conflicts));
    }
    Ok(steps)
}

struct RestoreOutcome {
    restored: Vec<String>,
    deleted: Vec<String>,
    skipped: Vec<String>,
}

async fn apply_steps(
    base: &std::path::Path,
    steps: Vec<Step<'_>>,
) -> Result<RestoreOutcome, RawErr> {
    let mut outcome = RestoreOutcome {
        restored: Vec::new(),
        deleted: Vec::new(),
        skipped: Vec::new(),
    };
    for step in steps {
        match step {
            Step::Skip(p) => outcome.skipped.push(p.to_string()),
            Step::Delete(p) => {
                let target = resolve_write(base, p)?;
                remove_one(base.to_path_buf(), target, p).await?;
                outcome.deleted.push(p.to_string());
            }
            Step::Write { path, content } => {
                let target = resolve_write(base, path)?;
                write_one(
                    base.to_path_buf(),
                    target,
                    content.as_bytes().to_vec(),
                    path,
                )
                .await?;
                outcome.restored.push(path.to_string());
            }
        }
    }
    Ok(outcome)
}

fn resolve_write(base: &std::path::Path, path: &str) -> Result<std::path::PathBuf, RawErr> {
    crate::workspace::path::resolve_web_workspace_write_path(base, path).map_err(|e| {
        let status = if e.is_policy_denied() {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::BAD_REQUEST
        };
        raw_err(status, "WORKSPACE_PATH_DENIED", e.user_message())
    })
}

/// 读磁盘现状；不存在 / 非 UTF-8 / 读失败都折成 `None`（在 `plan_restore` 里按「对不上」处理）。
///
/// 这里直接 `base.join(rel)`：`rel` 恒来自变更集（写工具写盘时已过沙箱校验），
/// 用户能传的只有 `paths` 的**选择**，且已过 `reject_unsafe_rel_path` + 「必须在变更集里」。
/// **写/删**才需要再过一遍 `resolve_web_workspace_write_path`（见 [`resolve_write`]）。
fn read_disk_text(base: &std::path::Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(base.join(rel)).ok()
}

#[cfg(unix)]
async fn write_one(
    base: std::path::PathBuf,
    target: std::path::PathBuf,
    content: Vec<u8>,
    path: &str,
) -> Result<(), RawErr> {
    let path = path.to_string();
    tokio::task::spawn_blocking(move || {
        workspace_file_write_sync_unix(base, target, content, false, false)
    })
    .await
    .map_err(|e| {
        raw_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "RESTORE_WRITE_FAILED",
            format!("还原 {path} 任务失败: {e}"),
        )
    })?
    .map_err(|e| {
        raw_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "RESTORE_WRITE_FAILED",
            format!("还原 {path} 失败: {e}"),
        )
    })
}

#[cfg(not(unix))]
async fn write_one(
    _base: std::path::PathBuf,
    target: std::path::PathBuf,
    content: Vec<u8>,
    path: &str,
) -> Result<(), RawErr> {
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| {
            raw_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RESTORE_WRITE_FAILED",
                format!("还原 {path} 创建目录失败: {e}"),
            )
        })?;
    }
    tokio::fs::write(&target, content).await.map_err(|e| {
        raw_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "RESTORE_WRITE_FAILED",
            format!("还原 {path} 失败: {e}"),
        )
    })
}

#[cfg(unix)]
async fn remove_one(
    base: std::path::PathBuf,
    target: std::path::PathBuf,
    path: &str,
) -> Result<(), RawErr> {
    let path = path.to_string();
    tokio::task::spawn_blocking(move || workspace_delete_file_sync_unix(base, target))
        .await
        .map_err(|e| {
            raw_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RESTORE_DELETE_FAILED",
                format!("删除 {path} 任务失败: {e}"),
            )
        })?
        .map_err(|msg| {
            raw_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RESTORE_DELETE_FAILED",
                format!("删除 {path} 失败: {msg}"),
            )
        })
}

#[cfg(not(unix))]
async fn remove_one(
    _base: std::path::PathBuf,
    target: std::path::PathBuf,
    path: &str,
) -> Result<(), RawErr> {
    tokio::fs::remove_file(&target).await.map_err(|e| {
        raw_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "RESTORE_DELETE_FAILED",
            format!("删除 {path} 失败: {e}"),
        )
    })
}

/// 还原后工作区里仍 dirty 的路径（best-effort：非 git 工作区 → `None`，不假装干净）。
///
/// 「**仍 dirty**」= `git status` 报的未提交改动，**去掉**变更集里的那些（它们的账已经算过了）。
/// `None` 只表示**探不到**（不是 git 或没有 `git`），Client 别把它渲染成「残留为空」。
async fn residual_paths(
    base: &std::path::Path,
    cl: &Arc<WorkspaceChangelist>,
) -> Option<Vec<String>> {
    let root = base.to_path_buf();
    let outcome = tokio::task::spawn_blocking(move || {
        super::git_projection::probe(&root, super::git_projection::UntrackedMode::Folded)
    })
    .await
    .ok()?;
    let super::git_projection::ProbeOutcome::Ok(p) = outcome else {
        return None;
    };
    let tracked: std::collections::HashSet<String> = cl.touched_paths().into_iter().collect();
    let mut out: Vec<String> = p
        .files
        .items
        .into_iter()
        .map(|f| f.path)
        .filter(|p| !tracked.contains(p))
        .collect();
    out.sort();
    out.dedup();
    Some(out)
}

/// `hunks` 模式：按 hunk 把 `baseline` 的对应片段换回 `current`，写出**混合**文件。
///
/// 校验（400 `INVALID_RESTORE_PATHS`，宁可报错也不猜）：
/// - 路径必须在本会话变更集里、且是 `modified`（`baseline` 与 `current` 都在）——
///   新建 / 删除 / 无差异的文件只能走 `paths`；
/// - 下标必须 `0..hunk_count`（[`grouped_hunk_count`] 与 `files[i].hunk_count` 同一编号）；
/// - 同一路径在 `hunks` 里出现多次 → 下标取**并集**，一次应用。
///
/// 冲突判据与整文件同口径：磁盘必须等于记录的 `current`，否则 409 且**一个文件都不写**。
async fn hunk_restore(
    cl: &Arc<WorkspaceChangelist>,
    items: &[ChangelistRestoreItem],
    base: &std::path::Path,
    rev: u64,
    wanted: &[WorkspaceChangelogRestoreHunk],
) -> Result<Json<WorkspaceChangelogRestoreResponse>, RawErr> {
    // ① 合并同一路径的下标（并集）→ 校验 → 逐条算混合内容（越界 → 400；磁盘不符 → 冲突）。
    let groups = merge_hunk_groups(items, wanted)?;
    let (steps, conflicts) = plan_hunk_steps(base, groups)?;
    if !conflicts.is_empty() {
        return Err(restore_conflict(&conflicts));
    }
    // 校验期间变更集若又前进 → 与整文件同口径按过期处理。
    ensure_revision(cl.restore_items().0, rev)?;
    // ② 落盘（逐文件写混合内容），再同步内存（`current` = 混合内容，整体 bump 一次）。
    let (updates, hunks_restored) = apply_hunk_steps(base, steps).await?;
    let new_rev = cl.commit_restore(&updates);
    let residual = residual_paths(base, cl).await;
    Ok(Json(WorkspaceChangelogRestoreResponse {
        revision: new_rev,
        restored: Vec::new(),
        deleted: Vec::new(),
        skipped: Vec::new(),
        hunks_restored,
        residual,
    }))
}

/// hunk 级还原只支持 `modified` 的文件：路径得在变更集里，且 `baseline` / `current` 都在。
fn lookup_modified<'a>(
    items: &'a [ChangelistRestoreItem],
    p: &str,
) -> Result<&'a ChangelistRestoreItem, RawErr> {
    let Some(it) = items.iter().find(|i| i.path == p) else {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            "INVALID_RESTORE_PATHS",
            format!("路径不在本会话变更集里：{p}"),
        ));
    };
    if it.baseline.is_none() || it.current.is_none() {
        return Err(raw_err(
            StatusCode::BAD_REQUEST,
            "INVALID_RESTORE_PATHS",
            format!(
                "{p} 不是 modified（会话内新建 / 删除 / 无差异）：hunk 级还原不支持，整文件还原请用 paths"
            ),
        ));
    }
    Ok(it)
}

/// hunk 还原里「要写什么」的一条（已经校验完毕）。
struct HunkStep<'a> {
    item: &'a ChangelistRestoreItem,
    indices: Vec<u32>,
    mixed: String,
}

/// 合并同一路径的下标（并集，保持首次出现顺序）并逐条校验：
/// 路径在变更集里 + 是 `modified`（[`lookup_modified`]）。
fn merge_hunk_groups<'a>(
    items: &'a [ChangelistRestoreItem],
    wanted: &[WorkspaceChangelogRestoreHunk],
) -> Result<Vec<(&'a ChangelistRestoreItem, Vec<usize>)>, RawErr> {
    let mut groups: Vec<(&ChangelistRestoreItem, Vec<usize>)> = Vec::new();
    for want in wanted {
        let p = want.path.trim();
        reject_unsafe_rel_path(p)?;
        let indices: Vec<usize> = want.indices.iter().map(|i| *i as usize).collect();
        match groups.iter_mut().find(|(it, _)| it.path == p) {
            Some((_, acc)) => acc.extend(indices),
            None => groups.push((lookup_modified(items, p)?, indices)),
        }
    }
    Ok(groups)
}

/// 逐组算混合内容并判冲突（**只读盘**）：越界 → 400；磁盘 ≠ 记录的 `current` → 进 `conflicts`。
///
/// 冲突**先判**（即便是「空 indices」这种无操作选择也要报出来），否则用户会以为挑的 hunk 打回去了。
fn plan_hunk_steps<'a>(
    base: &std::path::Path,
    groups: Vec<(&'a ChangelistRestoreItem, Vec<usize>)>,
) -> Result<(Vec<HunkStep<'a>>, Vec<&'a str>), RawErr> {
    let mut steps: Vec<HunkStep<'a>> = Vec::new();
    let mut conflicts: Vec<&str> = Vec::new();
    for (it, mut indices) in groups {
        if indices.is_empty() {
            return Err(raw_err(
                StatusCode::BAD_REQUEST,
                "INVALID_RESTORE_PATHS",
                format!("{} 的 indices 不能是空数组", it.path),
            ));
        }
        indices.sort_unstable();
        indices.dedup();
        let mixed = hunk_mixed_content(it, &indices)?;
        if read_disk_text(base, &it.path).as_deref() != it.current.as_deref() {
            conflicts.push(it.path.as_str());
            continue;
        }
        // 兜底：合法下标一定改得动内容；万一没改动（不该发生）就不写盘、也不报「已还原」。
        if it.current.as_deref() == Some(mixed.as_str()) {
            continue;
        }
        steps.push(HunkStep {
            item: it,
            indices: indices.iter().map(|i| *i as u32).collect(),
            mixed,
        });
    }
    Ok((steps, conflicts))
}

/// 一组 hunk 的混合内容；下标越界 → 400（消息里点名 `hunk_count`，Client 好重取）。
fn hunk_mixed_content(it: &ChangelistRestoreItem, indices: &[usize]) -> Result<String, RawErr> {
    let baseline = it.baseline.as_deref().unwrap_or_default();
    let current = it.current.as_deref().unwrap_or_default();
    revert_hunks(baseline, current, indices).ok_or_else(|| {
        raw_err(
            StatusCode::BAD_REQUEST,
            "INVALID_RESTORE_PATHS",
            format!(
                "{} 的 hunk 下标越界（当前 hunk_count={}）",
                it.path,
                grouped_hunk_count(baseline, current)
            ),
        )
    })
}

/// 落盘（逐文件写混合内容）→ 返回给 `commit_restore` 的 `updates` 与响应里的 `hunks_restored`。
async fn apply_hunk_steps(
    base: &std::path::Path,
    steps: Vec<HunkStep<'_>>,
) -> Result<
    (
        Vec<(String, Option<String>)>,
        Vec<WorkspaceChangelogRestoreHunk>,
    ),
    RawErr,
> {
    let mut updates: Vec<(String, Option<String>)> = Vec::with_capacity(steps.len());
    let mut hunks_restored: Vec<WorkspaceChangelogRestoreHunk> = Vec::with_capacity(steps.len());
    for step in steps {
        let target = resolve_write(base, &step.item.path)?;
        write_one(
            base.to_path_buf(),
            target,
            step.mixed.as_bytes().to_vec(),
            &step.item.path,
        )
        .await?;
        hunks_restored.push(WorkspaceChangelogRestoreHunk {
            path: step.item.path.clone(),
            indices: step.indices,
        });
        updates.push((step.item.path.clone(), Some(step.mixed)));
    }
    Ok((updates, hunks_restored))
}
