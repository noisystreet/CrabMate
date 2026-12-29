//! 会话变更集（`WorkspaceChangelist`）的**落盘**：一张表 + 一个 [`ChangelistPersistence`] 实现。
//!
//! 为什么挂在会话库上：变更集的作用域就是会话（Web `conversation_id` / `long_term_memory_scope_id`），
//! 与会话同寿（`prune` 一起回收）；`POST /config/session/conversation-store` 换库时同一连接一起换。
//!
//! 存的是**两份全文**（`baseline` / `current`）——和内存里那份一致，没有额外的截断/上限：
//! 还原靠的就是它，截断等于「有些文件悄悄不能还原了」。
//!
//! 行是**每作用域一行**（`entries_json` 为首次触碰顺序的数组）：还原语义要求「顺序 + 两份快照」
//! 整体一致，拆成逐行表反而要自己维持两者的事务一致。

use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

pub(super) const CHANGELIST_TABLE: &str = "crabmate_changelist";

/// 单条路径的两份快照（`baseline` = 首次触碰前、`current` = 最近一次写入后；`None` = 当时不存在）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedChangelistEntry {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// 一个作用域的完整变更集（`revision` + 首次触碰顺序的条目）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedChangelist {
    pub revision: u64,
    #[serde(default)]
    pub entries: Vec<PersistedChangelistEntry>,
}

/// 落盘端口：`WorkspaceChangelistRegistry` 只认这个 trait（SQLite 实现在本模块；无库时没有实现）。
///
/// 两个方法都是 **同步** 的：调用点在 `record_mutation` / `mark_restored` 里（工具写盘后的同步钩子）。
/// 一次调用 = 一行 upsert；调用方仍在变更集自己的锁内，天然串行。
pub trait ChangelistPersistence: Send + Sync {
    /// 读出该作用域的变更集；不存在（或读失败）→ `None`。
    ///
    /// 读失败当「没有」：还原入口会因此报「过期 / 无变更集」而不是拿半截状态去写磁盘。
    fn load(&self, scope: &str) -> Option<PersistedChangelist>;
    /// 整段覆盖写该作用域。
    fn save(&self, scope: &str, cl: &PersistedChangelist);
}

/// 建表（幂等）。
pub fn migrate_changelist(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(&format!(
        r#"
        CREATE TABLE IF NOT EXISTS {CHANGELIST_TABLE} (
            scope TEXT NOT NULL PRIMARY KEY,
            revision INTEGER NOT NULL,
            entries_json TEXT NOT NULL,
            updated_at_unix INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_{CHANGELIST_TABLE}_updated ON {CHANGELIST_TABLE}(updated_at_unix);
        "#
    ))
}

/// 读一个作用域的变更集。坏 JSON / 负数 revision 都按「没有」处理（`warn` 一条，不阻断调用方）。
pub fn load_changelist(
    conn: &Connection,
    scope: &str,
) -> Result<Option<PersistedChangelist>, rusqlite::Error> {
    let row: Option<(i64, String)> = conn
        .query_row(
            &format!("SELECT revision, entries_json FROM {CHANGELIST_TABLE} WHERE scope = ?1"),
            params![scope],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((revision, json)) = row else {
        return Ok(None);
    };
    match serde_json::from_str::<Vec<PersistedChangelistEntry>>(&json) {
        Ok(entries) => Ok(Some(PersistedChangelist {
            // `revision` 以列为准（它是「有没有前进」的判据）；`entries_json` 只存条目数组。
            revision: u64::try_from(revision).unwrap_or(0),
            entries,
        })),
        Err(e) => {
            log::warn!(
                target: "crabmate",
                "会话变更集 entries_json 损坏，已按「无变更集」处理 scope={} error={}",
                scope,
                e
            );
            Ok(None)
        }
    }
}

/// 整段覆盖写（`scope` 主键 upsert）。
pub fn save_changelist(
    conn: &Connection,
    scope: &str,
    cl: &PersistedChangelist,
) -> Result<(), rusqlite::Error> {
    let json = match serde_json::to_string(&cl.entries) {
        Ok(j) => j,
        Err(e) => {
            log::error!(
                target: "crabmate",
                "会话变更集序列化失败（不应发生）：scope={} error={}",
                scope,
                e
            );
            return Ok(());
        }
    };
    let rev = i64::try_from(cl.revision).unwrap_or(i64::MAX);
    conn.execute(
        &format!(
            "INSERT INTO {CHANGELIST_TABLE} (scope, revision, entries_json, updated_at_unix) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(scope) DO UPDATE SET revision = ?2, entries_json = ?3, updated_at_unix = ?4"
        ),
        params![scope, rev, json, super::now_unix()],
    )?;
    Ok(())
}

/// 与会话同寿：`ttl_secs == 0` 不过期。
///
/// 与 [`super::prune`] 同一次事务里调用（那条已经带了 `ttl_secs`）；过期的变更集
/// 对应的会话行也会被一起删掉，所以不会出现「会话没了、变更集还在」的孤儿。
pub fn prune_changelist(conn: &Connection, ttl_secs: u64) -> Result<(), rusqlite::Error> {
    if ttl_secs == 0 {
        return Ok(());
    }
    let cutoff = super::now_unix() - ttl_secs as i64;
    conn.execute(
        &format!("DELETE FROM {CHANGELIST_TABLE} WHERE updated_at_unix < ?1"),
        params![cutoff],
    )?;
    Ok(())
}

/// SQLite 实现：**与会话库共用同一条连接**（与 `ConversationBacking::Sqlite` 同一把 `Mutex`）。
pub struct SqliteChangelistPersistence {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteChangelistPersistence {
    pub fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Self { conn }
    }
}

impl ChangelistPersistence for SqliteChangelistPersistence {
    fn load(&self, scope: &str) -> Option<PersistedChangelist> {
        let g = match self.conn.lock() {
            Ok(g) => g,
            Err(e) => {
                log::error!(target: "crabmate", "会话变更集 SQLite 锁失败: {}", e);
                return None;
            }
        };
        match load_changelist(&g, scope) {
            Ok(o) => o,
            Err(e) => {
                log::warn!(
                    target: "crabmate",
                    "会话变更集 SQLite 读取失败 scope={} error={}",
                    scope,
                    e
                );
                None
            }
        }
    }

    fn save(&self, scope: &str, cl: &PersistedChangelist) {
        let g = match self.conn.lock() {
            Ok(g) => g,
            Err(e) => {
                log::error!(target: "crabmate", "会话变更集 SQLite 锁失败: {}", e);
                return;
            }
        };
        if let Err(e) = save_changelist(&g, scope, cl) {
            // 落盘失败不回滚内存里的变更集：本次运行内仍可还原，只是重启后少了这一段。
            log::warn!(
                target: "crabmate",
                "会话变更集 SQLite 写入失败 scope={} error={}",
                scope,
                e
            );
        }
    }
}
