//! XDG 路径解析、目录权限、实例名校验。
//!
//! 状态目录与配置目录按 **`0700`** 创建：状态文件含 `last_error`（可能带路径）
//! 与 `workspace`，属本机使用者私有数据。

use std::fs;
use std::path::{Path, PathBuf};

use path_absolutize::Absolutize;

use super::CtlError;

/// 实例名最大长度（用于文件名，过长不利于排查）。
const MAX_NAME_LEN: usize = 64;

/// 状态/配置/运行时目录集合。
#[derive(Debug, Clone)]
pub struct CtlPaths {
    state_dir: PathBuf,
    config_dir: PathBuf,
    runtime_dir: Option<PathBuf>,
}

impl CtlPaths {
    /// 按 XDG 规范解析；缺失时回退 `$HOME` 下的约定路径。
    pub fn resolve() -> Result<Self, CtlError> {
        // 只校验**存在性**：路径解析统一交给 `cm_xdg`（否则就是第四份实现）。
        // 保留 `no_home` 的必要性：ctl 的实例目录（子进程 cwd、会话库、日志）必须
        // 绝对可定位，不能像 serve / doctor 那样容忍退到相对 cwd。
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .ok_or_else(|| CtlError::general("no_home", "无法确定 HOME：请设置环境变量 HOME"))?;

        Ok(Self {
            state_dir: crate::cm_xdg::state_dir(),
            config_dir: crate::cm_xdg::config_dir(),
            runtime_dir: crate::cm_xdg::runtime_dir(),
        })
    }

    /// 测试用：把状态根指向给定目录（字段私有，故由本模块提供构造器）。
    ///
    /// 顺带把 `config_dir` 以 `0700` 建出来：测试要往里面放 `instances.toml` /
    /// `profiles.toml`，而 `check_private_file` 会校验父目录写位——`umask 002` 的
    /// 机器上 `create_dir_all` 得到 `0775` 就会被拒。这里建好之后，测试里再
    /// `create_dir_all` 同一路径只是幂等 no-op，不会把权限改回宽松。
    #[cfg(test)]
    pub fn for_test(root: &Path) -> Self {
        let out = Self {
            state_dir: root.to_path_buf(),
            config_dir: root.join("config"),
            runtime_dir: None,
        };
        let _ = crate::cm_xdg::ensure_dir_0700(&out.config_dir);
        out
    }

    /// 声明文件路径：`$XDG_CONFIG_HOME/crabmate/instances.toml`。
    ///
    /// 放在**配置**目录而不是状态目录：它是人手写的输入，不是 ctl 产出的缓存。
    pub fn instances_file(&self) -> PathBuf {
        self.config_dir.join(super::instances::FILE_NAME)
    }

    /// 控制面 socket 路径：`$XDG_RUNTIME_DIR/crabmate/ctl.sock`。
    ///
    /// `XDG_RUNTIME_DIR` 缺失时回退到状态目录，而不是 `/tmp`：`/tmp` 全局可写，
    /// 把「起进程的入口」放进去等于凭空多出一道只能靠 sticky 位兜的边界。
    pub fn control_socket(&self) -> PathBuf {
        self.runtime_dir
            .clone()
            .unwrap_or_else(|| self.state_dir.clone())
            .join("ctl.sock")
    }

    /// 准备控制面目录（`0700`）并返回 socket 路径。
    pub fn prepare_control_socket(&self) -> Result<PathBuf, CtlError> {
        let sock = self.control_socket();
        if let Some(dir) = sock.parent() {
            create_dir_0700(dir)?;
        }
        Ok(sock)
    }

    /// 预设文件路径：`$XDG_CONFIG_HOME/crabmate/profiles.toml`。
    pub fn profiles_file(&self) -> PathBuf {
        self.config_dir.join(super::profiles::FILE_NAME)
    }

    /// 状态文件所在目录：`<state>/crabmate/instances`。
    pub fn instances_dir(&self) -> PathBuf {
        self.state_dir.join("instances")
    }

    /// 实例专属 home（子进程 **cwd**，见模块注释：会话库与 serve 锁按 cwd 解析）。
    pub fn instance_home(&self, name: &str) -> PathBuf {
        self.instances_dir().join(name)
    }

    /// 实例专属 home，**带名字校验**。
    ///
    /// [`Self::instance_home`] 故意不校验（调用方都刚验过），但 `gc` 会按这个路径
    /// 递归删目录：一份被改过的状态文件不该能把删除指到 `instances/` 之外。
    pub fn instance_home_checked(&self, name: &str) -> Result<PathBuf, CtlError> {
        validate_name(name)?;
        Ok(self.instance_home(name))
    }

    /// 子实例日志：`<instances>/<name>.log`。
    pub fn log_path(&self, name: &str) -> PathBuf {
        self.instances_dir().join(format!("{name}.log"))
    }

    /// 状态文件路径。
    pub fn record_path(&self, name: &str) -> Result<PathBuf, CtlError> {
        validate_name(name)?;
        Ok(self.instances_dir().join(format!("{name}.json")))
    }

    /// 创建状态目录、实例目录与配置目录（`0700`）。
    pub fn ensure_dirs(&self) -> Result<(), CtlError> {
        create_dir_0700(&self.state_dir)?;
        create_dir_0700(&self.instances_dir())?;
        if let Some(rt) = &self.runtime_dir {
            create_dir_0700(rt)?;
        }
        Ok(())
    }

    /// 整个实例目录组（prune 时用）。
    pub fn all_record_paths(&self) -> Result<Vec<PathBuf>, CtlError> {
        let dir = self.instances_dir();
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(CtlError::general(
                    "state_dir_unreadable",
                    format!("读取状态目录失败 {}：{e}", dir.display()),
                ));
            }
        };
        let mut out = Vec::new();
        for ent in rd {
            let ent = match ent {
                Ok(v) => v,
                Err(_) => continue,
            };
            let p = ent.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                out.push(p);
            }
        }
        out.sort();
        Ok(out)
    }
}

/// 建目录并收紧到 `0700`；**已存在时同样收紧**（不只新建）。
///
/// 「已存在也收紧」是刻意的：`~/.config/crabmate` 历史上是 `0775`，而它里面放着
/// `instances.toml` / `profiles.toml`——目录可写等于 `0600` 形同虚设。
pub(super) fn create_dir_0700(path: &Path) -> Result<(), CtlError> {
    match crate::cm_xdg::ensure_dir_0700(path) {
        Ok(()) => Ok(()),
        // 目录已存在、只是收紧失败（如属主是别的用户/只读挂载）：**不阻断启动**。
        // 旧行为是「存在即跳过」，收紧失败从「能起」变成「起不来」是不该有的回归；
        // 真正的把关在 `check_private_file` —— 它会明确拒绝从可写父目录加载声明文件。
        Err(e) if path.is_dir() => {
            log::warn!(
                target: "crabmate::ctl",
                "无法把目录收紧到 0700（已存在，继续启动）：{}：{e}",
                path.display()
            );
            Ok(())
        }
        Err(e) => Err(CtlError::general(
            "state_dir_unwritable",
            format!("创建目录失败（要求 0700）{}：{e}", path.display()),
        )),
    }
}

/// 私有文件闸门：仅本人可读写（`0600` 或更严）且属主是当前用户。
///
/// 用于那些**等同权限清单**的本地文件（`instances.toml` / `profiles.toml`）：
/// 同机其他用户若能写它们，就能借 ctl 起一个指向任意目录、带任意 `allowed_commands`
/// 的 serve，绕开文件系统本来就挡住的访问。存在性由调用方先判断（缺失语义各不相同）。
pub fn check_private_file(
    path: &Path,
    what: &str,
    insecure_code: &'static str,
    foreign_owner_code: &'static str,
) -> Result<(), CtlError> {
    use std::os::unix::fs::MetadataExt;

    let meta = fs::metadata(path).map_err(|e| {
        CtlError::general(
            "file_metadata_failed",
            format!("读取{what}元数据失败 {}：{e}", path.display()),
        )
    })?;

    let mode = meta.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(CtlError::general(
            insecure_code,
            format!(
                "拒绝加载{what} {}：权限 {mode:03o} 过宽（要求 0600 或更严）。\n\
                 它等同进程启动清单——同机其他用户若能写它，就能借 ctl 起指向任意目录、带任意权限的 serve；\n\
                 请执行 `chmod 600 {}` 后重试",
                path.display(),
                path.display()
            ),
        ));
    }

    // 父目录同样不能有 group/other 写位：`0600` 只保护文件内容，挡不住
    // 「unlink 后重建」——而删除权限由**父目录**的写位决定。`~/.config/crabmate`
    // 历史上曾是 `0775`，这条检查就是为它加的（否则上面那段 0600 论证是假的）。
    //
    // 读不到父目录元数据时**跳过**（fail-open），与下面 `/proc/self` 的处理保持一致：
    // 这道闸要拦的是「权限配错了却以为安全」，不是在 procfs / 网络挂载等 stat 不可靠的
    // 环境里把启动判死；何况父目录真不可读时，攻击者同样难以在其中 unlink/rename。
    let writable_parent = path
        .parent()
        .and_then(|p| fs::metadata(p).ok().map(|m| (p, m.mode() & 0o777)))
        .filter(|(_, mode)| mode & 0o022 != 0);
    if let Some((parent, pmode)) = writable_parent {
        return Err(CtlError::general(
            insecure_code,
            format!(
                "拒绝加载{what} {}：父目录 {} 权限 {pmode:03o} 允许组/其他用户写入。\n\
                 0600 只约束文件本身——父目录可写意味着该文件可被 unlink 后重建，文件权限形同虚设。\n\
                 请执行 `chmod 700 {}` 后重试",
                path.display(),
                parent.display(),
                parent.display()
            ),
        ));
    }

    // 取 euid 不想引 libc + unsafe：Linux 上 `/proc/self` 目录的 uid 就是当前 euid。
    // 拿不到（macOS 无 procfs、容器裁剪）时跳过本项，权限位检查仍然生效。
    let Ok(self_meta) = fs::metadata("/proc/self") else {
        return Ok(());
    };
    let euid = self_meta.uid();
    if meta.uid() == euid {
        return Ok(());
    }
    Err(CtlError::general(
        foreign_owner_code,
        format!(
            "拒绝加载{what} {}：属主 uid {} 与当前用户 {euid} 不符",
            path.display(),
            meta.uid()
        ),
    ))
}

/// 实例名 → 文件名安全：只允许字母数字与 `.` `_` `-`，不以 `.` 开头，长度受限。
///
/// 拒绝路径分隔符与 `..`，避免借实例名做目录穿越。
pub fn validate_name(name: &str) -> Result<(), CtlError> {
    if name.is_empty() {
        return Err(CtlError::usage("bad_name", "实例名不能为空"));
    }
    if name.len() > MAX_NAME_LEN {
        return Err(CtlError::usage(
            "bad_name",
            format!("实例名过长（上限 {MAX_NAME_LEN} 字符）：{name}"),
        ));
    }
    if name.starts_with('.') {
        return Err(CtlError::usage(
            "bad_name",
            format!("实例名不能以 `.` 开头：{name}"),
        ));
    }
    let ok = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-');
    if !ok {
        return Err(CtlError::usage(
            "bad_name",
            format!("实例名只允许 ASCII 字母数字与 `.` `_` `-`：{name}"),
        ));
    }
    Ok(())
}

/// 绝对化路径：`serve` 内部**不**规范化 `--workspace`，ctl 必须在记录与传参前做。
pub fn absolutize(p: &str) -> Result<PathBuf, CtlError> {
    let trimmed = p.trim();
    if trimmed.is_empty() {
        return Err(CtlError::usage("bad_path", "路径不能为空"));
    }
    Path::new(trimmed)
        .absolutize()
        .map(|c| c.into_owned())
        .map_err(|e| CtlError::usage("bad_path", format!("无法解析路径 {trimmed}：{e}")))
}

/// 展开用户手写的 `~` / `~/…`。
///
/// `Path::absolutize` 只补 cwd，不认 shell 的波浪号；而声明文件与人手敲的 `--env-file`
/// 都是人写的，不展开会把 `~/k.env` 解析成 `<cwd>/~/k.env`。拿不到 `HOME` 时原样返回
/// （宁可在后面报「不存在」，也不要猜一个目录）。
pub(crate) fn expand_tilde(raw: &str) -> String {
    if raw != "~" && !raw.starts_with("~/") {
        return raw.to_string();
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return raw.to_string();
    };
    if raw == "~" {
        return home.display().to_string();
    }
    // `~/` 是纯 ASCII 前缀，`[2..]` 一定落在字符边界上
    home.join(&raw[2..]).display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_name_accepts_reasonable_names() {
        for n in ["proj-a", "proj_a", "a.b", "x1"] {
            assert!(validate_name(n).is_ok(), "{n} 应被接受");
        }
    }

    #[test]
    fn validate_name_rejects_path_traversal() {
        for n in ["", "..", "../etc", "a/b", ".hidden", "a b"] {
            assert!(validate_name(n).is_err(), "{n} 应被拒绝");
        }
    }

    #[test]
    fn validate_name_rejects_overlong() {
        let n = "a".repeat(MAX_NAME_LEN + 1);
        let err = validate_name(&n).expect_err("应拒绝过长实例名");
        assert_eq!(err.error_code, "bad_name");
    }

    #[test]
    fn absolutize_makes_relative_absolute() {
        let p = absolutize("some/rel").expect("应可绝对化");
        assert!(p.is_absolute(), "{} 应为绝对路径", p.display());
    }

    #[test]
    fn absolutize_rejects_empty() {
        assert!(absolutize("   ").is_err());
    }

    #[test]
    fn instance_dirs_are_stable() {
        let paths = CtlPaths {
            state_dir: PathBuf::from("/s"),
            config_dir: PathBuf::from("/c"),
            runtime_dir: None,
        };
        assert_eq!(
            paths.record_path("a").expect("名字合法"),
            PathBuf::from("/s/instances/a.json")
        );
        assert_eq!(paths.instance_home("a"), PathBuf::from("/s/instances/a"));
        assert_eq!(paths.log_path("a"), PathBuf::from("/s/instances/a.log"));
    }

    /// 父目录 group/other 可写 ⇒ 拒载：`0600` 挡不住 unlink 后重建。
    #[cfg(unix)]
    #[test]
    fn private_file_rejects_group_writable_parent() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("cfg");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).expect("chmod dir");
        let f = dir.join("instances.toml");
        std::fs::write(&f, "x").expect("write");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).expect("chmod file");

        let err = check_private_file(&f, "声明文件", "insecure", "owner").expect_err("应拒载");
        assert_eq!(err.error_code, "insecure");
        let text = format!("{err}");
        assert!(text.contains("父目录"), "错误应点明父目录：{text}");
    }

    /// 文件 `0600` + 父目录 `0700` 才通过（正例，避免只有反例）。
    #[cfg(unix)]
    #[test]
    fn private_file_accepts_private_parent() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("cfg");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod dir");
        let f = dir.join("instances.toml");
        std::fs::write(&f, "x").expect("write");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).expect("chmod file");
        check_private_file(&f, "声明文件", "insecure", "owner").expect("应通过");
    }
}
