//! 会话标题的**唯一**一份口径 + `PATCH /conversation/{conversation_id}` 的请求/响应契约。
//!
//! 标题的权威在 serve 的会话记录（[`docs/design/conversation_management_api.md`] §2 的翻案：
//! 旧结论「不采纳，标题权威在 Client」的前提随 TUI 拆仓失效——TUI 没有本地侧栏索引）。
//! Client 侧栏行里的 `title` 自此只是**缓存**：绑定了 `server_conversation_id` 的行以本模块
//! 算出来的字为准，未绑定（或服务端 404）才回落到本地值。
//!
//! 为什么把「派生」也放这里：同一个 `conversation_id` 在三个客户端里各算一遍「首条真实用户
//! 消息」（还要跳过长期记忆 / 变更集 / 首轮工作区画像等注入条）是同一个缺口的三份拷贝。
//! `GET /conversation/messages`、`PATCH` 的响应与将来的会话列表都只调
//! [`resolve_conversation_title`]，派生判据取自
//! [`crate::cm_types::user_message_counts_for_branch_truncation`]（与 `POST /chat/branch` 同一个
//! 「真实用户发言」定义）。
//!
//! [`docs/design/conversation_management_api.md`]: ../docs/design/conversation_management_api.md

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::cm_types::Message;

/// 会话标题的**字符**上限（按 `char` 计，不是字节——中文标题 200 字 ≈ 600 字节）。
///
/// 写入校验（[`normalize_explicit_conversation_title`]）与派生截断
/// （[`derive_conversation_title`]）共用同一个常量：两处各写一个数字，读回来就会出现
/// 「显式标题能写 200 字、派生标题只有 60 字」的不一致。
pub const CONVERSATION_TITLE_MAX_CHARS: usize = 200;

/// 标题从哪来。`none` 表示既没写过显式标题、也没有可派生的用户消息（空会话 / 只有注入条）。
///
/// 服务端**不**给「新会话」这类展示文案：占位字由客户端决定（i18n 在 UI 侧）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConversationTitleSource {
    /// 显式写过（`PATCH /conversation/{id}`），原样回显。
    Explicit,
    /// 未写过：从首条**真实**用户消息派生（空白折叠 + 截到 [`CONVERSATION_TITLE_MAX_CHARS`]）。
    Derived,
    /// 没有标题可给。
    None,
}

impl ConversationTitleSource {
    /// 线上的取值（与 `serde(rename_all = "snake_case")` 一致，日志与文档用它）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Derived => "derived",
            Self::None => "none",
        }
    }
}

/// 校验并规范化**要写入**的显式标题：`trim`、拒控制字符（含换行与制表）、限长。
///
/// `Err` 是可直接展示给用户的中文原因（handler 放进 400 `INVALID_CONVERSATION_TITLE`）。
/// 空 / 纯空白刻意**不是**「清除」——清除的语义是 JSON `null`（见 [`ConversationTitlePatch`]），
/// 混在一起会让客户端拼错一个字段就悄悄抹掉用户的标题。
pub fn normalize_explicit_conversation_title(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("标题不能为空或纯空白；要清除显式标题请传 null".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("标题不能含控制字符或换行".to_string());
    }
    let n = trimmed.chars().count();
    if n > CONVERSATION_TITLE_MAX_CHARS {
        return Err(format!(
            "标题过长（{n} 字符，上限 {CONVERSATION_TITLE_MAX_CHARS}）"
        ));
    }
    Ok(trimmed.to_string())
}

/// 从会话消息派生标题：首条**真实**用户消息（跳过各类 `user.name` 注入条）。
///
/// 空白折叠成单空格；纯空白正文视为无可派生（返回 `None`，不返回空串）。
pub fn derive_conversation_title(messages: &[Message]) -> Option<String> {
    let first = messages
        .iter()
        .find(|m| crate::cm_types::user_message_counts_for_branch_truncation(m))?;
    let plain = crate::cm_types::message_content_plain_for_chat_display(&first.content);
    let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = collapsed
        .chars()
        .take(CONVERSATION_TITLE_MAX_CHARS)
        .collect();
    let out = truncated.trim_end().to_string();
    if out.is_empty() { None } else { Some(out) }
}

/// 生效标题 = 显式优先，否则派生。返回 `(标题, 来源)`，两者必须成对使用：
/// 只看 `title` 会把「派生」误当成用户改过的名字。
pub fn resolve_conversation_title(
    explicit: Option<&str>,
    messages: &[Message],
) -> (Option<String>, ConversationTitleSource) {
    if let Some(t) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return (Some(t.to_string()), ConversationTitleSource::Explicit);
    }
    match derive_conversation_title(messages) {
        Some(t) => (Some(t), ConversationTitleSource::Derived),
        None => (None, ConversationTitleSource::None),
    }
}

/// `PATCH /conversation/{conversation_id}` 请求体。
///
/// `title` 是**三态**：
/// - `"新标题"` → 写显式标题（`trim` 后校验，见 [`normalize_explicit_conversation_title`]）；
/// - `null` → 清除显式标题，回落到派生；
/// - 缺字段 → 400 `EMPTY_CONVERSATION_TITLE_PATCH`（不猜意图）。
///
/// **不**用 `deny_unknown_fields`（与 [`crate::cm_api_contract::session_state`] 的
/// `ConversationStatePatch` 同取向）：键名拼错（`{"name": …}`）按「没给 `title`」处理、落本端点
/// 自己的 400 机器可读错误，而不是在 axum 的 `Json` 提取阶段变成 **422** + serde 原文——本端点
/// 的响应表只声明了 400/401/404/500，不该多长一种错误体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConversationTitlePatch {
    /// 三态见类型文档；schema 按可空字符串投影（`Option<Option<_>>` 的嵌套 null 在
    /// OpenAPI 里表达不出，靠这段说明补足）。
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub title: Option<Option<String>>,
}

/// 把「字段在场 + 值为 `null`」与「字段缺失」分开：前者 `Some(None)`，后者走 `default` 得 `None`。
fn double_option<'de, D>(de: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(de).map(Some)
}

/// `PATCH /conversation/{conversation_id}` 响应：写入后**生效**的标题。
///
/// 回带整份生效视图（含 `title_source`），Client 不必再打一次
/// `GET /conversation/messages` 才知道自己看到的是显式名还是派生名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConversationTitleView {
    pub conversation_id: String,
    /// 生效标题；`None` = 没有可展示的字（`title_source == "none"`），由客户端决定占位。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 标题来源：`explicit` / `derived` / `none`。
    pub title_source: ConversationTitleSource,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm_types::Message;

    fn user(text: &str) -> Message {
        Message::user_only(text.to_string())
    }

    #[test]
    fn normalize_trims_and_accepts_plain_text() {
        assert_eq!(
            normalize_explicit_conversation_title("  排查发布脚本  ").expect("ok"),
            "排查发布脚本"
        );
    }

    #[test]
    fn normalize_rejects_blank_and_control_chars() {
        assert!(normalize_explicit_conversation_title("").is_err());
        assert!(normalize_explicit_conversation_title("   \t \n ").is_err());
        // 换行夹在中间不被 trim 掉，必须拒：标题是单行元数据。
        assert!(normalize_explicit_conversation_title("第一行\n第二行").is_err());
        assert!(normalize_explicit_conversation_title("a\u{7}b").is_err());
    }

    #[test]
    fn normalize_limit_counts_chars_not_bytes() {
        let at_limit = "标".repeat(CONVERSATION_TITLE_MAX_CHARS);
        assert!(normalize_explicit_conversation_title(&at_limit).is_ok());
        let over = "标".repeat(CONVERSATION_TITLE_MAX_CHARS + 1);
        assert!(normalize_explicit_conversation_title(&over).is_err());
    }

    #[test]
    fn derive_skips_injected_user_messages() {
        let msgs = vec![
            Message::system_only("system prompt".to_string()),
            Message::user_first_turn_workspace_context("工作区画像".to_string()),
            Message::user_only("帮我看下 CI 为什么红了".to_string()),
            Message::user_only("第二条不该被选中".to_string()),
        ];
        assert_eq!(
            derive_conversation_title(&msgs).as_deref(),
            Some("帮我看下 CI 为什么红了")
        );
    }

    #[test]
    fn derive_collapses_whitespace_and_truncates() {
        let msg = user("  第一行\n\n  第二行\t第三行  ");
        assert_eq!(
            derive_conversation_title(&[msg]).as_deref(),
            Some("第一行 第二行 第三行")
        );
        let long = user(&"字".repeat(CONVERSATION_TITLE_MAX_CHARS + 10));
        assert_eq!(
            derive_conversation_title(&[long]).map(|t| t.chars().count()),
            Some(CONVERSATION_TITLE_MAX_CHARS)
        );
    }

    #[test]
    fn derive_returns_none_when_no_real_user_message() {
        let msgs = vec![
            Message::system_only("s".to_string()),
            Message::user_first_turn_workspace_context("ctx".to_string()),
        ];
        assert_eq!(derive_conversation_title(&msgs), None);
        assert_eq!(derive_conversation_title(&[]), None);
    }

    #[test]
    fn resolve_prefers_explicit_over_derived() {
        let msgs = vec![user("原名")];
        let (t, s) = resolve_conversation_title(Some("用户改过的名"), &msgs);
        assert_eq!(t.as_deref(), Some("用户改过的名"));
        assert_eq!(s, ConversationTitleSource::Explicit);

        let (t, s) = resolve_conversation_title(None, &msgs);
        assert_eq!(t.as_deref(), Some("原名"));
        assert_eq!(s, ConversationTitleSource::Derived);

        // 空串按「没写」处理：库里 `TEXT NOT NULL DEFAULT ''` 读回来就是空串。
        let (_, s) = resolve_conversation_title(Some("  "), &msgs);
        assert_eq!(s, ConversationTitleSource::Derived);

        let (t, s) = resolve_conversation_title(None, &[]);
        assert_eq!(t, None);
        assert_eq!(s, ConversationTitleSource::None);
    }

    #[test]
    fn patch_body_distinguishes_null_from_missing_field() {
        let cleared: ConversationTitlePatch = serde_json::from_str(r#"{"title":null}"#).unwrap();
        assert_eq!(cleared.title, Some(None));

        let set: ConversationTitlePatch = serde_json::from_str(r#"{"title":"新名"}"#).unwrap();
        assert_eq!(set.title, Some(Some("新名".to_string())));

        let empty: ConversationTitlePatch = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.title, None);

        // 拼错的键**不**变成 axum 的 422：解析成功但 `title` 缺字段 → handler 回
        // 本端点自己的 400 `EMPTY_CONVERSATION_TITLE_PATCH`。
        let typo: ConversationTitlePatch = serde_json::from_str(r#"{"name":"新名"}"#).unwrap();
        assert_eq!(typo.title, None);
    }

    /// 派生判据必须与 `GET /conversation/messages` 的可见行过滤**同源**：
    /// 客户端拿快照自己找「第一条可见 user」得到的是同一个字。
    /// 任一侧改了过滤规则而未同步，这条会红。
    #[test]
    fn derive_matches_first_visible_user_row_of_get_snapshot() {
        let msgs = vec![
            Message::system_only("system prompt".to_string()),
            Message::user_first_turn_workspace_context("工作区画像".to_string()),
            Message::user_only("真正的问题".to_string()),
            Message::system_only("tail".to_string()),
        ];
        let visible = crate::cm_types::filter_messages_for_web_client_snapshot(&msgs);
        let expected = visible
            .iter()
            .find(|m| m.role == "user")
            .map(|m| crate::cm_types::message_content_plain_for_chat_display(&m.content));
        assert_eq!(
            derive_conversation_title(&msgs),
            expected.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        );
    }

    #[test]
    fn title_source_serializes_snake_case() {
        for (variant, wire) in [
            (ConversationTitleSource::Explicit, "explicit"),
            (ConversationTitleSource::Derived, "derived"),
            (ConversationTitleSource::None, "none"),
        ] {
            assert_eq!(variant.as_str(), wire);
            assert_eq!(
                serde_json::to_string(&variant).expect("serialize"),
                format!("\"{wire}\"")
            );
        }
    }
}
