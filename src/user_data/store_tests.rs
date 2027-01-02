//! `user_data::store` 的单元测试。
//!
//! 单独成文件：`store.rs` 逼近 920 行上限（`scripts/fn_nloc_rust_metrics.py`），
//! 拆测试是保持该上限的手段；测试路径仍是 `user_data::store::tests`。

use super::*;
use std::sync::{Mutex, MutexGuard, OnceLock};

fn test_root() -> PathBuf {
    super::test_support::user_data_root()
}

/// 共享 `CM_CRABMATE_USER_DATA_DIR` 下的 `mcp_servers.json` 不可并行写。
fn lock_mcp_servers_tests() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 测试用命名钥匙串（`credential_store` 进程内 HashMap）不可并行读写。
fn lock_named_secret_tests() -> MutexGuard<'static, ()> {
    super::super::credential_store::lock_test_named_secret_suite()
}

/// 共享 `CM_CRABMATE_USER_DATA_DIR` 下的 `prefs.json` 不可并行写（与 `web` 侧测试共用同一把锁）。
fn lock_prefs_tests() -> MutexGuard<'static, ()> {
    super::test_support::lock_prefs()
}

#[test]
fn prefs_roundtrip() {
    let _g = lock_prefs_tests();
    let _root = test_root();
    let p = UserPrefs {
        locale: Some("zh-Hans".to_string()),
        recent_workspace_roots: vec!["/tmp/a".into(), "/tmp/b".into()],
        last_workspace_root: Some("/tmp/a".into()),
        ..UserPrefs::default()
    };
    save_prefs_if_revision(&p, None).expect("save");
    let loaded = load_prefs();
    assert_eq!(loaded.locale.as_deref(), Some("zh-Hans"));
    assert_eq!(
        loaded.recent_workspace_roots,
        vec!["/tmp/a".to_string(), "/tmp/b".to_string()]
    );
    assert_eq!(loaded.last_workspace_root.as_deref(), Some("/tmp/a"));
}

/// #1597：`show_turn_context_inject` 须经读/写往返存活（否则 Client 侧开关刷新即回默认）；
/// 旧 `prefs.json` 缺该键读成 `None`（视为关），缺省值也不落盘。
#[test]
fn prefs_roundtrip_keeps_show_turn_context_inject() {
    let _g = lock_prefs_tests();
    let _root = test_root();
    let p = UserPrefs {
        show_turn_context_inject: Some(true),
        ..UserPrefs::default()
    };
    save_prefs_if_revision(&p, None).expect("save");
    assert_eq!(load_prefs().show_turn_context_inject, Some(true));

    let legacy: UserPrefs = serde_json::from_str(r#"{"schema_version":1,"locale":"zh"}"#)
        .expect("legacy prefs json without the new key");
    assert_eq!(legacy.show_turn_context_inject, None);

    let serialized = serde_json::to_value(UserPrefs::default()).expect("serialize");
    assert!(
        serialized.get("show_turn_context_inject").is_none(),
        "缺省 None 不应落成 `null` 键：{serialized}"
    );
}

/// 两条读法的分工（`#1621`）：
/// - `load_prefs` 是**进程内稳定快照**（绕过本进程改盘不反映 —— 否则 system prompt 的语言
///   会被别的进程在调用中途改掉）；
/// - `load_prefs_fresh` 直接读盘、**不写缓存**，跨进程写后立刻可见（`GET /user-data/prefs`
///   走它，不然「冲突 → 重读 → 重试」拿着旧 revision 死循环）。
#[test]
fn prefs_cache_is_sticky_while_fresh_read_sees_out_of_band_edits() {
    let _g = lock_prefs_tests();
    let root = test_root();
    let p = UserPrefs {
        locale: Some("en-US".to_string()),
        ..UserPrefs::default()
    };
    save_prefs_if_revision(&p, None).expect("save");
    assert_eq!(load_prefs().locale.as_deref(), Some("en-US"));

    // 直接改盘（模拟另一个进程）。
    std::fs::write(
        prefs_path(&root),
        serde_json::to_string(&UserPrefs::default()).expect("serialize"),
    )
    .expect("overwrite on disk");
    assert_eq!(
        load_prefs().locale.as_deref(),
        Some("en-US"),
        "load_prefs 是进程内稳定快照：盘上改动不反映"
    );
    assert_eq!(
        load_prefs_fresh().locale,
        None,
        "fresh 读必须看到盘上新值（GET 靠它拿新 revision）"
    );

    // 经 save_prefs_if_revision 写回则同步刷新缓存。
    let p2 = UserPrefs {
        locale: Some("ja".to_string()),
        ..UserPrefs::default()
    };
    save_prefs_if_revision(&p2, None).expect("save2");
    assert_eq!(load_prefs().locale.as_deref(), Some("ja"));
}

/// `#1621`：prefs 的条件写 —— 过期 `expected_revision` 必须冲突且**不写盘**；命中则 +1。
#[test]
fn save_prefs_if_revision_bumps_revision_and_conflicts() {
    let _g = lock_prefs_tests();
    let _root = test_root();
    // 起手把这份共享文件落成一个已知 revision，避免受其它用例残留影响。
    save_prefs_if_revision(&UserPrefs::default(), None).expect("seed");
    let base = load_prefs().revision;

    let p1 = UserPrefs {
        locale: Some("zh".to_string()),
        ..UserPrefs::default()
    };
    let rev1 = save_prefs_if_revision(&p1, Some(base)).expect("命中 revision 应成功");
    assert_eq!(rev1, base + 1);

    // 过期 expected（另一个写者还在用 base）⇒ 冲突，且盘上仍是先到者的内容。
    let p2 = UserPrefs {
        locale: Some("en".to_string()),
        ..UserPrefs::default()
    };
    let err = save_prefs_if_revision(&p2, Some(base)).expect_err("过期 revision 必须冲突");
    assert_eq!(
        err,
        UserDataWriteError::Conflict {
            expected: base,
            actual: base + 1
        }
    );
    assert_eq!(load_prefs().locale.as_deref(), Some("zh"), "冲突不得写盘");

    // 命中当前 revision 才能写。
    let rev2 = save_prefs_if_revision(&p2, Some(base + 1)).expect("命中当前 revision 应成功");
    assert_eq!(rev2, base + 2);
    assert_eq!(load_prefs().locale.as_deref(), Some("en"));
    assert_eq!(load_prefs().revision, base + 2);

    // 旧 Client 不带 `If-Match`（`None`）⇒ 无条件写，但 revision 仍递增。
    let rev3 = save_prefs_if_revision(&p1, None).expect("无条件写应成功");
    assert_eq!(rev3, base + 3);
}

/// `#1689`：`llm_overrides.json` 的条件写 —— 过期 `expected_revision` 必须冲突且**不写盘**；
/// 命中则 +1；不带（旧 Client）＝无条件写，但 revision 仍递增。
#[test]
fn save_llm_overrides_if_revision_conflicts_on_stale_revision() {
    let _g = lock_prefs_tests();
    let _root = test_root();
    // 已知起点，避免受其它用例残留影响。
    let base = save_llm_overrides_if_revision(&LlmOverridesFile::default(), None).expect("seed");

    let with_models = LlmOverridesFile {
        client_llm: crate::user_data::LlmEndpointOverride {
            model: Some("deepseek-flash".to_string()),
            ..Default::default()
        },
        saved_models: vec![
            serde_json::json!({"api_base": "https://example.invalid/v1", "model": "m1"}),
        ],
        ..LlmOverridesFile::default()
    };
    let rev1 =
        save_llm_overrides_if_revision(&with_models, Some(base)).expect("命中 revision 应成功");
    assert_eq!(rev1, base + 1);

    // 持旧视图的写者（`saved_models` 为空）还在用 base ⇒ 冲突，盘上仍是先到者的内容。
    let stale = LlmOverridesFile::default();
    let err =
        save_llm_overrides_if_revision(&stale, Some(base)).expect_err("过期 revision 必须冲突");
    assert_eq!(
        err,
        UserDataWriteError::Conflict {
            expected: base,
            actual: rev1
        }
    );
    let loaded = load_llm_overrides();
    assert_eq!(loaded.revision, rev1);
    assert_eq!(
        loaded.saved_models.len(),
        1,
        "冲突不得写盘：先到者的 saved_models 必须留着"
    );

    // 命中当前 revision 才能写；旧 Client（`None`）无条件写，revision 仍 +1。
    let rev2 =
        save_llm_overrides_if_revision(&stale, Some(rev1)).expect("命中当前 revision 应成功");
    assert_eq!(rev2, rev1 + 1);
    assert!(load_llm_overrides().saved_models.is_empty());
    let rev3 = save_llm_overrides_if_revision(&with_models, None).expect("无条件写应成功");
    assert_eq!(rev3, rev2 + 1);
}

/// `#1689`：新写路径同样在跨进程排他锁里做 read-compare-write（与 prefs 那条同形）。
/// 两线程各写 N 次，最终 `revision` 必须恰好 +2N —— 少了说明没串行化。
#[test]
fn concurrent_llm_overrides_writes_never_lose_a_revision() {
    let _g = lock_prefs_tests();
    let _root = test_root();
    let start = save_llm_overrides_if_revision(&LlmOverridesFile::default(), None).expect("seed");
    let per_thread = 25usize;

    let handles: Vec<_> = (0..2)
        .map(|t| {
            std::thread::spawn(move || {
                for i in 0..per_thread {
                    let file = LlmOverridesFile {
                        execution_mode: Some(format!("t{t}-{i}")),
                        ..LlmOverridesFile::default()
                    };
                    save_llm_overrides_if_revision(&file, None).expect("并发无条件写应成功");
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("join writer thread");
    }

    assert_eq!(
        load_llm_overrides().revision,
        start + 2 * per_thread as u64,
        "并发写不得丢修订号（丢了说明 read-compare-write 没串行化）"
    );
}

/// `#1689`：读路径上的遗留 `api_key` 清洗**也是一次写盘** —— 必须抬 `revision` 并把新值回给读者
/// （否则持旧 `If-Match` 的写入照样成功，乐观锁形同虚设；且这次写回会把别人刚写的字段抹掉）。
#[test]
fn llm_overrides_scrub_bumps_revision() {
    let _g = lock_prefs_tests();
    let root = test_root();
    std::fs::create_dir_all(&root).expect("create user data root");
    let path = llm_path(&root);
    std::fs::write(
        &path,
        serde_json::json!({
            "revision": 3,
            "saved_models": [{
                "api_base": "https://store-test.invalid/v1",
                "model": "model-scrub-revision",
                "api_key": "example-token"
            }]
        })
        .to_string(),
    )
    .expect("write legacy overrides");

    let loaded = load_llm_overrides();
    assert_eq!(
        loaded.revision, 4,
        "清洗写回须 +1 且回给读者（GET 的 ETag 与 body 同值）"
    );
    let on_disk: LlmOverridesFile =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read overrides"))
            .expect("parse overrides");
    assert_eq!(on_disk.revision, 4);

    // 已无遗留 ⇒ 再读不写盘，revision 不动。
    assert_eq!(load_llm_overrides().revision, 4);
}

/// `#1621`：sessions 侧同一套条件写（`revision` 按工作区桶各自计数）。
#[test]
fn save_web_sessions_if_revision_conflicts_on_stale_revision() {
    let ws = "/tmp/crabmate-cas-test-ws";
    let file = |active: &str| WebSessionsFile {
        active_session_id: Some(active.to_string()),
        sessions: serde_json::json!([{"id": "s1", "title": "t"}]),
        ..WebSessionsFile::default()
    };
    let rev1 = save_web_sessions_if_revision(ws, &file("a"), None).expect("首写");
    let rev2 = save_web_sessions_if_revision(ws, &file("b"), Some(rev1)).expect("命中应成功");
    assert_eq!(rev2, rev1 + 1);

    let err = save_web_sessions_if_revision(ws, &file("c"), Some(rev1))
        .expect_err("过期 revision 必须冲突");
    assert_eq!(
        err,
        UserDataWriteError::Conflict {
            expected: rev1,
            actual: rev2
        }
    );
    assert_eq!(
        load_web_sessions(ws).active_session_id.as_deref(),
        Some("b"),
        "冲突不得写盘：先到者的 active_session_id 必须留着"
    );
}

/// `#1621`：**读-比较-写必须在跨进程排他锁里** —— 否则并发写者会读到同一个旧 `revision`、
/// 双双写成同一个新值（丢修订号）。两线程各写 N 次，最终 `revision` 必须恰好 +2N。
#[test]
fn concurrent_unconditional_writes_never_lose_a_revision() {
    let _g = lock_prefs_tests();
    let _root = test_root();
    let start = save_prefs_if_revision(&UserPrefs::default(), None).expect("seed");
    let per_thread = 25usize;

    let handles: Vec<_> = (0..2)
        .map(|t| {
            std::thread::spawn(move || {
                for i in 0..per_thread {
                    let p = UserPrefs {
                        locale: Some(format!("t{t}-{i}")),
                        ..UserPrefs::default()
                    };
                    save_prefs_if_revision(&p, None).expect("并发无条件写应成功");
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("join writer thread");
    }

    let end = load_prefs_fresh().revision;
    assert_eq!(
        end,
        start + 2 * per_thread as u64,
        "并发写不得丢修订号（丢了说明 read-compare-write 没串行化）"
    );
}

#[test]
fn llm_overrides_migrates_saved_model_key_out_of_json() {
    // `#1689`：与本文件里的 llm_overrides 条件写用例共用一把锁（同一个 `llm_overrides.json`）。
    let _g = lock_prefs_tests();
    let root = test_root();
    std::fs::create_dir_all(&root).expect("create user data root");
    let path = llm_path(&root);
    std::fs::write(
        &path,
        serde_json::json!({
            "saved_models": [{
                "api_base": "https://store-test.invalid/v1",
                "model": "model-store-migration",
                "api_key": "example-token"
            }]
        })
        .to_string(),
    )
    .expect("write old overrides");

    let loaded = load_llm_overrides();

    let saved = loaded.saved_models[0]
        .as_object()
        .expect("saved model object");
    assert!(!saved.contains_key("api_key"));
    assert_eq!(saved.get("has_api_key"), Some(&Value::Bool(false)));
    let persisted: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("read overrides"))
            .expect("parse overrides");
    assert!(
        persisted["saved_models"][0].get("api_key").is_none(),
        "persisted llm_overrides must not contain API keys"
    );
    assert_eq!(
        persisted["saved_models"][0].get("has_api_key"),
        Some(&Value::Bool(false))
    );
}

#[test]
fn normalize_assigns_slug_from_name() {
    let _root = test_root();
    use crate::user_data::SCHEMA_VERSION;
    use crate::user_data::types::{McpServerEntry, McpServersFile};
    let file = normalize_mcp_servers_file(McpServersFile {
        schema_version: SCHEMA_VERSION,
        global_enabled: true,
        tool_timeout_secs: 60,
        servers: vec![McpServerEntry {
            id: "mcp_test".into(),
            name: "My Server".into(),
            slug: String::new(),
            command: "echo mcp".into(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            cwd: None,
            url: None,
            headers: std::collections::BTreeMap::new(),
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        }],
    })
    .expect("normalize");
    assert_eq!(file.servers[0].slug, "my_server");
}

#[test]
fn merge_preserves_structured_launch_fields() {
    let _root = test_root();
    let _mcp_lock = lock_mcp_servers_tests();
    use crate::user_data::SCHEMA_VERSION;
    use crate::user_data::types::{McpServerEntry, McpServersFile};
    use std::collections::BTreeMap;
    let mut env = BTreeMap::new();
    env.insert("RUST_LOG".into(), "warn".into());
    let stored = McpServersFile {
        schema_version: SCHEMA_VERSION,
        global_enabled: true,
        tool_timeout_secs: 60,
        servers: vec![McpServerEntry {
            id: "mcp_x".into(),
            name: "X".into(),
            slug: "x".into(),
            command: "fanalyzer".into(),
            args: vec!["mcp".into(), "serve".into()],
            env,
            cwd: Some("/tmp/ws".into()),
            url: None,
            headers: BTreeMap::new(),
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }],
    };
    save_mcp_servers(&stored).expect("save");
    let incoming = McpServersFile {
        schema_version: SCHEMA_VERSION,
        global_enabled: true,
        tool_timeout_secs: 90,
        servers: vec![McpServerEntry {
            id: "mcp_x".into(),
            name: "X Renamed".into(),
            slug: String::new(),
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
            url: None,
            headers: std::collections::BTreeMap::new(),
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }],
    };
    let merged = merge_mcp_commands_from_stored(incoming);
    assert_eq!(merged.servers[0].command, "fanalyzer");
    assert_eq!(merged.servers[0].args, vec!["mcp", "serve"]);
    assert_eq!(
        merged.servers[0].env.get("RUST_LOG").map(String::as_str),
        Some("warn")
    );
    assert_eq!(merged.servers[0].cwd.as_deref(), Some("/tmp/ws"));
}

#[test]
fn mcp_bearer_secret_roundtrip_and_public_flag() {
    let _root = test_root();
    let _secrets = lock_named_secret_tests();
    write_secret_mcp_bearer("mcp_remote1", "tok-secret").expect("write");
    assert!(mcp_bearer_is_set("mcp_remote1"));
    assert_eq!(
        read_secret_mcp_bearer("mcp_remote1").as_deref(),
        Some("tok-secret")
    );
    let file = McpServersFile {
        schema_version: SCHEMA_VERSION,
        global_enabled: true,
        tool_timeout_secs: 60,
        servers: vec![McpServerEntry {
            id: "mcp_remote1".into(),
            name: "R".into(),
            slug: "r".into(),
            command: String::new(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            cwd: None,
            url: Some("https://example.com/mcp".into()),
            headers: std::collections::BTreeMap::new(),
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }],
    };
    let pub_file = mcp_servers_file_public(&file);
    assert!(pub_file.servers[0].has_bearer);
    assert!(pub_file.servers[0].has_url);
    write_secret_mcp_bearer("mcp_remote1", "").expect("clear");
    assert!(!mcp_bearer_is_set("mcp_remote1"));
}

#[test]
fn legacy_plaintext_secret_files_are_ignored() {
    let root = test_root();
    let _mcp_lock = lock_mcp_servers_tests();
    let _secrets_lock = lock_named_secret_tests();
    write_secret_web_api_bearer("").expect("clear web");
    write_secret_mcp_bearer("mcp_migration_test", "").expect("clear mcp");

    let secrets = root.join("secrets");
    std::fs::create_dir_all(&secrets).expect("create secrets dir");
    std::fs::write(secrets.join("web_api_bearer"), "web-example-token").expect("write web");
    std::fs::write(
        secrets.join("mcp_bearer_mcp_migration_test"),
        "mcp-example-token",
    )
    .expect("write mcp");

    // 钥匙串是唯一来源：旧明文文件既不读入，也不提供回退。
    assert_eq!(read_secret_web_api_bearer(), None);
    assert_eq!(read_secret_mcp_bearer("mcp_migration_test"), None);
    assert!(!mcp_bearer_is_set("mcp_migration_test"));
}

#[test]
fn save_mcp_servers_clears_removed_server_bearer() {
    let _root = test_root();
    let _mcp_lock = lock_mcp_servers_tests();
    let _secrets = lock_named_secret_tests();
    write_secret_mcp_bearer("mcp_to_remove", "tok-remove-me").expect("write");
    assert!(mcp_bearer_is_set("mcp_to_remove"));
    let with_server = McpServersFile {
        schema_version: SCHEMA_VERSION,
        global_enabled: true,
        tool_timeout_secs: 60,
        servers: vec![McpServerEntry {
            id: "mcp_to_remove".into(),
            name: "Temp".into(),
            slug: "temp".into(),
            command: String::new(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            cwd: None,
            url: Some("https://example.com/mcp".into()),
            headers: std::collections::BTreeMap::new(),
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }],
    };
    save_mcp_servers(&with_server).expect("save with server");
    let kept = McpServersFile {
        schema_version: SCHEMA_VERSION,
        global_enabled: true,
        tool_timeout_secs: 60,
        servers: vec![McpServerEntry {
            id: "mcp_kept".into(),
            name: "Kept".into(),
            slug: "kept".into(),
            command: "true".into(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            cwd: None,
            url: None,
            headers: std::collections::BTreeMap::new(),
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }],
    };
    save_mcp_servers(&kept).expect("save without removed id");
    assert!(!mcp_bearer_is_set("mcp_to_remove"));
}
