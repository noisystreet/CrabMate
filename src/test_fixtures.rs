//! 金样 fixture 的公共读取工具（`#[cfg(all(test, feature = "protocol"))]`）。
//!
//! 8 个 golden 测试原先各自手抄同一段「读文件 → 逐行 `trim` → 跳过空行与 `#`
//! 注释 → `serde_json` 解析 → 带 `文件:行号` 的失败文案」，另有 3 份 `line_ctx`
//! 与 2 份 `repo_root` 副本。副本各自漂移的风险高于收益，故集中于此。语义与
//! 失败文案保持不变（唯一例外见 [`for_each_jsonl_record`]）。
//!
//! **feature 门控**：本模块随 `protocol` 编译（[`msg`] 需要 `cm_types`）；其余辅助的
//! 使用者全在 `server` 侧（`cm_ctl` / `agent` / `cm_agent`），故单独挂 `server`——否则
//! `protocol`-only 构建会得到 4 个 `dead_code` 警告。

#[cfg(feature = "server")]
use std::path::{Path, PathBuf};

#[cfg(feature = "server")]
use serde::de::DeserializeOwned;

#[cfg(feature = "protocol")]
use crate::cm_types::Message;

/// 仓库根。本 crate 就是 workspace 根，故 `CARGO_MANIFEST_DIR` 即所需路径。
#[cfg(feature = "server")]
#[must_use]
pub(crate) fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// 临时目录守卫：创建即 `0700`（`mkdtemp`，**不受 `umask` 影响**），`drop` 时递归删除。
///
/// 对外 `Deref<Target = Path>`：`tmp.join("x")` / `f(&tmp)` / `tmp.display()` 这些既有
/// 写法都不必改（deref coercion 会把 `&TempDir` 转成 `&Path`）。
///
/// 换掉原先「手搓目录名 + `create_dir_all`」的三个理由：
///
/// 1. **权限受 `umask` 影响**：`umask 002` 的机器（Debian/Ubuntu 的 `adduser` 默认就给 002）
///    上得到 `0775`，会被 `check_private_file` 的父目录写位校验拒绝加载，实测 38 个用例红；
/// 2. **唯一性靠 `pid + 纳秒`** 仍可能碰撞，`mkdtemp` 自带重试；
/// 3. **从不删除**：每跑一次测试在 `/tmp` 里堆一批（实测 57 个残留）。
#[cfg(feature = "server")]
#[must_use]
pub(crate) struct TempDir {
    path: PathBuf,
    /// 只为 `drop` 清理而持有；不要直接读。
    _guard: tempfile::TempDir,
}

#[cfg(feature = "server")]
impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

#[cfg(feature = "server")]
impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

/// 建一个 `0700` 的唯一临时目录（`tag` 只用作目录名前缀，便于排查时认领）。
///
/// `#[must_use]` 已在 [`TempDir`] 上，故此处不再重复（`clippy::double_must_use`）。
#[cfg(feature = "server")]
pub(crate) fn tempdir(tag: &str) -> TempDir {
    let prefix = format!("cmc{tag}-");
    let mut builder = tempfile::Builder::new();
    builder.prefix(&prefix);
    // **必须显式给 mode**：`tempfile::Builder` 的 `permissions` 默认是 `None`，
    // 此时它走 `DirBuilder` 的 `0o777 & ~umask`——`umask 002` 的机器上得到 `0775`，
    // 于是 `check_private_file` 的父目录写位校验会拒绝加载（实测 38 个用例红）。
    // 「用 tempfile 就自动 0700」是错的假设，这条注释就是防它再犯。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let guard = builder.tempdir().expect("建临时目录");
    TempDir {
        path: guard.path().to_path_buf(),
        _guard: guard,
    }
}

/// 建目录并收紧到 `0700`（**不受 `umask` 影响**）。
///
/// 生产侧对应 `cm_xdg::ensure_dir_0700`。测试里造「放 `instances.toml` / `profiles.toml`
/// 的目录」时必须用它：`create_dir_all` 在 `umask 002` 下得到 `0775`，会被
/// `check_private_file` 的父目录写位校验拒绝（`instances_file_insecure`）。
#[cfg(feature = "server")]
pub(crate) fn mkdir_private(path: impl AsRef<Path>) -> std::io::Result<()> {
    crate::cm_xdg::ensure_dir_0700(path.as_ref())
}

/// 把文件 mtime 设成指定时刻（测试里用来伪造「上一轮会话留下的文件」）。
///
/// `std::fs::FileTimes` 稳定于 Rust 1.75，项目 `rust-version` 远高于此。调用顺序必须是
/// 「先写内容、再改 mtime」：反过来的话写盘会把 mtime 又刷成当前时间。
#[cfg(feature = "server")]
pub(crate) fn set_mtime(path: &Path, mtime: std::time::SystemTime) -> std::io::Result<()> {
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_times(std::fs::FileTimes::new().set_modified(mtime))
}

/// 金样断言的上下文串：`<path>:<1-based 行号> (<id>)`。
///
/// 断言失败时靠它定位「哪个 fixture 的第几行、哪条用例」，因此格式被各金样共用。
#[cfg(feature = "server")]
#[must_use]
pub(crate) fn line_ctx(path: &Path, line_no: usize, id: &str) -> String {
    format!("{}:{} ({})", path.display(), line_no + 1, id)
}

/// 逐条读取 JSONL 金样，对每条记录回调 `(path, 0-based line_no, record)`。
///
/// `rel_path` 相对仓库根（如 `fixtures/xxx.jsonl`）。空行（`trim` 后）与 `#`
/// 开头的行跳过；解析失败立即 panic，并打印 `path:line: invalid json` 与原始行，
/// 便于改 fixture 时定位。
///
/// 与旧副本的**唯一**差异：`turn_completion_golden` 过去用
/// `expect("parse golden line")`，现在统一成上面这条可诊断文案。
#[cfg(feature = "server")]
pub(crate) fn for_each_jsonl_record<T, F>(rel_path: &str, mut f: F)
where
    T: DeserializeOwned,
    F: FnMut(&Path, usize, T),
{
    let path = repo_root().join(rel_path);
    let raw =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));

    for (line_no, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let row: T = serde_json::from_str(trimmed).unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid json: {e}\n{trimmed}",
                path.display(),
                line_no + 1
            )
        });
        f(&path, line_no, row);
    }
}

/// 测试用最小 `Message`：`role` 由调用方给字面量，其余可选字段一律 `None`。
///
/// 注意与 [`Message::tool_result`] 的区别：本函数**不**设 `tool_call_id`，用于
/// 只关心 `role` + 正文的历史构造（会话导出、完成判定等金样）。
///
/// 此前 6 个文件各抄了一份同名同义的副本（`session_export` / `turn_completion` /
/// `turn_completion_golden` / `task_level_evidence::verify` / `cm_chat_export::{schema,markdown}`），
/// 任一字段改动都要改 6 处，故收敛于此。
///
/// **`protocol` feature**：`cm_types` 自身受 `protocol` 门控（见 `src/lib.rs`），
/// 无任何 feature 的构建里 `Message` 并不存在，故本函数与上面的 import 一起门控。
#[cfg(feature = "protocol")]
pub(crate) fn msg(role: &str, text: &str) -> Message {
    Message {
        role: role.to_string(),
        content: Some(text.into()),
        reasoning_content: None,
        reasoning_details: None,
        tool_calls: None,
        name: None,
        tool_call_id: None,
    }
}

/// 测试用工具结果消息：正文按 `tool_result` 信封 v1 编码，`tool_call_id` 保持 `None`。
///
/// `summary` 单独给，是因为完成判定要区分「摘要」与「原始输出」；此前 3 份副本里
/// 有一份写死 `summary = name`，调用方补同一个值即可。
///
/// **仅 `server` feature**：`cm_tools` 随 `src/lib.rs` 的 `server` 段一起编译，`protocol`-only
/// 构建（Client WASM / SSE 金样检查）里没有 `crate::cm_tools`。逐函数的门控理由
/// 见模块头。
#[cfg(feature = "server")]
pub(crate) fn tool_env(name: &str, summary: &str, output: &str) -> Message {
    let parsed = crate::cm_tool_result::parse_tool_output(name, output);
    msg(
        "tool",
        &crate::cm_tool_result::encode_tool_message_envelope_v1(
            name,
            summary.to_string(),
            &parsed,
            output,
            None,
        ),
    )
}
