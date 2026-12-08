//! `cm_ctl::ops::restart_record` 读回运行期工作区绑定的单元测试。
//!
//! 单独成文件：`ops.rs` 贴近 920 行上限（`scripts/fn_nloc_rust_metrics.py`）。
//! 测试路径仍是 `cm_ctl::ops::restart_tests`。

use super::*;
use crate::cm_ctl::paths::CtlPaths;
use crate::cm_ctl::port_pool::PortPool;
use crate::cm_ctl::record::{self, InstanceState};
use crate::test_fixtures::tempdir;

fn ctx_at(dir: &std::path::Path) -> Ctx {
    Ctx {
        paths: CtlPaths::for_test(dir),
        pool: PortPool::default_pool(),
    }
}

/// restart 从状态记录起步；运行期绑定比记录里的启动值新，必须覆盖它，
/// 否则「复位 → 设新值」后重启会退回旧目录。
#[test]
fn restart_record_prefers_runtime_workspace_binding() {
    let tmp = tempdir("restart_binding");
    let ctx = ctx_at(&tmp);
    ctx.paths.ensure_dirs().expect("建目录");

    let mut rec = InstanceRecord::new("a");
    rec.state = InstanceState::Stopped;
    rec.workspace = Some("/a".to_string());
    let path = ctx.paths.record_path("a").expect("路径");
    record::write_atomic(&path, &rec).expect("写记录");

    let home = ctx.paths.instance_home("a");
    std::fs::create_dir_all(&home).expect("建实例目录");
    std::fs::write(record::workspace_binding_path(&home), br#""/b""#).expect("写绑定");

    let (got, fresh) = restart_record(&ctx, "a", &path).expect("读记录");
    assert!(!fresh);
    assert_eq!(
        got.workspace.as_deref(),
        Some("/b"),
        "运行期绑定应覆盖记录里的启动值"
    );
}

/// 写声明文件（`0600`：`instances::load_optional` 会校验权限与属主）。
fn write_declaration(ctx: &Ctx, body: &str) {
    use std::os::unix::fs::PermissionsExt;

    let path = ctx.paths.instances_file();
    std::fs::create_dir_all(path.parent().expect("父目录")).expect("建配置目录");
    std::fs::write(&path, body).expect("写声明");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("0600");
}

/// 本进程启动时间（2026-12-08T00:31Z，晚于 [`write_stale_binding`] 伪造的 2023-11-14）。
const STARTED_AT: &str = "2026-12-08T00:31:02.089136436+00:00";

/// 造一份「上一轮会话留下的」绑定：内容 + 早于 [`STARTED_AT`] 的 mtime。
fn write_stale_binding(home: &std::path::Path) {
    let path = record::workspace_binding_path(home);
    std::fs::write(&path, br#""/stale""#).expect("写残留绑定");
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    crate::test_fixtures::set_mtime(&path, old).expect("设绑定 mtime");
}

/// 声明**钉住** workspace 时，`restart_record` 不得把**上一轮会话**的残留绑定盖到记录上。
///
/// 这条直接决定两件事：`restart` 重建的启动规格（`plan_restart` 随声明走），以及回到
/// 客户端的 status 行 —— 若这里回填了残留目录，TUI 显示的实例工作区就会与 serve 实际
/// `GET /workspace` 指向两个地方，而进程本身没错。
#[test]
fn restart_record_ignores_stale_binding_when_declaration_pins_workspace() {
    let tmp = tempdir("restart_pinned");
    let ctx = ctx_at(&tmp);
    ctx.paths.ensure_dirs().expect("建目录");

    let mut rec = InstanceRecord::new("a");
    rec.state = InstanceState::Stopped;
    rec.workspace = Some("/declared".to_string());
    rec.started_at = Some(STARTED_AT.to_string());
    let path = ctx.paths.record_path("a").expect("路径");
    record::write_atomic(&path, &rec).expect("写记录");

    let home = ctx.paths.instance_home("a");
    std::fs::create_dir_all(&home).expect("建实例目录");
    write_stale_binding(&home);

    write_declaration(&ctx, "[instances.a]\nworkspace = \"/declared\"\n");
    let (got, fresh) = restart_record(&ctx, "a", &path).expect("读记录");
    assert!(!fresh);
    assert_eq!(
        got.workspace.as_deref(),
        Some("/declared"),
        "声明钉住工作区时，restart 不得回填早于进程启动的残留绑定"
    );

    // 对照：同一条残留，声明**省略** workspace 时它就是最新事实，必须覆盖 ——
    // 待绑定实例的 `stop → start` / `restart` 全靠它把用户选过的目录记住。
    write_declaration(&ctx, "[instances.a]\nport = 8080\n");
    let (got, _) = restart_record(&ctx, "a", &path).expect("读记录");
    assert_eq!(got.workspace.as_deref(), Some("/stale"));
}
