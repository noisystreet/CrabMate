//! 长期记忆「回合后索引」：把本轮 user/assistant 分块写入 SQLite。
//!
//! 与 `long_term_memory` 同属一个运行时（`LongTermMemoryRuntime`），拆出独立文件以控制单文件行数。
//!
//! #1634：本地向量嵌入（`fastembed`）已移除，本模块只写文本块，不再计算 / 回填向量；
//! 老库里遗留的 `embedding` 列保持原样（召回侧同样不再读它）。

use crate::cm_config::AgentConfig;
use crate::cm_memory::memory::long_term_memory::{
    LongTermMemoryRuntime, chunk_text, clamp_text, last_user_assistant_final_pair_for_turn,
};
use crate::cm_memory::memory::long_term_memory_store;
use crate::cm_types::Message;

/// 回合索引写入的单条分块（正文 + 角色标识）。
type LongTermIndexTurnChunk = (String, &'static str);
/// [`LongTermMemoryRuntime::index_turn_chunks_to_store`] 的返回值。
type LongTermIndexTurnChunks =
    Result<Option<Vec<LongTermIndexTurnChunk>>, Box<dyn std::error::Error + Send + Sync>>;

impl LongTermMemoryRuntime {
    /// 索引本轮 user/assistant 分块。
    pub(super) fn index_turn_blocking(
        rt: &LongTermMemoryRuntime,
        cfg: &AgentConfig,
        scope_id: &str,
        messages: &[Message],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let Some(to_store) = Self::index_turn_chunks_to_store(cfg, messages)? else {
            return Ok(());
        };
        Self::store_index_chunks(rt, cfg, scope_id, to_store)
    }

    /// 写入本回合分块（同文本去重 + 超限淘汰）。
    fn store_index_chunks(
        rt: &LongTermMemoryRuntime,
        cfg: &AgentConfig,
        scope_id: &str,
        to_store: Vec<LongTermIndexTurnChunk>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let conn = rt
            .conn
            .lock()
            .map_err(|e| format!("长期记忆 SQLite 锁失败: {e}"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let auto_expires = (cfg.long_term_memory.long_term_memory_default_ttl_secs > 0)
            .then_some(now + cfg.long_term_memory.long_term_memory_default_ttl_secs as i64);
        for (text, role) in to_store {
            if long_term_memory_store::has_duplicate_text(&conn, scope_id, &text)? {
                continue;
            }
            // `None`：不再有向量列写入（老行里的向量只作历史留存）。
            long_term_memory_store::insert_chunk(&conn, scope_id, &text, role, auto_expires, None)?;
            long_term_memory_store::delete_oldest_beyond(
                &conn,
                scope_id,
                cfg.long_term_memory.long_term_memory_max_entries,
            )?;
        }
        Ok(())
    }

    /// 若本回合无需写入长期记忆，返回 `Ok(None)`。
    fn index_turn_chunks_to_store(
        cfg: &AgentConfig,
        messages: &[Message],
    ) -> LongTermIndexTurnChunks {
        if !cfg.long_term_memory.long_term_memory_auto_index_turns {
            return Ok(None);
        }
        let Some((user_t, asst_t)) = last_user_assistant_final_pair_for_turn(messages) else {
            return Ok(None);
        };
        let user_t = clamp_text(
            user_t,
            cfg.long_term_memory.long_term_memory_max_chars_per_chunk,
        );
        let asst_t = clamp_text(
            asst_t,
            cfg.long_term_memory.long_term_memory_max_chars_per_chunk,
        );
        if user_t.len() < cfg.long_term_memory.long_term_memory_min_chars_to_index
            && asst_t.len() < cfg.long_term_memory.long_term_memory_min_chars_to_index
        {
            return Ok(None);
        }
        let max = cfg.long_term_memory.long_term_memory_max_chars_per_chunk;
        let mut to_store: Vec<LongTermIndexTurnChunk> = Vec::new();
        for part in chunk_text(&user_t, max) {
            to_store.push((part, "user"));
        }
        for part in chunk_text(&asst_t, max) {
            to_store.push((part, "assistant"));
        }
        Ok(Some(to_store))
    }
}
