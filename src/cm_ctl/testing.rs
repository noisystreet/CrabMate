//! `cm_ctl` 测试共用夹具（只在 `cargo test` 编译）。
//!
//! 收敛前 `ctx_at` 在 11 个 `cm_ctl` 文件里各写一份（5 个独立 `*_tests.rs` + 6 个源文件末尾的
//! `mod tests`），内容逐字相同：`CtlPaths::for_test` + 默认端口池。两样东西都是
//! **测试前提**——隔离的状态目录、不抢真实端口池里的端口——漏改一处的症状是测试开始摸真实
//! 状态目录或互相抢端口，而不是断言失败。故集中一处，放进来的判据同 `crate::test_support`。

use std::path::Path;

use super::ops::Ctx;
use super::paths::CtlPaths;
use super::port_pool::PortPool;

/// 临时目录上的最小 [`Ctx`]：测试专用 paths + 默认端口池。
pub(crate) fn ctx_at(dir: &Path) -> Ctx {
    Ctx {
        paths: CtlPaths::for_test(dir),
        pool: PortPool::default_pool(),
    }
}
