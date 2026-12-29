//! `crabmate_changelist` 表：建表 / 读 / 写 / TTL 淘汰 / 坏数据兜底。

use std::sync::{Arc, Mutex};

use super::changelist_store::{CHANGELIST_TABLE, SqliteChangelistPersistence};
use super::changelist_store::{
    ChangelistPersistence, PersistedChangelist, PersistedChangelistEntry, load_changelist,
    migrate_changelist, prune_changelist, save_changelist,
};
use super::migrate;

fn conn() -> rusqlite::Connection {
    let c = rusqlite::Connection::open_in_memory().expect("sqlite");
    migrate(&c).expect("migrate"); // 父模块的 migrate 里已含 changelist 建表
    c
}

fn entry(path: &str, baseline: Option<&str>, current: Option<&str>) -> PersistedChangelistEntry {
    PersistedChangelistEntry {
        path: path.to_string(),
        baseline: baseline.map(str::to_string),
        current: current.map(str::to_string),
    }
}

#[test]
fn save_load_roundtrip_keeps_order_and_none_fields() {
    let c = conn();
    assert!(load_changelist(&c, "conv-1").expect("load empty").is_none());

    let cl = PersistedChangelist {
        revision: 7,
        entries: vec![
            entry("new.txt", None, Some("created")),
            entry("mod.txt", Some("old"), Some("new")),
            entry("del.txt", Some("bye"), None),
        ],
    };
    save_changelist(&c, "conv-1", &cl).expect("save");
    let got = load_changelist(&c, "conv-1")
        .expect("load")
        .expect("exists");
    assert_eq!(got, cl);
    assert_eq!(
        got.entries[0].baseline, None,
        "None 必须原样回来（= 当时不存在）"
    );
    assert_eq!(
        got.entries[2].current, None,
        "None 必须原样回来（= 会话内删了）"
    );
    // 另一个作用域互不影响。
    assert!(load_changelist(&c, "conv-2").expect("load other").is_none());
}

#[test]
fn save_overwrites_same_scope() {
    let c = conn();
    let mut cl = PersistedChangelist {
        revision: 1,
        entries: vec![entry("a.txt", Some("x"), Some("y"))],
    };
    save_changelist(&c, "conv-1", &cl).expect("save");
    cl.revision = 2;
    cl.entries.push(entry("b.txt", None, Some("z")));
    save_changelist(&c, "conv-1", &cl).expect("save again");

    let got = load_changelist(&c, "conv-1")
        .expect("load")
        .expect("exists");
    assert_eq!(got.revision, 2);
    assert_eq!(got.entries.len(), 2);
    let n: i64 = c
        .query_row(
            &format!("SELECT COUNT(*) FROM {CHANGELIST_TABLE}"),
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(n, 1, "每作用域一行（upsert，不是追加）");
}

#[test]
fn corrupt_entries_json_is_treated_as_missing() {
    let c = conn();
    c.execute(
        &format!(
            "INSERT INTO {CHANGELIST_TABLE} (scope, revision, entries_json, updated_at_unix) \
             VALUES ('conv-bad', 3, 'not json', 0)"
        ),
        [],
    )
    .expect("insert bad row");
    assert!(
        load_changelist(&c, "conv-bad").expect("load").is_none(),
        "坏 JSON 按「没有变更集」处理，不 panic 也不返回半截状态"
    );
}

#[test]
fn prune_drops_only_expired_scopes() {
    let c = conn();
    let fresh = PersistedChangelist {
        revision: 1,
        entries: vec![entry("a.txt", None, Some("x"))],
    };
    save_changelist(&c, "fresh", &fresh).expect("save fresh");
    // 手写一条「很旧」的行（updated_at_unix = 0）。
    save_changelist(&c, "old", &fresh).expect("save old");
    c.execute(
        &format!("UPDATE {CHANGELIST_TABLE} SET updated_at_unix = 0 WHERE scope = 'old'"),
        [],
    )
    .expect("age old row");

    prune_changelist(&c, 60).expect("prune");
    assert!(load_changelist(&c, "old").expect("load").is_none());
    // ttl = 0 = 不过期：什么都不删。
    assert!(
        load_changelist(&c, "fresh").expect("load").is_some(),
        "刚写的那条不该被删"
    );
    save_changelist(&c, "zombie", &fresh).expect("save zombie");
    c.execute(
        &format!("UPDATE {CHANGELIST_TABLE} SET updated_at_unix = 0 WHERE scope = 'zombie'"),
        [],
    )
    .expect("age zombie");
    prune_changelist(&c, 0).expect("prune ttl=0");
    assert!(
        load_changelist(&c, "zombie").expect("load").is_some(),
        "ttl=0 表示不过期"
    );
}

#[test]
fn sqlite_persistence_port_roundtrips() {
    let c = Arc::new(Mutex::new(conn()));
    let port = SqliteChangelistPersistence::new(Arc::clone(&c));
    assert!(port.load("conv-1").is_none());

    let cl = PersistedChangelist {
        revision: 5,
        entries: vec![entry("a.txt", Some("old"), Some("new"))],
    };
    port.save("conv-1", &cl);
    assert_eq!(port.load("conv-1").expect("load"), cl);

    // 端口写进去的，换一个端口（同一连接）也读得到 —— 即「重启后仍可还原」的落盘面。
    let port2 = SqliteChangelistPersistence::new(c);
    assert_eq!(port2.load("conv-1").expect("load via port2"), cl);
}

#[test]
fn migrate_changelist_is_idempotent() {
    let c = conn();
    migrate_changelist(&c).expect("re-migrate");
}
