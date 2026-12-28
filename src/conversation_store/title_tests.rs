//! `title` 列（`PATCH /conversation/{conversation_id}` 的落盘面）的存储层不变量。
//!
//! 单开一个文件：`tests.rs` 已贴近 `fn-nloc-ratchet` 的文件行数上限，别往里塞。

use super::*;
use crate::cm_types::Message;

/// 写标题是**窄列写**：不 bump `revision`（否则进行中回合的 CAS 落盘会变 `Conflict`），
/// 也不会被回合落盘的整行覆盖冲掉。
#[test]
fn set_title_does_not_bump_revision_and_survives_save() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn).unwrap();
    let msgs = vec![Message::user_only("hi".to_string())];
    assert_eq!(
        save_if_revision(&conn, "c1", msgs.clone(), None, None, None, None).unwrap(),
        SaveConversationOutcome::Saved
    );
    let before = load(&conn, "c1", 3600).unwrap().expect("exists");
    assert_eq!(before.title, "", "新建行没有显式标题");

    assert!(set_title(&conn, "c1", Some("  发布排查 ")).unwrap());
    let after = load(&conn, "c1", 3600).unwrap().expect("exists");
    assert_eq!(after.title, "发布排查", "写入前须 trim");
    assert_eq!(after.revision, before.revision, "改标题不得 bump revision");

    // 回合落盘（整行覆盖 + CAS）既不该被「改过标题」卡成 Conflict，也不该冲掉标题。
    assert_eq!(
        save_if_revision(
            &conn,
            "c1",
            msgs.clone(),
            None,
            None,
            None,
            Some(before.revision)
        )
        .unwrap(),
        SaveConversationOutcome::Saved
    );
    let after_save = load(&conn, "c1", 3600).unwrap().expect("exists");
    assert_eq!(after_save.title, "发布排查");
    assert_eq!(after_save.revision, before.revision + 1);

    // `None` = 清除显式标题（落空串，读侧回落派生）。
    assert!(set_title(&conn, "c1", None).unwrap());
    assert_eq!(load(&conn, "c1", 3600).unwrap().expect("exists").title, "");

    // 不存在的会话：`false`（调用方据此回 404，不做 upsert）。
    assert!(!set_title(&conn, "missing", Some("x")).unwrap());
}

/// 旧库（无 `title` 列）打开时补列；历史行读回空串 = 从未写过显式标题。
#[test]
fn migrate_adds_title_column_to_legacy_table() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE crabmate_conversations (
            id TEXT NOT NULL PRIMARY KEY,
            messages_json TEXT NOT NULL,
            revision INTEGER NOT NULL,
            updated_at_unix INTEGER NOT NULL
        )",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO crabmate_conversations (id, messages_json, revision, updated_at_unix) \
         VALUES ('old', '{\"version\":1,\"messages\":[]}', 1, 0)",
        [],
    )
    .unwrap();

    migrate(&conn).unwrap();
    let loaded = load(&conn, "old", 0).unwrap().expect("exists");
    assert_eq!(loaded.title, "");
    // 补列之后照样能写。
    assert!(set_title(&conn, "old", Some("补列后可写")).unwrap());
    assert_eq!(
        load(&conn, "old", 0).unwrap().expect("exists").title,
        "补列后可写"
    );
}
