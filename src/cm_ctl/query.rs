//! 查询与记录回收：`ls` / `status` / `logs` / `prune`。
//!
//! 从 [`super::ops`] 拆出（#1213）：那里已逼近 920 行的文件上限，而磁盘回收
//! （`gc` / 日志轮转 / 流式 tail）还要继续往里加东西。本模块只「读记录 + 观测
//! 进程 + 删记录」，不 spawn、不发信号 —— 因此不与启动编排共享任何可变状态。
//!
//! 「哪些条目可以清」的判据仍只有一处来源：[`probe::Observed::is_prunable`] 决定
//! 状态集合，[`guard::live_process_reason`] 决定活进程豁免。`gc` 复用同一组。

use std::collections::BTreeSet;

use super::CtlError;
use super::guard;
use super::logio;
use super::ops::Ctx;
use super::paths;
use super::probe::{self, Observed, Probe};
use super::record::{self, InstanceRecord};
use super::workspace_bind;

/// 声明里**显式写了** workspace 的实例名集合（判定与理由见 [`workspace_bind`]）。
///
/// 整份列表只读一次声明：逐条读会让 `ls` 的开销随实例数乘上文件大小。
fn workspace_pinned_by_declaration(ctx: &Ctx) -> BTreeSet<String> {
    workspace_bind::pinned_names(&ctx.paths.instances_file())
}

/// 用子 serve 运行期落盘的绑定值覆盖状态记录里的启动值。
///
/// 绑定文件只在该实例的 `workspace_override` 变化时写入，所以它**通常**比记录里的启动值新；
/// `ls` / `status` 据此显示实际绑定，`restart` / `supervise` 据此重建启动规格。
///
/// **`declaration_pins` 只压掉早于本进程启动的绑定**（[`workspace_bind::binding_is_stale`]）：
/// 声明显式写了 workspace 时启动规格由声明决定，上一轮会话留下的旧目录不该盖住它；而本进程
/// 起来之后 client 写的值 —— 包括「复位（空串）」与「复位后改设另一个目录」（复位不受那条
/// 409 拦截）—— 都是 serve 正在用的真值，必须照常回填。用「值是否为空」当判据是不够的：
/// 那样会把复位后新设的目录当成残留，`crabmatectl list` 就会显示一个 serve 根本没在用的路径。
pub(crate) fn with_runtime_workspace(
    ctx: &Ctx,
    mut rec: InstanceRecord,
    declaration_pins: bool,
) -> InstanceRecord {
    let Ok(home) = ctx.paths.instance_home_checked(&rec.name) else {
        return rec;
    };
    let Some(bound) = record::read_workspace_binding(&home) else {
        return rec;
    };
    if declaration_pins && workspace_bind::binding_is_stale(&home, rec.started_at.as_deref()) {
        return rec;
    }
    rec.workspace = Some(bound);
    rec
}

/// 列出全部实例（含派生观测态）。
pub fn ls(ctx: &Ctx) -> Result<Vec<(InstanceRecord, Probe)>, CtlError> {
    let mut out = Vec::new();
    // 整份列表只读一次声明：逐条读会让 `ls` 的开销随实例数乘上文件大小
    let pinned = workspace_pinned_by_declaration(ctx);
    for path in ctx.paths.all_record_paths()? {
        let rec = match record::read_optional(&path) {
            Ok(Some(r)) => r,
            // 坏记录不应让整个 ls 失败
            Ok(None) | Err(_) => continue,
        };
        let pins = pinned.contains(&rec.name);
        let rec = with_runtime_workspace(ctx, rec, pins);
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
    let pins = workspace_bind::declaration_pins_workspace(&ctx.paths.instances_file(), name);
    let rec = with_runtime_workspace(ctx, record::read_required(&path)?, pins);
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

    /// 写一份声明文件（`0600`：`instances::load_optional` 会校验权限与属主）。
    fn write_declaration(ctx: &Ctx, body: &str) {
        use std::os::unix::fs::PermissionsExt;

        let path = ctx.paths.instances_file();
        std::fs::create_dir_all(path.parent().expect("父目录")).expect("建配置目录");
        std::fs::write(&path, body).expect("写声明");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("声明必须 0600");
    }

    /// 本进程启动时间（测试用固定值：晚于 [`old_mtime`] 的 2023-11-14，早于「现在」）。
    const STARTED_AT: &str = "2026-12-08T00:31:02.089136436+00:00";

    /// 上一轮会话的时间点（2023-11-14，恒早于 [`STARTED_AT`]）。
    fn old_mtime() -> std::time::SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)
    }

    /// 写绑定文件并把 mtime 设成指定时刻。
    fn write_binding_at(home: &std::path::Path, body: &[u8], mtime: std::time::SystemTime) {
        let path = record::workspace_binding_path(home);
        std::fs::write(&path, body).expect("写绑定");
        crate::test_fixtures::set_mtime(&path, mtime).expect("设绑定 mtime");
    }

    /// 声明**显式写了** workspace ⇒ 实例 home 里那份残留绑定不得覆盖它。
    ///
    /// 这是实测现场：几台实例的 `.workspace-bound` 停在上一轮会话选过的目录（mtime 早于
    /// 进程启动），而声明早已改成别的路径。`crabmatectl list` 照绑定显示、TUI 连上读
    /// `GET /workspace` 拿到声明值，两个面板于是永远对不上，而两个进程都没错。
    #[test]
    fn declaration_pinned_workspace_wins_over_stale_binding() {
        let tmp = tempdir("ws_pinned");
        let ctx = ctx_at(&tmp);
        ctx.paths.ensure_dirs().expect("建目录");

        let mut rec = InstanceRecord::new("pinned");
        rec.state = InstanceState::Stopped;
        rec.workspace = Some("/declared".to_string());
        rec.started_at = Some(STARTED_AT.to_string());
        let path = ctx.paths.record_path("pinned").expect("路径");
        record::write_atomic(&path, &rec).expect("写记录");

        let home = ctx.paths.instance_home("pinned");
        std::fs::create_dir_all(&home).expect("建实例目录");
        write_binding_at(&home, br#""/stale""#, old_mtime());

        write_declaration(&ctx, "[instances.pinned]\nworkspace = \"/declared\"\n");
        let (got, _) = status(&ctx, "pinned").expect("status");
        assert_eq!(
            got.workspace.as_deref(),
            Some("/declared"),
            "声明钉住工作区时不得被残留绑定盖掉"
        );
        assert_eq!(
            ls(&ctx).expect("ls")[0].0.workspace.as_deref(),
            Some("/declared"),
            "`ls` 与 `status` 必须是同一口径"
        );
    }

    /// 声明钉住 workspace 时，**空串复位仍要回填**：`POST /workspace {"path": ""}` 不受那条
    /// 409 拦截（`web/workspace/handlers.rs` 的 `filter(|_| !raw.is_empty())`），复位后
    /// serve 真的跑在配置的默认目录上。把它一起压掉，`crabmatectl list` 就会显示声明里那个
    /// serve 根本没在用的目录 —— 比显示「空」更能骗人。
    #[test]
    fn declaration_pinned_workspace_still_honours_reset_binding() {
        let tmp = tempdir("ws_pinned_reset");
        let ctx = ctx_at(&tmp);
        ctx.paths.ensure_dirs().expect("建目录");

        let mut rec = InstanceRecord::new("pinned");
        rec.state = InstanceState::Stopped;
        rec.workspace = Some("/declared".to_string());
        // 进程早已启动（2020），复位写在「之后」⇒ 新鲜
        rec.started_at = Some("2020-01-01T00:00:00+00:00".to_string());
        let path = ctx.paths.record_path("pinned").expect("路径");
        record::write_atomic(&path, &rec).expect("写记录");

        let home = ctx.paths.instance_home("pinned");
        std::fs::create_dir_all(&home).expect("建实例目录");
        std::fs::write(record::workspace_binding_path(&home), br#""""#).expect("写复位绑定");

        write_declaration(&ctx, "[instances.pinned]\nworkspace = \"/declared\"\n");
        let (got, _) = status(&ctx, "pinned").expect("status");
        assert_eq!(
            got.workspace.as_deref(),
            Some(""),
            "复位（空串）是 client 的最新意图，不得被「声明钉住」压掉"
        );
    }

    /// 声明钉住 workspace 时，**本进程启动之后** client 改设的目录必须照常回填。
    ///
    /// 这是 #1586 首版的回归：当时判据是「绑定值非空 ⇒ 视为残留」，而 TUI 的 `/workspace`
    /// 走的是「先复位（空串）再设新目录」—— 复位不受 409 拦截，之后任意非空值都能设成功。
    /// 于是 serve 已经在跑新目录、绑定文件也写成了新目录，`crabmatectl list` 却仍显示声明值。
    #[test]
    fn declaration_pinned_workspace_honours_binding_written_after_start() {
        let tmp = tempdir("ws_pinned_fresh");
        let ctx = ctx_at(&tmp);
        ctx.paths.ensure_dirs().expect("建目录");

        let mut rec = InstanceRecord::new("pinned");
        rec.state = InstanceState::Stopped;
        rec.workspace = Some("/declared".to_string());
        // 进程 2020 就起来了，绑定是「之后」写的 ⇒ 新鲜，必须回填
        rec.started_at = Some("2020-01-01T00:00:00+00:00".to_string());
        let path = ctx.paths.record_path("pinned").expect("路径");
        record::write_atomic(&path, &rec).expect("写记录");

        let home = ctx.paths.instance_home("pinned");
        std::fs::create_dir_all(&home).expect("建实例目录");
        std::fs::write(record::workspace_binding_path(&home), br#""/later""#).expect("写绑定");

        write_declaration(&ctx, "[instances.pinned]\nworkspace = \"/declared\"\n");
        let (got, _) = status(&ctx, "pinned").expect("status");
        assert_eq!(
            got.workspace.as_deref(),
            Some("/later"),
            "本进程启动后 client 改设的目录是 serve 正在用的真值，不得被声明值盖掉"
        );
        assert_eq!(
            ls(&ctx).expect("ls")[0].0.workspace.as_deref(),
            Some("/later"),
            "`ls` 与 `status` 必须是同一口径"
        );
    }

    /// 对照：声明**省略** workspace（待绑定）⇒ 运行期绑定仍是唯一新鲜事实。
    #[test]
    fn pending_declaration_still_hydrates_binding() {
        let tmp = tempdir("ws_pending_decl");
        let ctx = ctx_at(&tmp);
        ctx.paths.ensure_dirs().expect("建目录");

        let mut rec = InstanceRecord::new("pending");
        rec.state = InstanceState::Stopped;
        let path = ctx.paths.record_path("pending").expect("路径");
        record::write_atomic(&path, &rec).expect("写记录");

        let home = ctx.paths.instance_home("pending");
        std::fs::create_dir_all(&home).expect("建实例目录");
        std::fs::write(record::workspace_binding_path(&home), br#""/bound""#).expect("写绑定");

        write_declaration(&ctx, "[instances.pending]\nport = 8080\n");
        let (got, _) = status(&ctx, "pending").expect("status");
        assert_eq!(
            got.workspace.as_deref(),
            Some("/bound"),
            "待绑定实例的绑定必须照常回填"
        );
    }

    use crate::test_fixtures::tempdir;
}
