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
