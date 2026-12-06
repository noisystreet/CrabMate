//! `cm_ctl::ops::prepare_up` 对待绑定工作区（`workspace: None`）的处理。
//!
//! 单独成文件：`ops.rs` 贴近 920 行上限（`scripts/fn_nloc_rust_metrics.py`）。
//! 测试路径仍是 `cm_ctl::ops::up_tests`。

use super::*;
use crate::cm_ctl::paths::CtlPaths;
use crate::cm_ctl::port_pool::PortPool;
use crate::test_fixtures::tempdir;

fn ctx_at(dir: &std::path::Path) -> Ctx {
    Ctx {
        paths: CtlPaths::for_test(dir),
        pool: PortPool::default_pool(),
    }
}

/// 待绑定（`workspace: None`）必须能进入启动规格，并带一条「工具面暂不可用」的提示。
///
/// `ctl start` 放宽到允许省略 `--workspace` 之后，这里就是那条链路的落点：
/// `start_args` 给出 `None`，`ops::up` 不能报 `bad_workspace` —— 「没给」与
/// 「给了但不合规」是两件事，混在一起会让待绑定实例根本起不来。
#[test]
fn prepare_up_treats_missing_workspace_as_pending() {
    let tmp = tempdir("up_pending");
    let ctx = ctx_at(&tmp);
    let args = UpArgs {
        name: "p".to_string(),
        workspace: None,
        serve_config: None,
        port: None,
        yes: false,
        env: BTreeMap::new(),
        env_file: None,
        env_file_env: CredEnv::default(),
        timeout: Duration::from_millis(100),
        origin: Origin::Cli,
        profile: None,
        profile_fingerprint: None,
        no_tools: false,
    };
    let launch = prepare_up(&ctx, &args).expect("待绑定应通过启动前检查");
    let Launch::New {
        workspace,
        warnings,
        ..
    } = launch
    else {
        panic!("待绑定实例不应走「复用既有记录」分支");
    };
    assert!(workspace.is_none(), "待绑定不得被补成任何目录");
    assert!(
        warnings.iter().any(|w| w.contains("待绑定")),
        "必须提示「client 设置前工具面不可用」：{warnings:?}"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}
