//! 规范会话历史与单次 Agent 回合模型视图的分离。
//!
//! `ModelContextView` 从完整历史克隆派生；同步压缩、摘要与工具编排只修改该视图。
//! 回合结束后仅把**本轮新增段**（`turn_added_start` 之后）的 assistant/tool/时间线写回规范历史。

use crate::agent::context_compaction::ContextCompactionReport;
use crate::types::{
    CRABMATE_CONTEXT_SUMMARY_NAME, CRABMATE_MODEL_CONTEXT_ARTIFACT_NAME, Message, MessageContent,
    user_message_counts_for_branch_truncation,
};

pub const MODEL_CONTEXT_ARTIFACT_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct CanonicalMessageRange {
    pub start: usize,
    pub end: usize,
}

/// 可持久化、可回放的派生视图配方。被移出的原消息仍保留在规范历史中。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct ModelContextArtifact {
    pub schema_version: u32,
    pub model_call_sequence: usize,
    pub canonical_message_count_before_turn: usize,
    pub model_view_message_count: usize,
    pub compaction: ContextCompactionReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_turn_group_ranges: Vec<CanonicalMessageRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summarized_canonical_range: Option<CanonicalMessageRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_tail_kept: Option<usize>,
    /// 该模型调用看到的当前真实用户交互组（含已压缩工具结果），用于重放多轮工具链。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub current_turn_messages: Vec<Message>,
}

impl ModelContextArtifact {
    #[must_use]
    pub fn capture(
        model_call_sequence: usize,
        canonical_message_count_before_turn: usize,
        model_messages: &[Message],
        compaction: ContextCompactionReport,
        summary_tail_kept: Option<usize>,
    ) -> Self {
        let summary_text = model_messages.iter().rev().find_map(|message| {
            (message.role == "user"
                && message.name.as_deref() == Some(CRABMATE_CONTEXT_SUMMARY_NAME))
            .then(|| match &message.content {
                Some(MessageContent::Text(text)) => Some(text.clone()),
                _ => None,
            })
            .flatten()
        });
        let current_turn_messages = model_messages
            .iter()
            .rposition(user_message_counts_for_branch_truncation)
            .map(|start| {
                model_messages[start..]
                    .iter()
                    .filter(|message| {
                        !crate::types::is_server_injected_user_message(message)
                            && !crate::types::is_execution_constraint_ephemeral_system(message)
                            && !crate::types::is_message_excluded_from_llm_context_except_memory(
                                message,
                            )
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        Self {
            schema_version: MODEL_CONTEXT_ARTIFACT_SCHEMA_VERSION,
            model_call_sequence,
            canonical_message_count_before_turn,
            model_view_message_count: model_messages.len(),
            compaction,
            summary_text,
            removed_turn_group_ranges: Vec::new(),
            summarized_canonical_range: None,
            summary_tail_kept,
            current_turn_messages,
        }
    }

    /// 把这次模型调用的压缩结果绑定到 canonical 坐标。
    ///
    /// 顺序有讲究：先算摘要折叠区间，再从**它之后**取被删的交互组。摘要把中间段折叠成
    /// 一条注入行后，视图只剩「摘要 + 尾部」，删组删的是尾部的旧组；若仍从 prefix 头部
    /// 取最旧 N 组，区间会落在摘要区间之前，回放会拼出「错位原文 + 摘要」。
    pub fn bind_canonical_ranges(&mut self, canonical: &[Message]) {
        let prefix_len = self
            .canonical_message_count_before_turn
            .min(canonical.len());
        let prefix = &canonical[..prefix_len];
        self.summarized_canonical_range = self.summary_tail_kept.and_then(|tail| {
            let start = usize::from(
                prefix
                    .first()
                    .is_some_and(|message| message.role == "system"),
            );
            let end = prefix_len.saturating_sub(tail);
            (end > start).then_some(CanonicalMessageRange { start, end })
        });
        let groups_start = self
            .summarized_canonical_range
            .map_or(0, |range| range.end)
            .min(prefix_len);
        self.removed_turn_group_ranges =
            crate::cm_agent::message_pipeline::conversation_turn_groups(&prefix[groups_start..])
                .into_iter()
                .take(self.compaction.removed_turn_groups)
                .map(|group| CanonicalMessageRange {
                    start: group.start.saturating_add(groups_start),
                    end: group.end.saturating_add(groups_start),
                })
                .collect();
    }

    #[must_use]
    pub fn replay_removed_messages(&self, canonical: &[Message]) -> Vec<Message> {
        let mut ranges = self.removed_turn_group_ranges.clone();
        if let Some(range) = self.summarized_canonical_range {
            ranges.push(range);
        }
        ranges.sort_by_key(|range| (range.start, range.end));
        let mut out = Vec::new();
        let mut last_end = 0;
        for range in ranges {
            let start = range.start.max(last_end).min(canonical.len());
            let end = range.end.min(canonical.len());
            if start < end {
                out.extend_from_slice(&canonical[start..end]);
                last_end = end;
            }
        }
        out
    }

    #[must_use]
    pub fn into_marker(self) -> Option<Message> {
        let content = serde_json::to_string(&self).ok()?;
        Some(Message {
            role: "system".to_string(),
            content: Some(MessageContent::Text(content)),
            reasoning_content: None,
            reasoning_details: None,
            tool_calls: None,
            name: Some(CRABMATE_MODEL_CONTEXT_ARTIFACT_NAME.to_string()),
            tool_call_id: None,
        })
    }
}

#[must_use]
pub fn artifacts_from_messages(messages: &[Message]) -> Vec<ModelContextArtifact> {
    messages
        .iter()
        .filter_map(|message| {
            crate::types::is_model_context_artifact_marker(message)
                .then(|| crate::types::message_content_as_str(&message.content))
                .flatten()
                .and_then(|raw| serde_json::from_str(raw).ok())
        })
        .collect()
}

/// 单轮派生模型视图；持有规范历史克隆，不共享可变底层。
#[derive(Clone, Debug)]
pub struct ModelContextView {
    messages: Vec<Message>,
    canonical_message_count_before_turn: usize,
    original_parked_sidecars: Vec<Message>,
    /// **本轮新增段的起点**（视图坐标）：`derive` 时等于 `canonical.len()`，回合内随压缩平移
    /// （由 `RunLoopTurnState::turn_added_start` 同步回来）。
    ///
    /// 这是提交 / 仅追加写回的唯一边界来源——**不再**从视图里倒推「最后一条真实 user 消息」
    /// （续跑等「无新真实用户发言」的回合会因此退到本会话最初那条发言，把历史整段当新增重放）。
    turn_added_start: usize,
}

impl ModelContextView {
    #[must_use]
    pub fn derive(canonical: &[Message]) -> Self {
        Self {
            messages: canonical.to_vec(),
            canonical_message_count_before_turn: canonical.len(),
            original_parked_sidecars: canonical
                .iter()
                .filter(|message| {
                    crate::types::is_chat_timeline_marker(message)
                        || crate::types::is_model_context_artifact_marker(message)
                })
                .cloned()
                .collect(),
            turn_added_start: canonical.len(),
        }
    }

    pub fn messages_mut(&mut self) -> &mut Vec<Message> {
        &mut self.messages
    }

    #[must_use]
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    #[must_use]
    pub const fn canonical_message_count_before_turn(&self) -> usize {
        self.canonical_message_count_before_turn
    }

    /// 本轮新增段的起点（已按当前视图长度 clamp）。
    #[must_use]
    pub fn turn_added_boundary(&self) -> usize {
        self.turn_added_start.min(self.messages.len())
    }

    /// 回合侧（`RunLoopTurnState::turn_added_start`）在压缩平移后写回边界。
    pub fn set_turn_added_start(&mut self, start: usize) {
        self.turn_added_start = start.min(self.messages.len());
    }

    /// 外部（旁路 / 测试）直接压缩改写了 `messages` 后，按**净条数差**平移本轮新增起点。
    ///
    /// 成立的前提是压缩只改动「本轮新增段之前」的区域（删旧前缀 / 摘要折叠中间 / 头部注入），
    /// 本轮新增恒在视图尾部且逐条保留——这与 `context_compaction` / `message_pipeline` 的既有
    /// 契约一致（删组「始终保留最近两组」、摘要按完整交互组边界保留尾部）。
    pub fn shift_turn_added_start_after_compaction(&mut self, len_before: usize) {
        self.turn_added_start =
            shift_turn_added_start(self.turn_added_start, len_before, self.messages.len());
    }

    /// 将派生视图的结构差异提交回规范历史（reconcile，见设计文档 §3.7）。
    ///
    /// 只提交**结构**变化：被移出的连续原文前缀（交由调用方归档）、可选插入的基线摘要、
    /// 以及**本轮新增段**（[`Self::turn_added_boundary`] 之后）的消息。窗口内其后原文逐字保留；
    /// 就地内容改写不回写。
    pub fn commit_current_turn_to(&self, canonical: &mut Vec<Message>) -> StructuralCommit {
        let boundary = self.turn_added_boundary();
        let view_head = &self.messages[..boundary];
        let additions: Vec<Message> = self.messages[boundary..]
            .iter()
            .filter(|message| {
                crate::cm_agent::context_timeline::is_context_window_timeline_marker(message)
                    || !self
                        .original_parked_sidecars
                        .iter()
                        .any(|original| original == *message)
            })
            .cloned()
            .collect();
        // 幂等守卫（`turn_added_start` 之外的第二道保险）：即便边界算错，同一条工具调用也不会
        // 被写第二遍（`conv-autonomy-e2e-*` 的 `tool_call` id ×4）。
        let additions = drop_already_committed_tool_messages(canonical.as_slice(), additions);

        let removed_users = count_real_users(canonical).saturating_sub(count_real_users(view_head));
        let view_summary = last_summary_message(&self.messages).cloned();
        let summary_replaced = match (view_summary.as_ref(), last_summary_message(canonical)) {
            (Some(view), Some(existing)) => view != existing,
            (Some(_), None) => true,
            _ => false,
        };
        let first_removal = if summary_replaced {
            usize::from(
                canonical
                    .first()
                    .is_some_and(|message| message.role == "system"),
            )
        } else {
            nth_real_user_index(canonical, 0).unwrap_or(canonical.len())
        };
        let tail_start = nth_real_user_index(canonical, removed_users)
            .unwrap_or(canonical.len())
            .max(first_removal);
        // 归档恒为**被移出的原文前缀**（§3.8）：旧基线摘要注入条是派生旁注、非原文，
        // 不得混入归档，否则 re-expand 会得到「旧摘要 + 原文」重复。
        let mut removal_start = first_removal;
        while removal_start < tail_start
            && crate::types::is_context_summary_injection(&canonical[removal_start])
        {
            removal_start += 1;
        }
        let archived_prefix = canonical[removal_start..tail_start].to_vec();

        let mut next = canonical[..first_removal].to_vec();
        if summary_replaced && let Some(summary) = view_summary {
            next.push(summary);
        }
        next.extend_from_slice(&canonical[tail_start..]);
        if additions
            .iter()
            .any(crate::cm_agent::context_timeline::is_context_window_timeline_marker)
        {
            crate::cm_agent::context_timeline::strip_context_window_timeline_markers(&mut next);
        }
        let appended = additions.len();
        next.extend(additions);
        let archived_artifacts = enforce_single_artifact(&mut next);
        *canonical = next;

        StructuralCommit {
            archived_prefix,
            prefix_summarized: summary_replaced,
            archived_artifacts,
            appended,
            range_start: removal_start,
            range_end: tail_start,
        }
    }

    /// **仅追加**写回：把本轮新增段（[`Self::turn_added_boundary`] 之后、非 parked sidecar）原样
    /// 追加回 `canonical`，**不移动 / 不删除** canonical 前缀，返回追加条数。
    ///
    /// 用于**中断 / 取消 / 预算暂停**路径：该路径必须仍向调用方返回 `Err`
    /// （`Result<StructuralCommit, _>` 无法回传归档行），若改用 [`Self::commit_current_turn_to`]
    /// 会「前缀被移出但归档行丢失」造成数据丢失；此处只做安全追加，`canonical` 的既有内容逐字保留。
    pub fn append_current_turn_to(&self, canonical: &mut Vec<Message>) -> usize {
        let boundary = self.turn_added_boundary();
        let additions: Vec<Message> = self.messages[boundary..]
            .iter()
            .filter(|message| {
                crate::cm_agent::context_timeline::is_context_window_timeline_marker(message)
                    || !self
                        .original_parked_sidecars
                        .iter()
                        .any(|original| original == *message)
            })
            .cloned()
            .collect();
        // 幂等守卫：同一条工具调用不会因边界算错而被追加第二遍。
        let additions = drop_already_committed_tool_messages(canonical.as_slice(), additions);
        if additions.is_empty() {
            return 0;
        }
        if additions
            .iter()
            .any(crate::cm_agent::context_timeline::is_context_window_timeline_marker)
        {
            crate::cm_agent::context_timeline::strip_context_window_timeline_markers(canonical);
        }
        let appended = additions.len();
        canonical.extend(additions);
        appended
    }
}

/// 结构性提交结果已上移到 `protocol` 层（[`crate::cm_types::StructuralCommit`]）：
/// 存储层（`conversation_store`）需要把它转成归档行，而存储层不应依赖回合编排层
/// （S1-b，见 #1278）。这里 re-export，保持既有 `agent::model_context_view::StructuralCommit`
/// 路径对所有调用点不变。
pub use crate::cm_types::StructuralCommit;

fn count_real_users(messages: &[Message]) -> usize {
    messages
        .iter()
        .filter(|message| user_message_counts_for_branch_truncation(message))
        .count()
}

fn nth_real_user_index(messages: &[Message], n: usize) -> Option<usize> {
    messages
        .iter()
        .enumerate()
        .filter(|(_, message)| user_message_counts_for_branch_truncation(message))
        .nth(n)
        .map(|(index, _)| index)
}

fn last_summary_message(messages: &[Message]) -> Option<&Message> {
    messages.iter().rev().find(|message| {
        message.role == "user" && message.name.as_deref() == Some(CRABMATE_CONTEXT_SUMMARY_NAME)
    })
}

/// 压缩后把「本轮新增起点」从压缩前的视图坐标映射到压缩后的视图坐标：
/// 压缩只改动新增段**之前**的区域 ⇒ 净条数差即位移。
///
/// **越界即契约被破坏**（例如压缩吃到了本轮新增段——删组 `min_groups` / 摘要 tail 的守卫被改坏）。
/// 这时**不**把边界降到 `0`：`0` 的含义是「整段历史都是本轮新增」，正是
/// `conv-autonomy-e2e-*` 重放故障（同一 `tool_call` id ×4）的形态；退到「本轮没有新增」
/// （clamp 到压缩后长度）最多是少写回，不会重复写。
#[must_use]
pub fn shift_turn_added_start(start: usize, len_before: usize, len_after: usize) -> usize {
    let shifted = start as isize + (len_after as isize - len_before as isize);
    if shifted < 0 || shifted > len_after as isize {
        log::warn!(
            target: "crabmate::model_context_view",
            "turn_added_start 平移越界（压缩吃到了本轮新增段？）start={} len_before={} len_after={}",
            start,
            len_before,
            len_after
        );
        return len_after;
    }
    shifted as usize
}

/// assistant 的**调用身份**：`tool_calls[].id`。
///
/// 只有带 id 的消息才有可判定的身份——正文 / 注入条内容相同是合法的，**不能**按内容去重。
/// **必须与 [`tool_response_id`] 分开**：一个 assistant 的 `tool_calls[].id` 与它那条 `tool` 响应的
/// `tool_call_id` 本来就相同（成对），混进同一个集合会把「刚写进去的 assistant + 它自己的响应」
/// 误判成重复（实测：tool 响应被丢，落盘变成「本轮已被用户中断」占位符）。
fn assistant_tool_call_ids(message: &Message) -> Vec<String> {
    message
        .tool_calls
        .as_ref()
        .map(|calls| {
            calls
                .iter()
                .filter(|call| !call.id.is_empty())
                .map(|call| call.id.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// `tool` 响应的身份：`tool_call_id`。
fn tool_response_id(message: &Message) -> Option<String> {
    if message.role != "tool" {
        return None;
    }
    message
        .tool_call_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

/// 写回 canonical 前的**幂等守卫**（LangGraph `add_messages`「同 id 的消息是更新而不是再追加」
/// 的同款精神，这里只丢弃、不改写）：
///
/// - `additions` 里的 assistant：其任一 `tool_calls[].id` 已在 `canonical`（或本批已保留的 assistant）
///   出现过 → 丢弃；
/// - `additions` 里的 `tool` 响应：其 `tool_call_id` 已在 `canonical`（或本批已保留的 `tool` 响应）
///   出现过 → 丢弃。
///
/// 两类 id 各用**自己的**集合（见 [`assistant_tool_call_ids`] 的注释：同一 id 跨角色是配对，不是重复）。
/// 这是 `turn_added_start` 之外的第二道保险：边界一旦算错（如将来又出现「无新真实 user 发言」
/// 的新回合类型），同一条工具调用不会再被写第二遍。
fn drop_already_committed_tool_messages(
    canonical: &[Message],
    additions: Vec<Message>,
) -> Vec<Message> {
    let mut seen_calls: std::collections::HashSet<String> =
        canonical.iter().flat_map(assistant_tool_call_ids).collect();
    let mut seen_responses: std::collections::HashSet<String> =
        canonical.iter().filter_map(tool_response_id).collect();
    let mut kept = Vec::with_capacity(additions.len());
    for message in additions {
        if message.role == "tool" {
            if let Some(id) = tool_response_id(&message) {
                if seen_responses.contains(&id) {
                    continue;
                }
                seen_responses.insert(id);
            }
        } else {
            let ids = assistant_tool_call_ids(&message);
            if ids.iter().any(|id| seen_calls.contains(id)) {
                continue;
            }
            seen_calls.extend(ids);
        }
        kept.push(message);
    }
    kept
}

/// 回收多余的 artifact 旁注：只保留最后 1 条，其余按序返回（见 §3.9）。
fn enforce_single_artifact(messages: &mut Vec<Message>) -> Vec<Message> {
    let indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| crate::types::is_model_context_artifact_marker(message))
        .map(|(index, _)| index)
        .collect();
    let Some((&keep, recycled)) = indices.split_last() else {
        return Vec::new();
    };
    let archived = recycled
        .iter()
        .map(|&index| messages[index].clone())
        .collect();
    let mut cursor = 0usize;
    messages.retain(|_| {
        let index = cursor;
        cursor += 1;
        index == keep || !recycled.contains(&index)
    });
    archived
}

#[cfg(test)]
mod tests;
