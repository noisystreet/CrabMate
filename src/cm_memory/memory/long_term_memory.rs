//! 长期记忆：注入模型上下文（`prepare`）与显式读写（`long_term_remember` / `long_term_forget` / `long_term_memory_list`）。
//!
//! - **作用域**：当前仅 `conversation_id`。
//! - **安全**：索引前截断正文；日志不输出全文。无 Web 鉴权时勿依赖其隔离性（见 README）。
//! - 回合结束后索引见 `long_term_memory_index`。

use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use log::{debug, info, warn};
use rusqlite::Connection;

use crate::cm_config::{AgentConfig, LongTermMemoryVectorBackend};
use crate::cm_memory::memory::long_term_memory_recall as recall;
use crate::cm_memory::memory::long_term_memory_store::{
    self, MemoryListFilter, MemoryProjectionRow, MemoryRow,
};
use crate::cm_types::text_utils::preview_chars;
use crate::cm_types::{
    CRABMATE_LONG_TERM_MEMORY_NAME, Message, is_chat_ui_separator, is_long_term_memory_injection,
};

pub(super) fn clamp_text(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let t = s.trim();
    if t.chars().count() <= max {
        return t.to_string();
    }
    let mut out = String::new();
    for ch in t.chars().take(max) {
        out.push(ch);
    }
    out.push('…');
    out
}

pub(super) fn chunk_text(s: &str, max_chunk: usize) -> Vec<String> {
    let s = s.trim();
    if s.is_empty() {
        return Vec::new();
    }
    if max_chunk == 0 || s.len() <= max_chunk {
        return vec![s.to_string()];
    }
    let mut out = Vec::new();
    for part in s.split("\n\n") {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if p.chars().count() <= max_chunk {
            out.push(p.to_string());
        } else {
            let mut start = 0;
            let chars: Vec<char> = p.chars().collect();
            while start < chars.len() {
                let end = (start + max_chunk).min(chars.len());
                out.push(chars[start..end].iter().collect());
                start = end;
            }
        }
    }
    if out.is_empty() {
        out.push(clamp_text(s, max_chunk));
    }
    out
}

fn validate_explicit_remember_scope_and_text<'a>(
    cfg: &AgentConfig,
    scope_id: &'a str,
    text: &str,
) -> Result<(&'a str, String), String> {
    if !cfg.long_term_memory.long_term_memory_enabled {
        return Err("长期记忆未启用（long_term_memory_enabled = false）".to_string());
    }
    let scope = scope_id.trim();
    if scope.is_empty() {
        return Err("长期记忆作用域为空（无会话 id）".to_string());
    }
    let text = clamp_text(
        text,
        cfg.long_term_memory.long_term_memory_max_chars_per_chunk,
    );
    if text.is_empty() {
        return Err("记忆正文为空".to_string());
    }
    Ok((scope, text))
}

/// 进程内共享：SQLite 连接与索引错误计数。
///
/// 本地向量嵌入（原 `fastembed` 后端）已随 #1634 移除，故不再持有嵌入器。
pub struct LongTermMemoryRuntime {
    pub(super) conn: Arc<Mutex<Connection>>,
    pub index_errors: AtomicU64,
}

impl LongTermMemoryRuntime {
    pub fn open(path: &Path) -> Result<Arc<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let conn = long_term_memory_store::open_file(path)?;
        Ok(Arc::new(Self {
            conn: Arc::new(Mutex::new(conn)),
            index_errors: AtomicU64::new(0),
        }))
    }

    /// 与会话库共用已打开的 SQLite 连接（表已由 `open_conversation_sqlite` 迁移）。
    pub fn new_shared_sqlite(conn: Arc<Mutex<Connection>>) -> Arc<Self> {
        Arc::new(Self {
            conn,
            index_errors: AtomicU64::new(0),
        })
    }

    /// 与会话库共用同一文件时，仅迁移表（连接已由 `open_conversation_sqlite` 打开）。
    pub fn migrate_on_connection(conn: &Connection) -> Result<(), rusqlite::Error> {
        long_term_memory_store::migrate(conn)
    }

    /// 在 `prepare_messages_for_model` 之前调用：按配置注入一条 `user`（或跳过）。
    pub fn prepare_messages(
        self: &Arc<Self>,
        cfg: &AgentConfig,
        scope_id: Option<&str>,
        messages: &mut Vec<Message>,
    ) {
        if !cfg.long_term_memory.long_term_memory_enabled {
            return;
        }
        let Some(scope) = scope_id.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        messages.retain(|m| !is_long_term_memory_injection(m));

        let query = last_user_query_for_memory(messages);
        let Some(q) = query else {
            return;
        };
        let q = clamp_text(q, 4096);
        if q.is_empty() {
            return;
        }

        let rows = {
            let g = match self.conn.lock() {
                Ok(x) => x,
                Err(_) => return,
            };
            match long_term_memory_store::list_for_scope(
                &g,
                scope,
                cfg.long_term_memory.long_term_memory_max_entries,
            ) {
                Ok(r) => r,
                Err(e) => {
                    warn!(target: "crabmate", "长期记忆读取失败 scope_len={} error={}", scope.len(), e);
                    return;
                }
            }
        };

        if rows.is_empty() {
            return;
        }

        let Some(picked) = self.pick_ranked_memory_chunks(cfg, rows, &q) else {
            return;
        };

        let Some(body) = Self::format_ltm_injection_body(
            picked.as_slice(),
            cfg.long_term_memory.long_term_memory_inject_max_chars,
        ) else {
            return;
        };

        let insert_at = system_insert_index(messages);
        messages.insert(
            insert_at,
            Message {
                role: "user".to_string(),
                content: Some(body.into()),
                reasoning_content: None,
                reasoning_details: None,
                tool_calls: None,
                name: Some(CRABMATE_LONG_TERM_MEMORY_NAME.to_string()),
                tool_call_id: None,
            },
        );
    }

    fn warn_unwired_vector_backend(backend: LongTermMemoryVectorBackend) {
        if matches!(
            backend,
            LongTermMemoryVectorBackend::Qdrant | LongTermMemoryVectorBackend::Pgvector
        ) {
            debug!(
                target: "crabmate",
                "长期记忆向量后端 {:?} 未接外部服务，回退关键词检索",
                backend
            );
        }
    }

    fn pick_ranked_memory_chunks(
        &self,
        cfg: &AgentConfig,
        rows: Vec<MemoryRow>,
        query: &str,
    ) -> Option<Vec<recall::RecallPick>> {
        let top_k = cfg.long_term_memory.long_term_memory_top_k;
        let prioritize = cfg
            .long_term_memory
            .long_term_memory_prioritize_experience_recall;
        let backend = cfg.long_term_memory.long_term_memory_vector_backend;
        let total_rows = rows.len();
        // #1634：本地向量嵌入已移除 —— 召回只有「关键词 + 标签 + 经验优先」这一条路径。
        // 未接入的外部后端（qdrant / pgvector）在 `finalize` 就被拒，这里只是留痕。
        Self::warn_unwired_vector_backend(backend);
        let picked = recall::keyword_rank_rows(top_k, rows, query, prioritize);
        // 供实测校准关键词打分（`keyword_overlap_score` 的命中率分布）：观察真实会话的分数。
        debug!(
            target: "crabmate",
            "长期记忆召回：候选 {} 条，命中 {} 条（top_k={}，top1={:.3}，路径=keyword）",
            total_rows,
            picked.len(),
            top_k,
            picked.first().map(|p| p.0).unwrap_or(0.0),
        );
        if picked.is_empty() {
            None
        } else {
            Some(picked)
        }
    }

    fn format_ltm_injection_body(picked: &[recall::RecallPick], budget: usize) -> Option<String> {
        let mut body = String::from(
            "以下为与当前问题可能相关的长期记忆（【经验 #id】为可复用提炼；【显式记忆 #id】为显式写入；[记忆 #id] 为回合摘要；可用 long_term_memory_list 核对；若无关请忽略）：\n\n",
        );
        let mut used = 0usize;
        for (_score, id, t, role) in picked.iter() {
            if used >= budget {
                break;
            }
            let entry = recall::format_recall_entry(*id, role, t);
            // 预算按字符计：用字节（`.len()`）比对会让中文实际注入量只有配额约 1/3。
            let entry_chars = entry.chars().count();
            if used + entry_chars > budget {
                let remain = budget.saturating_sub(used);
                if remain > 8 {
                    body.push_str(&preview_chars(&entry, remain));
                }
                break;
            }
            body.push_str(&entry);
            used += entry_chars;
        }
        if body.chars().count() < 80 {
            return None;
        }
        Some(body)
    }

    /// 回合成功结束后异步索引本轮 user/assistant，并按配置尝试自动沉淀经验。
    pub fn spawn_turn_memory_postprocess(
        self: Arc<Self>,
        cfg: Arc<AgentConfig>,
        scope_id: String,
        messages: Vec<Message>,
    ) {
        if !cfg.long_term_memory.long_term_memory_enabled {
            return;
        }
        if scope_id.trim().is_empty() {
            return;
        }
        if !cfg.long_term_memory.long_term_memory_async_index {
            return;
        }
        tokio::spawn(async move {
            let rt = Arc::clone(&self);
            if let Err(e) = Self::turn_memory_postprocess_blocking(rt, &cfg, &scope_id, &messages) {
                self.index_errors
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                warn!(
                    target: "crabmate",
                    "长期记忆回合后处理失败 scope_len={} error={}",
                    scope_id.len(),
                    e
                );
            }
        });
    }

    fn turn_memory_postprocess_blocking(
        rt: Arc<LongTermMemoryRuntime>,
        cfg: &AgentConfig,
        scope_id: &str,
        messages: &[Message],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Self::index_turn_blocking(rt.as_ref(), cfg, scope_id, messages)?;
        if cfg
            .long_term_memory
            .long_term_memory_auto_summarize_experience
        {
            Self::auto_summarize_experience_blocking(Arc::clone(&rt), cfg, scope_id, messages)?;
        }
        Ok(())
    }

    fn auto_summarize_experience_blocking(
        rt: Arc<LongTermMemoryRuntime>,
        cfg: &AgentConfig,
        scope_id: &str,
        messages: &[Message],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let Some((experience, tags)) =
            crate::cm_memory::memory::auto_summarize_experience::draft_auto_experience_from_turn(
                messages,
            )
        else {
            return Ok(());
        };
        match rt.summarize_experience_remember_blocking(
            cfg,
            scope_id,
            &experience,
            &tags,
            None,
            "auto_summarize_experience",
        ) {
            Ok(id) => {
                info!(
                    target: "crabmate",
                    "长期记忆：已自动沉淀经验 memory_id={id} scope_len={}",
                    scope_id.len()
                );
            }
            Err(e) => {
                debug!(
                    target: "crabmate",
                    "长期记忆：自动沉淀跳过或失败 error={e}"
                );
            }
        }
        Ok(())
    }

    /// 显式写入长期记忆（工具 `long_term_remember`）；`ttl_secs` 为 `None` 表示永不过期（仍受条数上限淘汰）。
    pub fn explicit_remember_blocking(
        self: &Arc<Self>,
        cfg: &AgentConfig,
        scope_id: &str,
        text: &str,
        tags: &[String],
        ttl_secs: Option<u64>,
    ) -> Result<i64, String> {
        self.summarize_experience_remember_blocking(cfg, scope_id, text, tags, ttl_secs, "explicit")
    }

    /// 经验写入（`summarize_experience` 工具或回合后自动沉淀）；`source_role` 区分来源。
    pub fn summarize_experience_remember_blocking(
        self: &Arc<Self>,
        cfg: &AgentConfig,
        scope_id: &str,
        text: &str,
        tags: &[String],
        ttl_secs: Option<u64>,
        source_role: &str,
    ) -> Result<i64, String> {
        let (scope, text) = validate_explicit_remember_scope_and_text(cfg, scope_id, text)?;
        let tags_json = serde_json::to_string(tags).map_err(|e| format!("tags 序列化失败: {e}"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let expires_at = ttl_secs.map(|s| now + s as i64);
        let conn = self
            .conn
            .lock()
            .map_err(|e| format!("长期记忆 SQLite 锁失败: {e}"))?;
        if long_term_memory_store::has_duplicate_text(&conn, scope, &text)
            .map_err(|e| format!("去重检查失败: {e}"))?
        {
            return Err("与已有记忆正文重复，已跳过写入".to_string());
        }

        let id = long_term_memory_store::insert_explicit_chunk(
            &conn,
            scope,
            &text,
            source_role,
            &tags_json,
            expires_at,
            None,
        )
        .map_err(|e| format!("写入长期记忆失败: {e}"))?;
        long_term_memory_store::delete_oldest_beyond(
            &conn,
            scope,
            cfg.long_term_memory.long_term_memory_max_entries,
        )
        .map_err(|e| format!("长期记忆淘汰失败: {e}"))?;
        Ok(id)
    }

    /// 按 id 或正文删除（工具 `long_term_forget`）。
    pub fn explicit_forget_blocking(
        &self,
        cfg: &AgentConfig,
        scope_id: &str,
        id: Option<i64>,
        text: Option<&str>,
        explicit_only: bool,
    ) -> Result<usize, String> {
        if !cfg.long_term_memory.long_term_memory_enabled {
            return Err("长期记忆未启用".to_string());
        }
        let scope = scope_id.trim();
        if scope.is_empty() {
            return Err("长期记忆作用域为空".to_string());
        }
        let conn = self
            .conn
            .lock()
            .map_err(|e| format!("长期记忆 SQLite 锁失败: {e}"))?;
        if let Some(i) = id {
            return long_term_memory_store::delete_by_id_for_scope(&conn, scope, i)
                .map_err(|e| format!("删除失败: {e}"));
        }
        let Some(t) = text.map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("须提供 memory_id 或 memory_text 之一".to_string());
        };
        long_term_memory_store::delete_matching_text(&conn, scope, t, explicit_only)
            .map_err(|e| format!("删除失败: {e}"))
    }

    /// 列出最近记忆条目（工具 `long_term_memory_list`）。
    pub fn list_recent_blocking(
        &self,
        cfg: &AgentConfig,
        scope_id: &str,
        limit: usize,
    ) -> Result<String, String> {
        if !cfg.long_term_memory.long_term_memory_enabled {
            return Err("长期记忆未启用".to_string());
        }
        let scope = scope_id.trim();
        if scope.is_empty() {
            return Err("长期记忆作用域为空".to_string());
        }
        let lim = limit.clamp(1, 64);
        let conn = self
            .conn
            .lock()
            .map_err(|e| format!("长期记忆 SQLite 锁失败: {e}"))?;
        let rows = long_term_memory_store::list_recent_for_scope(&conn, scope, lim)
            .map_err(|e| format!("读取失败: {e}"))?;
        if rows.is_empty() {
            return Ok("（当前作用域无未过期记忆条目）".to_string());
        }
        let mut out =
            String::from("以下为长期记忆条目（从新到旧；expires 为 Unix 秒，空表示不过期）：\n\n");
        for (i, (id, text, kind, exp, tags)) in rows.iter().enumerate() {
            let exp_s = exp
                .map(|x| x.to_string())
                .unwrap_or_else(|| "—".to_string());
            let preview = preview_chars(text, 200);
            out.push_str(&format!(
                "{}. id={} kind={} expires={} tags={}\n   {}\n\n",
                i + 1,
                id,
                kind,
                exp_s,
                tags,
                preview
            ));
        }
        Ok(out)
    }

    /// Web `GET /memory/list` 的投影列表 + 同过滤条件下的总数（**不含** `embedding`）。
    ///
    /// 返回 `(页内行, 该过滤条件下总数)`；`limit` / `offset` 分页由存储层处理。
    pub fn list_projected_for_scope_blocking(
        &self,
        scope_id: &str,
        filter: &MemoryListFilter<'_>,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<MemoryProjectionRow>, i64), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| format!("长期记忆 SQLite 锁失败: {e}"))?;
        let rows = long_term_memory_store::list_projected_for_scope(
            &conn, scope_id, filter, limit, offset,
        )
        .map_err(|e| format!("读取长期记忆列表失败: {e}"))?;
        let total = long_term_memory_store::count_projected_for_scope(&conn, scope_id, filter)
            .map_err(|e| format!("统计长期记忆条数失败: {e}"))?;
        Ok((rows, total))
    }

    /// Web `DELETE /memory/{id}`：按 `(scope_id, id)` 删除，返回删除行数（0 表示不存在，幂等）。
    pub fn delete_by_id_for_scope_blocking(
        &self,
        scope_id: &str,
        id: i64,
    ) -> Result<usize, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| format!("长期记忆 SQLite 锁失败: {e}"))?;
        long_term_memory_store::delete_by_id_for_scope(&conn, scope_id, id)
            .map_err(|e| format!("删除长期记忆失败: {e}"))
    }
}

fn system_insert_index(messages: &[Message]) -> usize {
    let mut i = 0;
    while i < messages.len() && messages[i].role == "system" {
        i += 1;
    }
    i
}

fn last_user_query_for_memory(messages: &[Message]) -> Option<&str> {
    for m in messages.iter().rev() {
        if m.role != "user" {
            continue;
        }
        if crate::cm_types::server_injected_user::is_runtime_refreshed_injection(m) {
            continue;
        }
        let c = crate::cm_types::message_content_as_str(&m.content)?.trim();
        if c.is_empty() {
            continue;
        }
        return Some(c);
    }
    None
}

fn preceding_user_text(messages: &[Message], before: usize) -> Option<&str> {
    let mut j = before;
    while j > 0 {
        j -= 1;
        let u = &messages[j];
        if u.role != "user" {
            continue;
        }
        if is_long_term_memory_injection(u) {
            continue;
        }
        let uc = crate::cm_types::message_content_as_str(&u.content)?.trim();
        if uc.is_empty() {
            continue;
        }
        return Some(uc);
    }
    None
}

/// 最后一轮「用户提问 → 助手终答」（无 `tool_calls`）的正文对。
pub fn last_user_assistant_final_pair_for_turn(messages: &[Message]) -> Option<(&str, &str)> {
    let mut i = messages.len();
    while i > 0 {
        i -= 1;
        let m = &messages[i];
        if m.role != "assistant" || m.tool_calls.is_some() {
            continue;
        }
        if is_chat_ui_separator(m) {
            continue;
        }
        let ac = crate::cm_types::message_content_as_str(&m.content)?.trim();
        if ac.is_empty() {
            continue;
        }
        let uc = preceding_user_text(messages, i)?;
        return Some((uc, ac));
    }
    None
}

/// 为 `ToolContext` 准备长期记忆运行时与会话 id；未启用或缺运行时返回 `(None, None)`。
pub fn tool_context_memory_extras(
    cfg: &AgentConfig,
    ltm: Option<Arc<LongTermMemoryRuntime>>,
    scope_id: Option<&str>,
) -> (Option<Arc<LongTermMemoryRuntime>>, Option<String>) {
    if !cfg.long_term_memory.long_term_memory_enabled {
        return (None, None);
    }
    let Some(rt) = ltm else {
        return (None, None);
    };
    let scope = scope_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::string::ToString::to_string);
    (Some(rt), scope)
}
