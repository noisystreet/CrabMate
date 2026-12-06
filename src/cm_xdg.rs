//! XDG Base Directory 统一解析（**唯一实现**）。
//!
//! 五个根各自带一个 `CM_CRABMATE_*_DIR` 覆盖变量；未设置时按 XDG Base Directory
//! spec 解析（`$XDG_*_HOME`），再退到 `~/<约定路径>`。此前这件事由三处各自实现
//! （`cm_config::xdg` / `user_data::path` / `cm_ctl::paths`），行为并不一致——
//! 本模块把它们收敛成一份。
//!
//! # 两条 spec 边界（此前三处都没做）
//!
//! 1. **绝对路径**：spec 要求这些变量里的路径必须是绝对路径，遇到相对路径应视为
//!    无效并忽略。忽略而不是「当相对 cwd 用」很关键：ctl 起的 serve 的 cwd 是
//!    **实例专属目录**，相对路径会让每个实例各建一套配置，表现为「配置没生效」。
//! 2. **空串**等于未设置（spec 语义），并顺带 `trim`（手写 `export` 常带尾随空格）。
//!
//! # 为什么 HOME 缺失不当错误
//!
//! 这里返回 `PathBuf` 而不是 `Result`：serve 在容器里可能没有 `HOME`，此时宁可
//! 回退到 cwd 相对路径并 `warn`，也不要让「看个 `doctor`」这种事直接失败。
//! **ctl 不同**：它的实例目录必须绝对可定位，故 `cm_ctl::paths::CtlPaths::resolve`
//! 在调用本模块前先自行要求 `HOME` 存在（保留其 `no_home` 错误码）。

use std::path::{Path, PathBuf};

/// 覆盖用户配置根；未设则走 `XDG_CONFIG_HOME`。
pub const ENV_CONFIG_DIR: &str = "CM_CRABMATE_CONFIG_DIR";
/// 覆盖用户数据根；未设则走 `XDG_DATA_HOME`。
pub const ENV_DATA_DIR: &str = "CM_CRABMATE_DATA_DIR";
/// 覆盖用户状态根；未设则走 `XDG_STATE_HOME`。
pub const ENV_STATE_DIR: &str = "CM_CRABMATE_STATE_DIR";
/// 覆盖用户缓存根；未设则走 `XDG_CACHE_HOME`。
pub const ENV_CACHE_DIR: &str = "CM_CRABMATE_CACHE_DIR";
/// 覆盖运行时根；未设则走 `XDG_RUNTIME_DIR`（本根**没有** HOME 兜底）。
pub const ENV_RUNTIME_DIR: &str = "CM_CRABMATE_RUNTIME_DIR";

/// 已废弃别名：`CM_CRABMATE_DATA_DIR` 的前身（只读兼容，仍被识别）。
pub const ENV_DATA_DIR_LEGACY: &str = "CM_CRABMATE_USER_DATA_DIR";

/// 应用目录名（`<xdg_root>/crabmate`）。
const APP: &str = "crabmate";

fn warn_once(key: &str, msg: &str) {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashSet::new()));
    let Ok(mut g) = seen.lock() else {
        return;
    };
    if g.insert(key.to_string()) {
        log::warn!(target: "crabmate::xdg", "{msg}");
    }
}

/// 读取一个 `CM_CRABMATE_*_DIR` / `XDG_*_HOME`：空串当未设置，**相对路径当未设置**。
fn env_abs(key: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(key)?;
    let text = raw.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        warn_once(
            key,
            &format!(
                "忽略 {key}=\"{trimmed}\"：XDG 规范要求绝对路径，相对路径会被当成「未设置」\
                 （否则每个实例会在自己的 cwd 下各建一套目录）"
            ),
        );
        return None;
    }
    Some(path)
}

fn home_dir() -> Option<PathBuf> {
    let raw = std::env::var_os("HOME")?;
    let text = raw.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

/// 解析一个应用根：`CM_*` 覆盖 → `$XDG_*_HOME` → `$HOME/<rel>` → cwd 相对兜底。
fn app_root(override_key: &str, xdg_key: &str, home_rel: &str) -> PathBuf {
    if let Some(p) = env_abs(override_key) {
        return p;
    }
    let base = env_abs(xdg_key)
        .or_else(|| home_dir().map(|h| h.join(home_rel)))
        .unwrap_or_else(|| {
            warn_once(
                "HOME",
                &format!(
                    "未设置 HOME 且 {xdg_key} 不可用：回退到相对路径 \"{home_rel}\"，\
                     会随进程 cwd 变化（容器场景请显式设置 {override_key} 或 {xdg_key}）"
                ),
            );
            PathBuf::from(home_rel)
        });
    base.join(APP)
}

/// `$XDG_CONFIG_HOME/crabmate`（或 `CM_CRABMATE_CONFIG_DIR`）。
#[must_use]
pub fn config_dir() -> PathBuf {
    app_root(ENV_CONFIG_DIR, "XDG_CONFIG_HOME", ".config")
}

/// `$XDG_DATA_HOME/crabmate`（或 `CM_CRABMATE_DATA_DIR` / 旧名 `..._USER_DATA_DIR`）。
#[must_use]
pub fn data_dir() -> PathBuf {
    // 旧名优先于 XDG，但低于新名：迁移期两边都认，新名赢。
    if let Some(p) = env_abs(ENV_DATA_DIR) {
        return p;
    }
    if let Some(p) = env_abs(ENV_DATA_DIR_LEGACY) {
        warn_once(
            ENV_DATA_DIR_LEGACY,
            &format!("{ENV_DATA_DIR_LEGACY} 已废弃，请改用 {ENV_DATA_DIR}（当前仍被识别）"),
        );
        return p;
    }
    app_root_without_override("XDG_DATA_HOME", ".local/share")
}

/// `$XDG_STATE_HOME/crabmate`（或 `CM_CRABMATE_STATE_DIR`）。
#[must_use]
pub fn state_dir() -> PathBuf {
    app_root(ENV_STATE_DIR, "XDG_STATE_HOME", ".local/state")
}

/// `$XDG_CACHE_HOME/crabmate`（或 `CM_CRABMATE_CACHE_DIR`）。只放可清理的下载物。
#[must_use]
pub fn cache_dir() -> PathBuf {
    app_root(ENV_CACHE_DIR, "XDG_CACHE_HOME", ".cache")
}

/// `$XDG_RUNTIME_DIR/crabmate`（或 `CM_CRABMATE_RUNTIME_DIR`）；**无 HOME 兜底**。
///
/// 运行时目录不存在时调用方应自行退到状态目录，**不要**退到 `/tmp`：
/// 全局可写的目录里放「能起进程的 socket」等于凭空多一道只能靠 sticky 位兜的边界。
#[must_use]
pub fn runtime_dir() -> Option<PathBuf> {
    env_abs(ENV_RUNTIME_DIR)
        .or_else(|| env_abs("XDG_RUNTIME_DIR"))
        .map(|base| base.join(APP))
}

fn app_root_without_override(xdg_key: &str, home_rel: &str) -> PathBuf {
    let base = env_abs(xdg_key)
        .or_else(|| home_dir().map(|h| h.join(home_rel)))
        .unwrap_or_else(|| {
            warn_once(
                "HOME",
                &format!(
                    "未设置 HOME 且 {xdg_key} 不可用：回退到相对路径 \"{home_rel}\"，\
                     会随进程 cwd 变化"
                ),
            );
            PathBuf::from(home_rel)
        });
    base.join(APP)
}

/// 创建目录（含父级）并**收紧到 `0700`**；已存在时同样收紧。
///
/// 「已存在也收紧」是刻意的：配置/状态目录里放着凭据文件与进程启动清单，
/// 目录若可被同组用户写，`0600` 只保护文件内容、挡不住 unlink 后重建。
#[cfg(unix)]
pub fn ensure_dir_0700(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path)?;
    let perms = std::fs::Permissions::from_mode(0o700);
    std::fs::set_permissions(path, perms)
}

/// 非 Unix 平台没有 POSIX 权限位，退化为只建目录。
#[cfg(not(unix))]
pub fn ensure_dir_0700(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_config::xdg::test_env_lock;

    fn set(key: &str, val: &str) {
        // SAFETY: 由 `test_env_lock` 串行化，测试专用。
        unsafe { std::env::set_var(key, val) };
    }

    fn unset(key: &str) {
        // SAFETY: 同上。
        unsafe { std::env::remove_var(key) };
    }

    /// 相对路径必须被当成「未设置」——这是 spec 要求，也是实例隔离的前提。
    #[test]
    fn relative_xdg_path_is_ignored() {
        let _g = test_env_lock();
        let tmp = tempfile::tempdir().expect("tempdir");
        set("HOME", &tmp.path().display().to_string());
        set(ENV_CONFIG_DIR, "");
        set("XDG_CONFIG_HOME", "relative/not-absolute");
        let got = config_dir();
        unset("XDG_CONFIG_HOME");
        assert_eq!(got, tmp.path().join(".config").join(APP));
    }

    /// 空串等于未设置，且不会被当成「根就是空路径」。
    #[test]
    fn empty_override_is_unset() {
        let _g = test_env_lock();
        let tmp = tempfile::tempdir().expect("tempdir");
        set("HOME", &tmp.path().display().to_string());
        set(ENV_CACHE_DIR, "   ");
        set("XDG_CACHE_HOME", "");
        let got = cache_dir();
        unset(ENV_CACHE_DIR);
        assert_eq!(got, tmp.path().join(".cache").join(APP));
    }

    /// 覆盖变量优先于 XDG，且必须是绝对路径。
    #[test]
    fn override_wins_when_absolute() {
        let _g = test_env_lock();
        let tmp = tempfile::tempdir().expect("tempdir");
        let want = tmp.path().join("custom-state");
        set(ENV_STATE_DIR, &want.display().to_string());
        let got = state_dir();
        unset(ENV_STATE_DIR);
        assert_eq!(got, want);
    }

    /// 新名优先于旧名；旧名仍在被识别（迁移期不能直接断掉）。
    #[test]
    fn data_dir_prefers_new_env_over_legacy() {
        let _g = test_env_lock();
        let tmp = tempfile::tempdir().expect("tempdir");
        let new = tmp.path().join("data-new");
        let old = tmp.path().join("data-old");
        set(ENV_DATA_DIR, &new.display().to_string());
        set(ENV_DATA_DIR_LEGACY, &old.display().to_string());
        let got = data_dir();
        unset(ENV_DATA_DIR);
        unset(ENV_DATA_DIR_LEGACY);
        assert_eq!(got, new);
    }

    #[test]
    fn legacy_data_env_still_recognised() {
        let _g = test_env_lock();
        let tmp = tempfile::tempdir().expect("tempdir");
        let old = tmp.path().join("data-old");
        set(ENV_DATA_DIR, "");
        set(ENV_DATA_DIR_LEGACY, &old.display().to_string());
        let got = data_dir();
        unset(ENV_DATA_DIR);
        unset(ENV_DATA_DIR_LEGACY);
        assert_eq!(got, old);
    }

    /// 运行时根没有 HOME 兜底：拿不到就是 `None`（调用方退到状态目录）。
    #[test]
    fn runtime_dir_has_no_home_fallback() {
        let _g = test_env_lock();
        unset(ENV_RUNTIME_DIR);
        unset("XDG_RUNTIME_DIR");
        assert!(runtime_dir().is_none());
    }

    /// 创建即收紧到 0700（含已存在目录）。
    #[cfg(unix)]
    #[test]
    fn ensure_dir_0700_tightens_existing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("cfg");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).expect("chmod");
        ensure_dir_0700(&dir).expect("ensure");
        let mode = std::fs::metadata(&dir).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "目录应被收紧到 0700，实际 {mode:03o}");
    }
}
