//! 查询与记录回收：`ls` / `status` / `logs` / `prune`。
//!
//! 从 [`super::ops`] 拆出（#1213）：那里已逼近 920 行的文件上限，而磁盘回收
//! （`gc` / 日志轮转 / 流式 tail）还要继续往里加东西。本模块只「读记录 + 观测
//! 进程 + 删记录」，不 spawn、不发信号 —— 因此不与启动编排共享任何可变状态。
//!
//! 「哪些条目可以清」的判据仍只有一处来源：[`probe::Observed::is_prunable`] 决定
//! 状态集合，[`guard::live_process_reason`] 决定活进程豁免。`gc` 复用同一组。

use super::CtlError;
use super::guard;
use super::logio;
use super::ops::Ctx;
use super::paths;
use super::probe::{self, Observed, Probe};
use super::record::{self, InstanceRecord};

/// 用子 serve 运行期落盘的绑定值覆盖状态记录里的启动值。
///
/// 绑定文件只在 `POST /workspace` 成功后写入，因此它一定比记录里的启动值新；只要文件
/// 存在就以它为准（空串复位也覆盖）。`ls` / `status` 据此显示实际绑定，`restart` 与
/// `supervise` 据此重建启动规格；声明显式写了 workspace 时仍由声明优先。
pub(crate) fn with_runtime_workspace(ctx: &Ctx, mut rec: InstanceRecord) -> InstanceRecord {
    if let Ok(home) = ctx.paths.instance_home_checked(&rec.name)
        && let Some(bound) = record::read_workspace_binding(&home)
    {
        rec.workspace = Some(bound);
    }
    rec
}

/// 列出全部实例（含派生观测态）。
pub fn ls(ctx: &Ctx) -> Result<Vec<(InstanceRecord, Probe)>, CtlError> {
    let mut out = Vec::new();
    for path in ctx.paths.all_record_paths()? {
        let rec = match record::read_optional(&path) {
            Ok(Some(r)) => r,
            // 坏记录不应让整个 ls 失败
            Ok(None) | Err(_) => continue,
        };
        let rec = with_runtime_workspace(ctx, rec);
        let p = probe::observe(&rec);
        out.push((rec, p));
    }
    out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    Ok(out)
}

/// 单实例详情。
pub fn status(ctx: &Ctx, name: &str) -> Result<(InstanceRecord, Probe), CtlError> {
    paths::validate_name(name)?;
    let path = ctx.record_path(name)?;
    let rec = with_runtime_workspace(ctx, record::read_required(&path)?);
    let p = probe::observe(&rec);
    Ok((rec, p))
}

/// 读日志尾部。
///
/// 走 [`logio::tail_with_rotated`]：只读尾巴（不再整份加载），并在刚轮转过
/// 时用 `<name>.log.1` 补齐行数 —— 轮转不该让 `logs -n 200` 只剩两行。
pub fn logs(ctx: &Ctx, name: &str, tail: usize) -> Result<String, CtlError> {
    paths::validate_name(name)?;
    let path = ctx.paths.log_path(name);
    match logio::tail_with_rotated(&path, tail) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(CtlError::general(
            "log_not_found",
            format!("实例 {name} 尚无日志文件：{}", path.display()),
        )),
        Err(e) => Err(CtlError::general(
            "log_unreadable",
            format!("读取日志失败 {}：{e}", path.display()),
        )),
    }
}

/// `prune` 的单条结果（既可能是「已清」，也可能是「有意跳过」）。
#[derive(Debug, Clone)]
pub struct PruneItem {
    pub name: String,
    pub observed: Observed,
    /// `Some(原因)` = 有意跳过：记录指向的进程还活着，删掉它等于放生孤儿。
    pub refused: Option<String>,
}

/// 清理 stale / 已退出 / 失败的记录。
///
/// `force` 之外，指向**仍存活且身份校验通过**的进程的记录一律跳过 —— 见
/// [`guard`]：`Observed::Stale` 同时盖住「PID 被复用」与「进程活着但端口不通」，
/// 只有后者不能清。跳过要**逐条报出来**，否则用户只会看到「没清掉」而不知为何。
///
/// **只删状态记录与运行期工作区绑定**：实例目录（会话库、上传）与日志不在这里回收，
/// 那是 `gc` 的职责（见 `docs/命令行与路由.md`）。绑定文件必须一起删，否则同名实例
/// 重新创建后会被旧绑定「复活」。
pub fn prune(ctx: &Ctx, dry_run: bool, force: bool) -> Result<Vec<PruneItem>, CtlError> {
    let mut out = Vec::new();
    for (rec, p) in ls(ctx)? {
        if !p.observed.is_prunable() {
            continue;
        }
        let refused = guard::live_process_reason(&rec, &p).filter(|_| !force);
        if refused.is_none() && !dry_run {
            let path = ctx.record_path(&rec.name)?;
            record::remove(&path)?;
            record::remove_workspace_binding(&ctx.paths.instance_home(&rec.name));
        }
        out.push(PruneItem {
            name: rec.name,
            observed: p.observed,
            refused,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_ctl::paths::CtlPaths;
    use crate::cm_ctl::port_pool::PortPool;
    use crate::cm_ctl::record::InstanceState;
    use std::path::Path;

    fn ctx_at(dir: &Path) -> Ctx {
        Ctx {
            paths: CtlPaths::for_test(dir),
            pool: PortPool::default_pool(),
        }
    }

    #[test]
    fn ls_on_empty_state_dir_returns_empty() {
        let tmp = tempdir("ls_empty");
        let ctx = ctx_at(&tmp);
        assert!(ls(&ctx).expect("应成功").is_empty());
    }

    #[test]
    fn status_reports_missing() {
        let tmp = tempdir("status_missing");
        let ctx = ctx_at(&tmp);
        let err = status(&ctx, "ghost").expect_err("应报不存在");
        assert_eq!(err.error_code, "instance_not_found");
    }

    #[test]
    fn prune_removes_only_terminal_states() {
        let tmp = tempdir("prune");
        let ctx = ctx_at(&tmp);
        ctx.paths.ensure_dirs().expect("建目录");

        let mut stopped = InstanceRecord::new("stopped-one");
        stopped.state = InstanceState::Stopped;
        let p1 = ctx.paths.record_path("stopped-one").expect("路径");
        record::write_atomic(&p1, &stopped).expect("写");

        // 该记录指向不存在的 pid ⇒ stopped
        let mut dead = InstanceRecord::new("dead-one");
        dead.state = InstanceState::Ready;
        dead.pid = Some(u32::MAX);
        let p2 = ctx.paths.record_path("dead-one").expect("路径");
        record::write_atomic(&p2, &dead).expect("写");

        let dry = prune(&ctx, true, false).expect("dry-run");
        assert_eq!(dry.len(), 2, "dry-run 应列出但不动文件：{dry:?}");
        assert!(p1.exists() && p2.exists());

        let real = prune(&ctx, false, false).expect("实删");
        assert_eq!(real.len(), 2);
        assert!(!p1.exists() && !p2.exists());
    }

    #[test]
    fn logs_reports_missing_file() {
        let tmp = tempdir("logs_missing");
        let ctx = ctx_at(&tmp);
        let err = logs(&ctx, "nope", 10).expect_err("应报无日志");
        assert_eq!(err.error_code, "log_not_found");
    }

    #[test]
    fn ls_and_status_hydrate_runtime_workspace() {
        let tmp = tempdir("ws_hydrate");
        let ctx = ctx_at(&tmp);
        ctx.paths.ensure_dirs().expect("建目录");

        let mut rec = InstanceRecord::new("pending-one");
        rec.state = InstanceState::Stopped;
        rec.workspace = None;
        let path = ctx.paths.record_path("pending-one").expect("路径");
        record::write_atomic(&path, &rec).expect("写记录");

        let home = ctx.paths.instance_home("pending-one");
        std::fs::create_dir_all(&home).expect("建实例目录");
        std::fs::write(record::workspace_binding_path(&home), br#""/tmp/proj""#).expect("写绑定");

        let (got, _) = status(&ctx, "pending-one").expect("status");
        assert_eq!(
            got.workspace.as_deref(),
            Some("/tmp/proj"),
            "status 应回填绑定"
        );
        let all = ls(&ctx).expect("ls");
        assert_eq!(
            all[0].0.workspace.as_deref(),
            Some("/tmp/proj"),
            "ls 应回填绑定"
        );

        // prune 回收记录时必须一并删掉绑定，否则同名实例重建会「复活」旧工作区。
        prune(&ctx, false, false).expect("prune");
        assert_eq!(record::read_workspace_binding(&home), None);
    }

    /// 记录里有启动值（如 ctl `-w /a`）时，运行期绑定仍应优先：客户端「复位 → 设 /b」
    /// 之后重启要回 /b，复位（空串）也要覆盖启动值。
    #[test]
    fn runtime_binding_overrides_startup_workspace() {
        let tmp = tempdir("ws_override");
        let ctx = ctx_at(&tmp);
        ctx.paths.ensure_dirs().expect("建目录");

        let mut rec = InstanceRecord::new("started-with-a");
        rec.state = InstanceState::Stopped;
        rec.workspace = Some("/a".to_string());
        let path = ctx.paths.record_path("started-with-a").expect("路径");
        record::write_atomic(&path, &rec).expect("写记录");

        let home = ctx.paths.instance_home("started-with-a");
        std::fs::create_dir_all(&home).expect("建实例目录");
        let binding = record::workspace_binding_path(&home);
        std::fs::write(&binding, br#""/b""#).expect("写绑定");

        let (got, _) = status(&ctx, "started-with-a").expect("status");
        assert_eq!(got.workspace.as_deref(), Some("/b"), "绑定应覆盖启动值");

        // 复位（空串）同样要覆盖启动值，否则 restart 会回到 /a。
        std::fs::write(&binding, br#""""#).expect("写复位绑定");
        let (got, _) = status(&ctx, "started-with-a").expect("status");
        assert_eq!(got.workspace.as_deref(), Some(""), "复位绑定应覆盖启动值");
    }

    use crate::test_fixtures::tempdir;
}
