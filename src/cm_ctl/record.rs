//! 实例状态记录：跨版本**只增不删**的本地缓存。
//!
//! 兼容承诺是「容忍未知字段与缺失字段」，而不是「字段永久冻结」：脚本与客户端
//! 应消费 `ctl ls --json`，状态文件只用于断线后仍可读（ctl 未运行时也能看到上次状态）。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::CtlError;

/// 记录格式版本（单调整数；**不**用 crate 版本 —— 后者会因无关改动 bump）。
pub const SCHEMA_VERSION: u32 = 1;

/// 落盘的实例状态（`stale` 不在此列：它是读取时派生的事实，见 `probe`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InstanceState {
    #[default]
    Starting,
    Ready,
    Failed,
    Stopped,
}

impl InstanceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

/// 期望态：`supervise` 依据它决定「该不该把实例拉起来」。
///
/// 没有这个字段时，用户 `down` 掉的实例会被常驻的 `supervise` 立刻重启。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DesiredState {
    #[default]
    Running,
    Stopped,
}

impl DesiredState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
        }
    }
}

/// 单个实例的状态记录。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InstanceRecord {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state: InstanceState,
    #[serde(default)]
    pub desired_state: DesiredState,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub pid: Option<u32>,
    /// 进程组 id：`down` 对整组发信号，避免留下 `clang-format` / `cmake` 等工具子进程。
    #[serde(default)]
    pub pgid: Option<i32>,
    /// 写入时的开机标识，用于识别「记录来自上次开机」。
    #[serde(default)]
    pub boot_id: Option<String>,
    /// `/proc/<pid>/stat` 第 22 字段：与 `boot_id` 一起唯一确定一个进程身份。
    #[serde(default)]
    pub pid_start_ticks: Option<u64>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub config_in_use: Option<String>,
    /// 实际传给子进程的环境变量**名**（不含值），用于核对没有隐式继承。
    #[serde(default)]
    pub env_keys: Vec<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub config: Option<String>,
    #[serde(default)]
    pub log: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub profile_in_use: Option<String>,
    /// **实际生效**的那份 profile 的指纹（`profiles::Resolved::fingerprint`）。
    ///
    /// 只记名字不够：改 `allowed_commands` / `permission_level` / `env` 时名字一字未变，
    /// 权限集合却已经不同。旧记录缺这个字段 ⇒ 视为「未知」，收敛会保守地重启一次。
    #[serde(default)]
    pub profile_fingerprint: Option<String>,
    /// 谁负责这个实例：`cli`（人工 `up` / `run`）或 `supervise`（声明式收敛）。
    ///
    /// 必须存在而不是靠「声明里有没有」反推：`supervise` 回收「声明已删掉」的实例时，
    /// 只能回收自己拉起的那批。否则一旦有人手工 `crabmatectl start` 过某个实例，
    /// 收敛就会把它当成「多余声明」杀掉 —— 那是不可接受的破坏。
    #[serde(default)]
    pub managed_by: Option<String>,
    /// 连续重启尝试次数（`supervise --restart on-failure`）。
    ///
    /// 落在状态文件里而不是内存里，是为了让**退避窗口跨 ctl 重启**仍然有效：
    /// 一个立刻崩溃的实例，不该因为守护进程被重启就获得一次「免费」的即时重试。
    /// 观测到 `ready` 时清零（见 `restart::sweep`）。
    #[serde(default)]
    pub restart_attempts: u32,
    /// 下一次允许重启的时间（RFC3339）；不在退避窗口内时为 `None`。
    ///
    /// 用绝对时间而不是「剩余秒数」，原因同上：ctl 重启后仍然算得对。
    #[serde(default)]
    pub next_restart_at: Option<String>,
    /// 仅供排查，不参与兼容判断。
    #[serde(default)]
    pub ctl_version: Option<String>,
    /// 该实例是以「跳过命令白名单」（子 `serve --yes`）启动的。
    ///
    /// 必须落盘：`restart` 用**记录**重建启动规格，缺了它就会把一个 `--yes` 实例
    /// 在重启后悄悄变回「白名单生效」。方向虽是收紧，但它已不是同一个实例，
    /// 而用户只会看到「重启后工具突然都用不了了」，且 `restart` 前后没有任何提示。
    #[serde(default)]
    pub yes: bool,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

impl InstanceRecord {
    pub fn new(name: &str) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            name: name.to_string(),
            state: InstanceState::Starting,
            desired_state: DesiredState::Running,
            ctl_version: Some(env!("CARGO_PKG_VERSION").to_string()),
            ..Default::default()
        }
    }

    /// 记录是否声明「应当运行」。仅测试使用——`supervise` 收敛直接比较 `desired_state`。
    #[cfg(test)]
    pub fn wants_running(&self) -> bool {
        self.desired_state == DesiredState::Running
    }
}

/// 原子写入：同目录临时文件 + `rename`（同目录保证不跨文件系统），权限 `0600`。
pub fn write_atomic(path: &Path, rec: &InstanceRecord) -> Result<(), CtlError> {
    let dir = path.parent().ok_or_else(|| {
        CtlError::general(
            "state_dir_unwritable",
            format!("状态文件路径无父目录：{}", path.display()),
        )
    })?;
    let body = serde_json::to_vec_pretty(rec)
        .map_err(|e| CtlError::general("record_serialize", format!("序列化状态记录失败：{e}")))?;

    let tmp = dir.join(format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("record"),
        std::process::id()
    ));

    fs::write(&tmp, &body).map_err(|e| {
        CtlError::general(
            "state_dir_unwritable",
            format!("写入临时状态文件失败 {}：{e}", tmp.display()),
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            CtlError::general(
                "state_dir_unwritable",
                format!("设置状态文件权限 0600 失败 {}：{e}", tmp.display()),
            )
        })?;
    }

    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        CtlError::general(
            "state_dir_unwritable",
            format!("替换状态文件失败 {}：{e}", path.display()),
        )
    })?;
    Ok(())
}

/// 读取状态记录；文件不存在返回 `Ok(None)`。
pub fn read_optional(path: &Path) -> Result<Option<InstanceRecord>, CtlError> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(CtlError::general(
                "record_unreadable",
                format!("读取状态文件失败 {}：{e}", path.display()),
            ));
        }
    };
    let rec: InstanceRecord = serde_json::from_slice(&bytes).map_err(|e| {
        CtlError::general(
            "record_unreadable",
            format!("解析状态文件失败 {}：{e}", path.display()),
        )
    })?;
    Ok(Some(rec))
}

/// 读取状态记录；不存在视为错误（`up`/`down`/`status` 需要它存在）。
pub fn read_required(path: &Path) -> Result<InstanceRecord, CtlError> {
    read_optional(path)?.ok_or_else(|| {
        CtlError::general(
            "instance_not_found",
            format!("实例记录不存在：{}", path.display()),
        )
    })
}

pub fn remove(path: &Path) -> Result<(), CtlError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(CtlError::general(
            "record_unwritable",
            format!("删除状态文件失败 {}：{e}", path.display()),
        )),
    }
}

/// 运行时工作区绑定的文件名（落在实例 home 下）。
///
/// 状态记录只在启动时写一次 `workspace`；「声明省略 workspace ⇒ 待绑定」的实例，
/// 运行期 client 绑定/复位的值只有子 serve 知道。把它写回实例目录，`restart` 与
/// `supervise` 重建启动规格时才能恢复，而不是把用户选过的目录丢掉。
pub const WORKSPACE_BINDING_FILE: &str = ".workspace-bound";

/// 实例 home 下的工作区绑定文件路径。
pub fn workspace_binding_path(home: &Path) -> PathBuf {
    home.join(WORKSPACE_BINDING_FILE)
}

/// 读取运行时绑定的工作区（JSON 字符串）；缺失或损坏一律视为「未绑定」。
pub fn read_workspace_binding(home: &Path) -> Option<String> {
    let bytes = fs::read(workspace_binding_path(home)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// 删除绑定文件（`prune` 回收记录时用）；不存在也算成功。
pub fn remove_workspace_binding(home: &Path) {
    let path = workspace_binding_path(home);
    if let Err(e) = fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        // 删不掉就可能让同名实例重建时读回旧绑定，至少留下可定位的告警。
        log::warn!("删除工作区绑定失败 path={} err={e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_fixtures::tempdir;

    #[test]
    fn roundtrip_via_atomic_write() {
        let dir = tempdir("record");
        let path = dir.join("a.json");
        let mut rec = InstanceRecord::new("a");
        rec.state = InstanceState::Ready;
        rec.port = Some(8080);
        rec.base_url = Some("http://127.0.0.1:8080".to_string());
        write_atomic(&path, &rec).expect("写入应成功");

        let back = read_required(&path).expect("读取应成功");
        assert_eq!(back.name, "a");
        assert_eq!(back.state, InstanceState::Ready);
        assert_eq!(back.schema_version, SCHEMA_VERSION);
        assert!(back.wants_running());

        // 不留临时文件
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .expect("列目录")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "不应残留临时文件");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tolerates_unknown_and_missing_fields() {
        let dir = tempdir("record");
        let path = dir.join("b.json");
        // 缺几乎所有字段 + 多一个未知字段
        fs::write(&path, br#"{"name":"b","state":"ready","future_field":123}"#)
            .expect("写最小记录");
        let rec = read_required(&path).expect("应容忍未知与缺失字段");
        assert_eq!(rec.name, "b");
        assert_eq!(rec.state, InstanceState::Ready);
        assert_eq!(rec.schema_version, SCHEMA_VERSION, "缺失时用默认版本");
        assert_eq!(rec.desired_state, DesiredState::Running);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_is_none_not_error() {
        let dir = tempdir("record");
        let got = read_optional(&dir.join("nope.json")).expect("不应报错");
        assert!(got.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_required_reports_not_found() {
        let dir = tempdir("record");
        let err = read_required(&dir.join("nope.json")).expect_err("应报不存在");
        assert_eq!(err.error_code, "instance_not_found");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_is_idempotent() {
        let dir = tempdir("record");
        let path = dir.join("c.json");
        remove(&path).expect("不存在时删除也应成功");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_serializes_as_snake_case() {
        let rec = InstanceRecord {
            state: InstanceState::Stopped,
            desired_state: DesiredState::Stopped,
            ..InstanceRecord::new("x")
        };
        let s = serde_json::to_string(&rec).expect("序列化");
        assert!(s.contains("\"stopped\""));
        assert!(!rec.wants_running());
    }

    #[test]
    fn workspace_binding_roundtrip_and_removal() {
        let dir = tempdir("binding");
        assert_eq!(read_workspace_binding(&dir), None, "缺失时视为未绑定");

        let path = workspace_binding_path(&dir);
        fs::write(&path, serde_json::to_vec("/tmp/proj").expect("序列化")).expect("写绑定");
        assert_eq!(read_workspace_binding(&dir).as_deref(), Some("/tmp/proj"));

        // 空字符串是合法值（client 复位到默认目录），不能被当成「未绑定」。
        fs::write(&path, serde_json::to_vec("").expect("序列化")).expect("写空绑定");
        assert_eq!(read_workspace_binding(&dir).as_deref(), Some(""));

        remove_workspace_binding(&dir);
        assert_eq!(read_workspace_binding(&dir), None);
        remove_workspace_binding(&dir); // 幂等
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_workspace_binding_is_ignored() {
        let dir = tempdir("binding");
        fs::write(workspace_binding_path(&dir), b"not-json").expect("写坏文件");
        assert_eq!(read_workspace_binding(&dir), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
