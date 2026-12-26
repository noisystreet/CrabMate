//! 运行期工作区绑定（`<state>/instances/<name>/.workspace-bound`）的判定口径。
//!
//! 这个文件记的是「client 经 `POST /workspace` 选过的目录」。它能变新（因而算得上「新鲜
//! 事实」）的窗口，取决于声明：
//!
//! - **声明省略 `workspace`（待绑定）**：`workspace_override` 初始为 `None`，client 一设
//!   就写绑定 ⇒ `ls` / `status` **必须**回填它，`restart` / `supervise` 也要读回；
//! - **声明写了 `workspace`**：启动规格由声明决定，但运行期并非不可改 ——
//!   `POST /workspace {"path": ""}` 是设计稿 §3.1 的显式复位，不受那条 409 拦截
//!   （`web/workspace/handlers.rs` 的 `filter(|_| !raw.is_empty())`），复位之后**任意**
//!   目录都能再设成功。所以「声明钉住」只说明**启动时**用声明值，不说明绑定是残值。
//!
//! 于是「绑定是不是上一轮会话的残留」只能看时间：**mtime 早于记录里的 `started_at`**
//! （[`binding_is_stale`]）。本进程起来之后写入的绑定一律是 serve 正在用的真值 ——
//! 包括复位（空串）与「复位后改设另一个目录」。用「值是否为空」当判据会把后者当成残留，
//! 结果是 `crabmatectl list` 显示声明值、serve 却在跑另一个目录：显示在撒谎。
//!
//! 两个后果都在这里收口，别处不要再判一遍：
//!
//! - `ls` / `status` 的回填判据（否则面板与 serve 实际 `GET /workspace` 各说各话）；
//! - ctl 启动「声明钉住」实例时删掉残留（否则「哪天把声明里的 workspace 删掉」时，
//!   旧目录会原地复活）。
//!
//! 单独成模块的理由与 `query` / `relaunch` 同：`ops.rs` 贴着实测的 920 行单文件上限
//! （`scripts/fn-nloc-ratchet.sh`），而这段判定本来就有三个消费者（`run` / `query` / `ops`）。

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::instances;
use super::paths::CtlPaths;
use super::record;

/// 绑定写入与记录落盘之间的时间窗（同一进程内两次写盘，实测几十毫秒）。
///
/// 没有这个余量，`started_at` 恰好晚于绑定几毫秒的边界会把新鲜绑定误判成残留。
const BINDING_MTIME_SLACK: Duration = Duration::from_secs(2);

/// 运行期绑定是否**早于本进程启动**（即上一轮会话遗留的残留）。
///
/// 判据是两者的**时间先后**，不是「值是否为空」：`started_at` 之后写入的绑定只可能来自
/// client 的 `POST /workspace` —— 包括「先复位（空串）再设新目录」这条合法路径
/// （复位不受那条 409 拦截，之后任意非空值都能设，见
/// `web/workspace/handlers.rs` 的 `filter(|_| !raw.is_empty())`）；早于 `started_at`
/// 的才是上一轮进程留下的旧目录。
///
/// 拿不到 `started_at`（老记录）或读不到 mtime 时返回 `false`（「不算残留」）：宁可
/// 相信绑定是新的，也不要把用户刚设过的目录当成残留藏起来 —— 藏起来就是显示在撒谎。
pub(crate) fn binding_is_stale(home: &Path, started_at: Option<&str>) -> bool {
    let Some(started_at) = started_at else {
        return false;
    };
    let Ok(started) = chrono::DateTime::parse_from_rfc3339(started_at) else {
        return false;
    };
    let Ok(meta) = std::fs::metadata(record::workspace_binding_path(home)) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    let started: SystemTime = started.with_timezone(&chrono::Utc).into();
    modified + BINDING_MTIME_SLACK < started
}

/// 声明对「该实例的工作区由谁定」的回答。
///
/// 四个分支的**调用方语义不同**，所以不能塌成一个 `bool`：`Pending` 与 `Absent`
/// 都允许运行期绑定参与（那是它们唯一的新鲜事实），只有 `Bound`（声明显式写了
/// `workspace`）才需要压掉陈旧的绑定值。
pub(crate) enum DeclaredWorkspace {
    /// 省略 workspace ⇒ 待绑定（可沿用运行期绑定）。
    Pending,
    /// 声明里写了 workspace —— 启动规格由声明决定。
    ///
    /// 携带**归一化后**的路径（[`instances::Declaration::workspace_path`]：`~` 展开 +
    /// 绝对化）。调用方不得改拿裸 `Declaration.workspace`——`workspace = "~/proj"` 那样
    /// 的声明值不展开会解析成 `<cwd>/~/proj`，与 `supervise` / `restart` 分叉（#1629）。
    Bound(String),
    /// 声明里没有这个实例（人工起的），运行期绑定仍是唯一线索。
    Absent,
    /// 声明文件当前不可用（权限 / 语法 / 路径），附原因。
    Unreadable(String),
}

impl DeclaredWorkspace {
    /// 声明是否**钉住**了工作区（显式写了 `workspace`）。
    pub(crate) fn pins_workspace(&self) -> bool {
        matches!(self, Self::Bound(_))
    }
}

/// 读声明回答 [`DeclaredWorkspace`]。
///
/// 「文件不存在」不算不可用（`load_optional` 给空声明）：那说明用户没用声明，应报
/// 「声明里没有该实例」。真正的读取故障才进 `Unreadable` 并带上原因 —— 否则用户只会看到
/// 「需要 `--workspace`」，永远想不到是 `chmod` 的问题。
pub(crate) fn declared_workspace(path: &Path, name: &str) -> DeclaredWorkspace {
    let file = match instances::load_optional(path) {
        Ok(f) => f,
        Err(e) => return DeclaredWorkspace::Unreadable(e.message),
    };
    let Some(decl) = file.instances.get(name) else {
        return DeclaredWorkspace::Absent;
    };
    if decl.workspace.is_none() {
        return DeclaredWorkspace::Pending;
    }
    // 归一化走 `workspace_path`（`~` 展开 + 绝对化），与 `supervise::step_for_decl` /
    // `relaunch::plan_restart` 同一个函数：同一条声明不能在不同入口解析出不同目录。
    match decl.workspace_path() {
        Ok(Some(p)) => DeclaredWorkspace::Bound(p.display().to_string()),
        // `workspace.is_some()` 时 `workspace_path()` 只会回 `Some(_)` 或报错；这里兜底按
        // 待绑定处理，而不是把「没有可用路径」说成「声明给了值」。
        Ok(None) => DeclaredWorkspace::Pending,
        Err(e) => DeclaredWorkspace::Unreadable(e.message),
    }
}

/// 声明里**显式写了** workspace 的实例名集合。
///
/// 整份列表只读一次声明：逐条读会让 `ls` 的开销随实例数乘上文件大小。
///
/// 声明文件不可读时给空集：那说明我们**无法**证明某条声明钉住了工作区，此时宁可沿用
/// 「绑定优先」的旧口径（绑定一定比启动记录新），也不要让列表退回更旧的启动值。
pub(crate) fn pinned_names(instances_path: &Path) -> BTreeSet<String> {
    match instances::load_optional(instances_path) {
        Ok(file) => file
            .instances
            .iter()
            .filter(|(_, d)| d.workspace.is_some())
            .map(|(name, _)| name.clone())
            .collect(),
        Err(e) => {
            log::warn!(
                "读取声明失败（{}），工作区展示沿用「运行期绑定优先」：{}",
                e.error_code,
                e.message
            );
            BTreeSet::new()
        }
    }
}

/// 声明是否**钉住**了该实例的 `workspace`（显式写了这个键）。
///
/// 判定本身是 [`declared_workspace`]，与 `run` 里 `start` 的放宽逻辑同源。
pub(crate) fn declaration_pins_workspace(instances_path: &Path, name: &str) -> bool {
    declared_workspace(instances_path, name).pins_workspace()
}

/// 声明钉住 workspace 时删掉实例 home 里的绑定（幂等，文件不存在也算成功）。
///
/// 待绑定（`Pending`）与未声明（`Absent`）的实例不走这里：那份绑定正是它们唯一记得
/// 「client 选过哪个目录」的地方，清掉就等于把用户选过的目录丢掉。
pub(crate) fn clear_stale_binding(paths: &CtlPaths, name: &str) {
    if !declaration_pins_workspace(&paths.instances_file(), name) {
        return;
    }
    if let Ok(home) = paths.instance_home_checked(name) {
        record::remove_workspace_binding(&home);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::cm_ctl::paths::CtlPaths;
    use crate::test_fixtures::tempdir;

    /// 写一份声明文件（`0600`：`instances::load_optional` 会校验权限与属主）。
    fn write_declaration(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;

        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).expect("建配置目录");
        }
        std::fs::write(path, body).expect("写声明");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("声明必须 0600");
    }

    const BOTH: &str = "[instances.pinned]\nworkspace = \"/declared\"\n\n\
                        [instances.pending]\nport = 8080\n";

    #[test]
    fn pins_only_when_declaration_names_a_workspace() {
        let tmp = tempdir("bind_pins");
        let file = CtlPaths::for_test(&tmp).instances_file();
        write_declaration(&file, BOTH);

        let pinned = pinned_names(&file);
        assert!(pinned.contains("pinned"), "写了 workspace 的要进集合");
        assert!(!pinned.contains("pending"), "省略 workspace 的不进集合");

        assert!(declaration_pins_workspace(&file, "pinned"));
        assert!(!declaration_pins_workspace(&file, "pending"));
        assert!(
            !declaration_pins_workspace(&file, "absent"),
            "声明里没有的实例只能靠绑定，不能被当成「钉住」"
        );
    }

    /// 清理只对「声明钉住 workspace」的实例生效。反方向会把 client 选过的目录弄丢：
    /// 那份绑定是待绑定实例唯一记得工作区的地方，清了就只能等下一次 `POST /workspace`。
    #[test]
    fn stale_binding_is_cleared_only_when_declaration_pins_workspace() {
        let tmp = tempdir("bind_clear");
        let paths = CtlPaths::for_test(&tmp);
        let file = paths.instances_file();
        write_declaration(&file, BOTH);

        for name in ["pinned", "pending"] {
            let home = paths.instance_home(name);
            std::fs::create_dir_all(&home).expect("建实例目录");
            std::fs::write(record::workspace_binding_path(&home), br#""/stale""#).expect("写绑定");
        }

        clear_stale_binding(&paths, "pinned");
        clear_stale_binding(&paths, "pending");

        assert_eq!(
            record::read_workspace_binding(&paths.instance_home("pinned")),
            None,
            "声明钉住 workspace ⇒ 残留绑定必须清掉，否则 `list` 会照它显示旧目录"
        );
        assert_eq!(
            record::read_workspace_binding(&paths.instance_home("pending")).as_deref(),
            Some("/stale"),
            "待绑定实例的绑定是唯一线索，不能清"
        );
    }

    /// 残留判据看的是「是否早于进程启动」，不是「值是否为空」。
    ///
    /// 反例（#1586 首版的回归）：TUI 的 `/workspace` 是「先复位（空串）再设新目录」，
    /// 复位不受 409 拦截 ⇒ 之后任意非空值都能设成功。若按「非空即残留」判，本进程里刚设的
    /// 目录会被当成旧值藏起来，`crabmatectl list` 就又显示错了。
    #[test]
    fn binding_is_stale_only_before_started_at() {
        let tmp = tempdir("bind_stale");
        let home = CtlPaths::for_test(&tmp).instance_home("a");
        std::fs::create_dir_all(&home).expect("建实例目录");
        let path = record::workspace_binding_path(&home);
        std::fs::write(&path, br#""/later""#).expect("写绑定");

        // 绑定写于「现在」，而进程 2020 就起了 ⇒ 本进程内的修改，新鲜
        assert!(!binding_is_stale(&home, Some("2020-01-01T00:00:00+00:00")));

        // mtime 早于 started_at ⇒ 上一轮会话的残留
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        crate::test_fixtures::set_mtime(&path, old).expect("设绑定 mtime");
        assert!(binding_is_stale(
            &home,
            Some("2026-12-08T00:31:02.089136436+00:00")
        ));

        // 拿不到 started_at / 解析失败 ⇒ 保守判「不算残留」：宁可显示新值，也不藏用户目录
        assert!(!binding_is_stale(&home, None));
        assert!(!binding_is_stale(&home, Some("not-a-time")));

        // 绑定文件不存在 ⇒ 不算残留（调用方另有「读不到就不回填」的分支）
        std::fs::remove_file(&path).expect("删绑定");
        assert!(!binding_is_stale(
            &home,
            Some("2026-12-08T00:31:02.089136436+00:00")
        ));
    }
}
