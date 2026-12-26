//! `cm_ctl::run`（CLI 分派）的单元测试。
//!
//! 单独成文件：`run.rs` 逼近 920 行上限（`scripts/fn_nloc_rust_metrics.py`），
//! 拆测试是保持该上限的手段；测试路径仍是 `cm_ctl::run::tests`。

use super::*;
use crate::cm_ctl::ops;
use crate::cm_ctl::paths::CtlPaths;
use crate::cm_ctl::port_pool::PortPool;
use crate::cm_ctl::supervise::{StartSpec, Step, plan};
use std::collections::BTreeMap;

fn cmd(name: Option<&str>) -> StartCmd {
    StartCmd {
        name: name.map(str::to_string),
        all: false,
        instances_file: None,
        dry_run: true,
        serve_config: None,
        port: None,
        yes: false,

        env_file: None,
        timeout_secs: 10,
    }
}

fn ctx_at(dir: &std::path::Path) -> Ctx {
    Ctx {
        paths: CtlPaths::for_test(dir),
        pool: PortPool::default_pool(),
    }
}

fn start(name: &str) -> Step {
    Step::Start {
        name: name.to_string(),
        spec: StartSpec {
            workspace: Some("/tmp/nope".to_string()),
            serve_config: None,
            port: None,
            env: BTreeMap::new(),
            env_file_env: CredEnv::default(),
            profile: None,
            profile_fingerprint: None,
            no_tools: false,
        },
        restart: false,
        reason: "测试".to_string(),
    }
}

/// 既没给名字、也没给 `--all`：必须是用法错误，而不是「起了一个空名字的实例」。
#[test]
fn up_without_name_or_all_is_missing_name() {
    let tmp = std::env::temp_dir();
    let e = start_args(&ctx_at(&tmp), &cmd(None), None).expect_err("应报错");
    assert_eq!(e.error_code, "missing_name");
}

#[test]
fn all_with_instance_name_is_conflicting_flags() {
    let mut c = cmd(Some("proj-a"));
    c.all = true;
    assert_eq!(
        reject_name_with_all(&c).expect_err("应报错").error_code,
        "conflicting_flags"
    );
}

/// 单实例参数在批量模式下必须报错：静默忽略会让人以为 `--port` 生效了。
#[test]
fn all_rejects_single_instance_flags() {
    let mut c = cmd(None);
    c.port = Some(8080);
    assert_eq!(
        reject_single_instance_flags(&c)
            .expect_err("应报错")
            .error_code,
        "conflicting_flags"
    );

    let mut c = cmd(None);
    c.yes = true;
    assert_eq!(
        reject_single_instance_flags(&c)
            .expect_err("应报错")
            .error_code,
        "conflicting_flags"
    );

    // 都不给时不得报错（批量模式本来就该零参数跑）
    assert!(reject_single_instance_flags(&cmd(None)).is_ok());
}

/// 只有 `Start` 进入执行集合：回收是 `supervise` 的事。
#[test]
fn starts_only_drops_everything_but_start() {
    let steps = vec![
        Step::Running { name: "a".into() },
        start("b"),
        Step::Stop {
            name: "c".into(),
            reason: "测试".into(),
        },
        Step::Skipped {
            name: "d".into(),
            reason: "测试".into(),
        },
    ];
    let kept = starts_only(steps);
    assert_eq!(kept.len(), 1, "只应保留 Start：{kept:?}");
    assert!(matches!(&kept[0], Step::Start { name, .. } if name == "b"));
}

/// 声明里 `enabled = false` 的实例不能被 `up --all` 启动
/// （`plan` 把它判成 `Skipped`，而这里只留 `Start`）。
#[test]
fn plan_filter_excludes_disabled_declaration() {
    let dir = std::env::temp_dir().join(format!(
        "cm_ctl_up_all_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    crate::test_fixtures::mkdir_private(dir.join("config")).expect("建目录");
    let ctx = ctx_at(&dir);
    let decl = dir.join("config").join("instances.toml");
    std::fs::write(
        &decl,
        "[instances.on]\nworkspace = \"/tmp/nope-on\"\n\n\
             [instances.off]\nworkspace = \"/tmp/nope-off\"\nenabled = false\n",
    )
    .expect("写声明");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&decl, std::fs::Permissions::from_mode(0o600)).expect("权限");

    let file = instances::load(&decl).expect("读声明");
    let kept = starts_only(plan(&ctx, &file).expect("计划"));
    assert!(
        kept.iter()
            .any(|s| matches!(s, Step::Start { name, .. } if name == "on")),
        "启用的实例应进入启动集合：{kept:?}"
    );
    assert!(
        !kept
            .iter()
            .any(|s| matches!(s, Step::Start { name, .. } if name == "off")),
        "disabled 的实例不该被启动：{kept:?}"
    );
}

fn scoped_start(name: &str) -> supervise::Step {
    supervise::Step::Start {
        name: name.to_string(),
        spec: supervise::StartSpec {
            workspace: Some("/tmp/nope".to_string()),
            serve_config: None,
            port: None,
            env: std::collections::BTreeMap::new(),
            env_file_env: CredEnv::default(),
            profile: None,
            profile_fingerprint: None,
            no_tools: false,
        },
        restart: false,
        reason: "测试".to_string(),
    }
}

/// 限定范围时，**别的实例的步骤**（尤其 `Stop` / 孤儿回收）必须一起被丢掉：
/// 「守护这一个」不能变成「顺手停掉没让我停的东西」。
#[test]
fn scoped_drops_other_instances_including_stops() {
    let steps = vec![
        scoped_start("a"),
        supervise::Step::Stop {
            name: "b".to_string(),
            reason: "声明中已不存在".to_string(),
        },
        supervise::Step::Running {
            name: "c".to_string(),
        },
    ];
    let kept = supervise::scoped(steps, Some("a"));
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(matches!(&kept[0], supervise::Step::Start { name, .. } if name == "a"));
}

/// 目标实例**自己的** `Stop` 要留下：声明判给它的（如 `enabled = false`）仍是事实。
#[test]
fn scoped_keeps_target_stop_and_none_keeps_all() {
    let steps = vec![
        supervise::Step::Stop {
            name: "a".to_string(),
            reason: "声明为 enabled = false".to_string(),
        },
        supervise::Step::Stop {
            name: "b".to_string(),
            reason: "声明中已不存在".to_string(),
        },
    ];
    let kept = supervise::scoped(steps.clone(), Some("a"));
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(matches!(&kept[0], supervise::Step::Stop { name, .. } if name == "a"));

    // `None` = 整份声明：默认行为必须与引入范围之前逐字一致
    assert_eq!(supervise::scoped(steps, None).len(), 2);
}

/// 范围裁剪必须作用在**真实计划**上，而不只是那个纯函数：加范围时第一版漏了
/// 一次性收敛这条路径（它当时直接调 `plan`），`supervise alpha --dry-run` 照旧
/// 列出了 `beta`。这条测试钉住的就是「路径有没有接上唯一入口」。
#[test]
fn scoped_plan_on_real_plan_excludes_other_instances() {
    let dir = std::env::temp_dir().join(format!(
        "cm_ctl_scopeplan_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    crate::test_fixtures::mkdir_private(dir.join("config")).expect("建目录");
    let ctx = ctx_at(&dir);
    let decl = dir.join("config").join("instances.toml");
    std::fs::write(
        &decl,
        "[instances.a]\nworkspace = \"/tmp/nope-a\"\n\n\
             [instances.b]\nworkspace = \"/tmp/nope-b\"\n",
    )
    .expect("写声明");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&decl, std::fs::Permissions::from_mode(0o600)).expect("权限");

    let file = instances::load(&decl).expect("读声明");
    let mut opts = one_shot_opts(&cmd(None));
    opts.scope = Some("a".to_string());
    let kept = supervise::scoped_plan(&ctx, &file, &opts).expect("计划");
    assert!(
        kept.iter()
            .any(|s| matches!(s, supervise::Step::Start { name, .. } if name == "a")),
        "目标实例应在计划里：{kept:?}"
    );
    assert!(
        kept.iter().all(|s| s.name() != "b"),
        "范围外的实例不得出现在计划里：{kept:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 单实例监督只认声明：名字不在 `instances.toml` 里必须报 `not_declared`
/// （记录里不存 env 值，无法可靠重建启动规格 —— 见 `ensure_declared` 的注释）。
#[test]
fn ensure_declared_rejects_unknown_name() {
    let dir = std::env::temp_dir().join(format!(
        "cm_ctl_scope_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    crate::test_fixtures::mkdir_private(dir.join("config")).expect("建目录");
    let decl = dir.join("config").join("instances.toml");
    std::fs::write(&decl, "[instances.demo]\nworkspace = \"/tmp/nope-demo\"\n").expect("写声明");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&decl, std::fs::Permissions::from_mode(0o600)).expect("权限");

    // 省略名字 = 整份声明，不做名字校验
    assert!(ensure_declared(&decl, None).is_ok());
    // 声明里有的名字可以
    assert!(ensure_declared(&decl, Some("demo")).is_ok());
    // 声明里没有 → 用法错误，而不是「计划为空但你不知道为什么」
    let e = ensure_declared(&decl, Some("nope")).expect_err("应报错");
    assert_eq!(e.error_code, "not_declared");
    assert!(e.message.contains("nope"), "{}", e.message);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 无记录但声明存在：`ops::restart` 退化为「按声明启动」，不再要求先 `start`。
/// 用不存在的 workspace 让 `up` 在 spawn 前失败（`bad_workspace`），不必真拉起 serve。
#[test]
fn restart_without_record_starts_from_declaration() {
    let dir = std::env::temp_dir().join(format!(
        "cm_ctl_restart_declared_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    crate::test_fixtures::mkdir_private(dir.join("config")).expect("建目录");
    let ctx = ctx_at(&dir);
    let decl = dir.join("config").join("instances.toml");
    std::fs::write(&decl, "[instances.fresh]\nworkspace = \"/nonexistent\"\n").expect("写声明");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&decl, std::fs::Permissions::from_mode(0o600)).expect("权限");

    let e = ops::restart(
        &ctx,
        "fresh",
        Duration::from_millis(50),
        Duration::from_millis(100),
    )
    .expect_err("workspace 不存在应在 up 前被拒绝");
    assert_eq!(
        e.error_code, "bad_workspace",
        "不该是 instance_not_found：{e:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
// ---- `start` 的待绑定工作区（#1577）----

/// 写一份声明（`0600`）到 `dir/config/instances.toml`，返回路径。
fn write_decl(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("config").join(instances::FILE_NAME);
    std::fs::create_dir_all(path.parent().expect("父目录")).expect("建配置目录");
    std::fs::write(&path, body).expect("写声明");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("0600");
    path
}

/// 建一个临时 `Ctx` 与它的目录（各测试独立，互不干扰）。
fn temp_ctx(tag: &str) -> (Ctx, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "cm_ctl_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(dir.join("config")).expect("建目录");
    (ctx_at(&dir), dir)
}

/// 声明里省略 workspace ⇒ `start` 免 `--workspace`，以待绑定态启动。
#[test]
fn start_without_workspace_accepts_pending_declaration() {
    let (ctx, dir) = temp_ctx("pending_start");
    let decl = write_decl(&dir, "[instances.pending]\nport = 18080\n");
    let mut c = cmd(Some("pending"));
    c.instances_file = Some(decl.display().to_string());

    let (args, notes) = start_args(&ctx, &c, None).expect("待绑定实例应允许省略 --workspace");
    assert!(
        args.workspace.is_none(),
        "省略 workspace 的声明必须以待绑定态启动，不得代填任何占位目录"
    );
    assert!(
        notes.is_empty(),
        "待绑定没有「来源」可言，别多打噪音：{notes:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 声明**写了** workspace ⇒ 人工 `start` 直接用声明值（#1629）。
///
/// 与 `restart` / `supervise` / `start --all` 同源：声明是「实例应该是什么」的事实来源。
/// 旧口径（报 `missing_workspace`、逼用户把声明值再抄一遍）是孤例。
#[test]
fn start_without_workspace_uses_declared_workspace() {
    let (ctx, dir) = temp_ctx("bound_start");
    let decl = write_decl(&dir, "[instances.bound]\nworkspace = \"/tmp/nope-bound\"\n");
    let mut c = cmd(Some("bound"));
    c.instances_file = Some(decl.display().to_string());

    let (args, notes) = start_args(&ctx, &c, None).expect("声明写了 workspace 时应直接采用");
    assert_eq!(
        args.workspace.as_deref(),
        Some("/tmp/nope-bound"),
        "应与 restart/supervise 消费同一个声明值"
    );
    assert!(
        notes.iter().any(|n| n.contains("instances.toml 声明")),
        "来源必须回显（状态记录只存路径值，事后无从反查）：{notes:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 声明里的相对路径要**先归一**再进启动规格（`workspace_path`：`~` 展开 + 绝对化）——
/// 拿裸串会与 `supervise` 解析出不同目录。
#[test]
fn start_without_workspace_absolutizes_declared_relative_path() {
    let (ctx, dir) = temp_ctx("bound_rel");
    let decl = write_decl(&dir, "[instances.rel]\nworkspace = \"proj-a\"\n");
    let mut c = cmd(Some("rel"));
    c.instances_file = Some(decl.display().to_string());

    let (args, _) = start_args(&ctx, &c, None).expect("相对路径的声明值也应可用");
    let ws = args.workspace.expect("必须给出声明值");
    assert!(ws.starts_with('/'), "必须已绝对化：{ws}");
    assert!(ws.ends_with("proj-a"), "末段应保留：{ws}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 声明值作来源时，与**上次启动值**不同要把差异说破（否则就是「悄悄换目录」）。
#[test]
fn start_declared_workspace_reports_difference_from_last_start() {
    let (ctx, dir) = temp_ctx("bound_changed");
    let decl = write_decl(
        &dir,
        "[instances.bound]\nworkspace = \"/tmp/declared-new\"\n",
    );
    let mut c = cmd(Some("bound"));
    c.instances_file = Some(decl.display().to_string());

    // 上次启动值是 /tmp/old-ws（记录只存值、不存来源）
    let path = ctx.record_path("bound").expect("记录路径");
    std::fs::create_dir_all(path.parent().expect("父目录")).expect("建状态目录");
    let mut rec = InstanceRecord::new("bound");
    rec.workspace = Some("/tmp/old-ws".to_string());
    record::write_atomic(&path, &rec).expect("写记录");

    let (args, notes) = start_args(&ctx, &c, None).expect("应使用声明值");
    assert_eq!(args.workspace.as_deref(), Some("/tmp/declared-new"));
    assert!(
        notes.iter().any(|n| n.contains("与上次启动值不同")),
        "值变了必须提示：{notes:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 显式 `--workspace` 仍覆盖声明值，并把「本次一次性、下次 restart 回声明值」说破。
#[test]
fn start_explicit_workspace_overrides_declaration_with_note() {
    let (ctx, dir) = temp_ctx("override_declared");
    let decl = write_decl(&dir, "[instances.bound]\nworkspace = \"/tmp/nope-bound\"\n");
    let mut c = cmd(Some("bound"));
    c.instances_file = Some(decl.display().to_string());

    let (args, notes) =
        start_args(&ctx, &c, Some("/tmp/chosen")).expect("显式 --workspace 应直接采用");
    assert_eq!(args.workspace.as_deref(), Some("/tmp/chosen"));
    assert!(
        notes.iter().any(|n| n.contains("覆盖了声明值")),
        "覆盖本身必须可见（旧实现是静默的）：{notes:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// `--workspace` 与声明值**同一个目录**时不啰嗦（否则每次正常启动都多一条噪音）。
#[test]
fn start_explicit_workspace_equal_to_declaration_is_quiet() {
    let (ctx, dir) = temp_ctx("override_same");
    let decl = write_decl(&dir, "[instances.bound]\nworkspace = \"/tmp/same-ws\"\n");
    let mut c = cmd(Some("bound"));
    c.instances_file = Some(decl.display().to_string());

    let (args, notes) =
        start_args(&ctx, &c, Some("/tmp/same-ws")).expect("显式 --workspace 应直接采用");
    assert_eq!(args.workspace.as_deref(), Some("/tmp/same-ws"));
    assert!(notes.is_empty(), "值相同就不该有覆盖提示：{notes:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 比较之前要**归一**：声明写绝对路径、`--workspace` 给相对路径（同一目录）不算「覆盖」。
#[test]
fn start_relative_cli_workspace_equal_to_declaration_is_quiet() {
    let cwd = paths::absolutize(".").expect("当前目录");
    let (ctx, dir) = temp_ctx("override_rel_same");
    let decl = write_decl(
        &dir,
        &format!("[instances.bound]\nworkspace = \"{}\"\n", cwd.display()),
    );
    let mut c = cmd(Some("bound"));
    c.instances_file = Some(decl.display().to_string());

    let (args, notes) = start_args(&ctx, &c, Some(".")).expect("显式 --workspace 应直接采用");
    assert_eq!(args.workspace.as_deref(), Some("."));
    assert!(
        notes.is_empty(),
        "同一目录不该报「覆盖」（比较前要归一）：{notes:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 声明不存在 / 读不出来时，判定只用于放宽 ⇒ 旧行为逐字不变（仍报 `missing_workspace`）。
#[test]
fn start_without_workspace_and_missing_declaration_keeps_old_error() {
    let (ctx, dir) = temp_ctx("nodecl_start");
    let mut c = cmd(Some("ghost"));
    c.instances_file = Some(dir.join("config").join("absent.toml").display().to_string());

    let e = start_args(&ctx, &c, None).expect_err("无声明时仍应要求 --workspace");
    assert_eq!(e.error_code, "missing_workspace");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 显式 `--workspace` 永远优先：待绑定只放宽「省略」这一种情形。
#[test]
fn start_explicit_workspace_wins_over_pending_declaration() {
    let (ctx, dir) = temp_ctx("explicit_start");
    let decl = write_decl(&dir, "[instances.pending]\n");
    let mut c = cmd(Some("pending"));
    c.instances_file = Some(decl.display().to_string());

    let (args, _) = start_args(&ctx, &c, Some("/tmp/chosen")).expect("显式 workspace 应直接采用");
    assert_eq!(args.workspace.as_deref(), Some("/tmp/chosen"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// 待绑定实例此前被 client 绑定过 ⇒ `start` 沿用运行期绑定（`stop` → `start` 不丢目录）。
///
/// `restart` / `supervise` / `ls` 都读 `<state>/instances/<name>/.workspace-bound`
/// （#1183 §2 ②）；`start` 若只看声明，用户一条 `stop` + `start` 就会退回待绑定。
#[test]
fn start_pending_declaration_reuses_runtime_binding() {
    let (ctx, dir) = temp_ctx("bound_reuse");
    let decl = write_decl(&dir, "[instances.pending]\n");
    let mut c = cmd(Some("pending"));
    c.instances_file = Some(decl.display().to_string());

    let home = ctx
        .paths
        .instance_home_checked("pending")
        .expect("实例 home 路径");
    std::fs::create_dir_all(&home).expect("建实例 home");
    std::fs::write(
        crate::cm_ctl::record::workspace_binding_path(&home),
        serde_json::to_vec("/tmp/bound-ws").expect("序列化绑定值"),
    )
    .expect("写绑定文件");

    let (args, _) = start_args(&ctx, &c, None).expect("应沿用运行期绑定");
    assert_eq!(
        args.workspace.as_deref(),
        Some("/tmp/bound-ws"),
        "stop → start 不得丢掉 client 选过的目录"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 空串绑定 = client 显式复位到默认目录：原样带出，由 `ops::resolve_workspace` 归一成待绑定
/// （这里刻意不特判，否则与 `restart` 的口径就分叉了）。
#[test]
fn start_pending_declaration_passes_empty_binding_through() {
    let (ctx, dir) = temp_ctx("empty_bind");
    let decl = write_decl(&dir, "[instances.pending]\n");
    let mut c = cmd(Some("pending"));
    c.instances_file = Some(decl.display().to_string());

    let home = ctx
        .paths
        .instance_home_checked("pending")
        .expect("实例 home 路径");
    std::fs::create_dir_all(&home).expect("建实例 home");
    std::fs::write(
        crate::cm_ctl::record::workspace_binding_path(&home),
        serde_json::to_vec("").expect("序列化空绑定"),
    )
    .expect("写绑定文件");

    let (args, _) = start_args(&ctx, &c, None).expect("空串绑定应可带出");
    assert_eq!(
        args.workspace.as_deref(),
        Some(""),
        "空串是「显式复位」，不是「从未绑定」——归一交给 ops 层"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 声明文件不可读 ⇒ 仍报 `missing_workspace`，但**必须带上原因**：
/// 否则用户只会看到「需要 --workspace」，永远想不到是 `chmod` 的问题。
#[test]
fn start_without_workspace_and_unreadable_declaration_reports_reason() {
    use std::os::unix::fs::PermissionsExt;

    let (ctx, dir) = temp_ctx("insecure_start");
    let decl = write_decl(&dir, "[instances.pending]\n");
    std::fs::set_permissions(&decl, std::fs::Permissions::from_mode(0o644)).expect("放宽文件权限");
    let mut c = cmd(Some("pending"));
    c.instances_file = Some(decl.display().to_string());

    let e = start_args(&ctx, &c, None).expect_err("声明不可读时仍应要求 --workspace");
    assert_eq!(e.error_code, "missing_workspace");
    assert!(
        e.message.contains("声明文件当前不可用"),
        "错误消息必须点出声明不可用：{}",
        e.message
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 声明里没有该实例 ⇒ 提示先 `add`，而不是笼统的「需要 --workspace」。
#[test]
fn start_without_workspace_and_absent_instance_hints_add() {
    let (ctx, dir) = temp_ctx("absent_start");
    let decl = write_decl(&dir, "[instances.other]\nworkspace = \"/tmp/nope-other\"\n");
    let mut c = cmd(Some("ghost"));
    c.instances_file = Some(decl.display().to_string());

    let e = start_args(&ctx, &c, None).expect_err("声明里没有该实例时应要求 --workspace");
    assert_eq!(e.error_code, "missing_workspace");
    assert!(
        e.message.contains("crabmatectl add"),
        "应引导到 add：{}",
        e.message
    );

    let _ = std::fs::remove_dir_all(&dir);
}
