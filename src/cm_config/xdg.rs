//! 本机 XDG 用户目录解析（**转发层**）。
//!
//! 真正的解析在 `crate::cm_xdg`；本模块只保留历史 API 名（`user_config_dir` /
//! `user_cache_dir`）与常量，避免一次改动散布各处的调用点。新增代码请直接用
//! `crate::cm_xdg::{config_dir, data_dir, state_dir, cache_dir, runtime_dir}`。

use std::path::PathBuf;

/// 覆盖本机用户配置根；未设则走 **`XDG_CONFIG_HOME`**。
pub const ENV_CONFIG_DIR: &str = crate::cm_xdg::ENV_CONFIG_DIR;

/// 覆盖本机用户缓存根；未设则走 **`XDG_CACHE_HOME`**。
pub const ENV_CACHE_DIR: &str = crate::cm_xdg::ENV_CACHE_DIR;

/// `$XDG_CONFIG_HOME/crabmate`，或 `~/.config/crabmate`；可由 **`CM_CRABMATE_CONFIG_DIR`** 覆盖。
///
/// 绝对路径校验与 `HOME` 兜底见 `crate::cm_xdg::config_dir`。
#[must_use]
pub fn user_config_dir() -> PathBuf {
    crate::cm_xdg::config_dir()
}

/// `$XDG_CACHE_HOME/crabmate`，或 `~/.cache/crabmate`；可由 **`CM_CRABMATE_CACHE_DIR`** 覆盖。
///
/// 用于可清理的下载物（如 **fastembed** ONNX）；勿把会话/密钥放此处。
#[must_use]
pub fn user_cache_dir() -> PathBuf {
    crate::cm_xdg::cache_dir()
}

/// 确保 `user_cache_dir()/name` 存在并返回该路径（`name` 为单段子目录名，如 `fastembed`）。
pub fn ensure_user_cache_subdir(name: &str) -> Result<PathBuf, String> {
    let name = name.trim().trim_matches('/');
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == ".." {
        return Err(format!("非法缓存子目录名: {name:?}"));
    }
    let dir = user_cache_dir().join(name);
    crate::cm_xdg::ensure_dir_0700(&dir)
        .map_err(|e| format!("无法创建缓存目录 \"{}\": {e}", dir.display()))?;
    Ok(dir)
}

/// fastembed / ONNX 模型缓存目录（`$XDG_CACHE_HOME/crabmate/fastembed`）。
pub fn ensure_fastembed_cache_dir() -> Result<PathBuf, String> {
    ensure_user_cache_subdir("fastembed")
}

#[cfg(test)]
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 测试用：序列化所有会改 `CM_*` / `HOME` / cwd 的配置发现用例。
#[cfg(test)]
pub(crate) fn test_env_lock() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_subdir_rejects_path_segments() {
        let _g = test_env_lock();
        assert!(ensure_user_cache_subdir("../x").is_err());
        assert!(ensure_user_cache_subdir("a/b").is_err());
        assert!(ensure_user_cache_subdir("").is_err());
    }

    #[test]
    fn cache_override_env_used() {
        let _g = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cache-root");
        // SAFETY: serialized by ENV_LOCK; test-only.
        unsafe {
            std::env::set_var(ENV_CACHE_DIR, &root);
        }
        let got = user_cache_dir();
        unsafe {
            std::env::remove_var(ENV_CACHE_DIR);
        }
        assert_eq!(got, root);
    }

    /// 缓存子目录以 `0700` 创建：里面可能有模型文件，不该被同组用户读。
    #[cfg(unix)]
    #[test]
    fn cache_subdir_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let _g = test_env_lock();
        let tmp = tempfile::tempdir().unwrap();
        // SAFETY: serialized by ENV_LOCK; test-only.
        unsafe {
            std::env::set_var(ENV_CACHE_DIR, tmp.path().join("cache-root"));
        }
        let dir = ensure_user_cache_subdir("fastembed").expect("mkdir");
        unsafe {
            std::env::remove_var(ENV_CACHE_DIR);
        }
        let mode = std::fs::metadata(&dir).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "缓存子目录应为 0700，实际 {mode:03o}");
    }
}
