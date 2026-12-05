//! 运行时工作区绑定的持久化。
//!
//! 「声明省略 workspace ⇒ 待绑定」的实例，ctl 状态记录里的 `workspace` 一直是 `None`；
//! 用户在 Client 里绑定/复位后，只有 serve 内存知道新值。把新值写回 ctl 指定的文件，
//! `crabmatectl restart` / `supervise` 才能在重建启动规格时恢复它，而不是退回待绑定。
//!
//! 落盘路径由 ctl 通过私有环境变量 `CRABMATECTL_WORKSPACE_FILE` 注入（实例 home 下的
//! `.workspace-bound`）。未注入时是空操作——CLI 直启的 serve 不应在任意 cwd 留文件。

use std::path::{Path, PathBuf};

/// ctl 注入的落盘路径环境变量名；内部契约，不对用户开放。
const ENV_WORKSPACE_BINDING_FILE: &str = "CRABMATECTL_WORKSPACE_FILE";

/// 把当前工作区覆盖值写回 ctl 指定的位置；非 ctl 实例（未注入 env）直接跳过。
pub(crate) async fn persist(value: &str) {
    let Some(path) = std::env::var_os(ENV_WORKSPACE_BINDING_FILE).map(PathBuf::from) else {
        return;
    };
    persist_to(&path, value).await;
}

async fn persist_to(path: &Path, value: &str) {
    // 用 JSON 字符串而不是裸文本：空字符串是合法值（复位到默认目录），不能被读成空文件。
    let body = match serde_json::to_vec(value) {
        Ok(body) => body,
        Err(e) => {
            log::warn!("序列化工作区绑定失败：{e}");
            return;
        }
    };
    // 临时文件 + rename：写到一半崩溃时旧值仍完整可读，不会留下坏 JSON。
    // 调用方在持有 workspace 写锁期间调用，同一实例的写入因此串行。
    let tmp = tmp_path(path);
    if let Err(e) = tokio::fs::write(&tmp, body).await {
        log::warn!("写入工作区绑定临时文件失败 path={} err={e}", tmp.display());
        return;
    }
    if let Err(e) = tokio::fs::rename(&tmp, path).await {
        log::warn!("替换工作区绑定失败 path={} err={e}", path.display());
        let _ = tokio::fs::remove_file(&tmp).await;
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut tmp = path.to_path_buf();
    tmp.as_mut_os_string().push(".tmp");
    tmp
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_fixtures::tempdir;

    #[tokio::test]
    async fn persists_json_string_and_tolerates_missing_dir() {
        let dir = tempdir("ws_binding");
        let path = dir.join(".workspace-bound");
        persist_to(&path, "/tmp/proj").await;
        assert_eq!(
            tokio::fs::read_to_string(&path).await.expect("读回"),
            "\"/tmp/proj\""
        );

        // 空字符串（复位）也要落成合法 JSON，而不是空文件。
        persist_to(&path, "").await;
        assert_eq!(
            tokio::fs::read_to_string(&path).await.expect("读回"),
            "\"\""
        );
        assert!(!tmp_path(&path).exists(), "临时文件应被 rename 掉");

        // 目录不存在时只记日志，不 panic。
        persist_to(&dir.join("missing/.workspace-bound"), "/x").await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
