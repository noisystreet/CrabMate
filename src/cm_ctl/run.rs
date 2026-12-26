//! CLI 分派：把 `cm_config::cli::ctl` 的 clap 类型翻译成 `ops` 动作并输出。
//!
//! 分层：clap 定义在 `cm_config`（配置层），本模块只做「翻译 + 调用 + 打印」。
//! 阻塞式实现是刻意的：`ctl` 是短命命令行工具，不存在并发命令需要推进。

use std::path::PathBuf;
use std::time::Duration;

use crate::config::cli::ctl::{
    CtlCmd, CtlSubCmd, GcCmd, LogsCmd, RestartArg, RunCmd, StartCmd, StopCmd, SuperviseCmd,
};

use super::CtlError;
use super::control;
use super::decl;
use super::env_file::{self, CredEnv};
use super::gc;
use super::identity;
use super::instances;
use super::notify;
use super::ops::{self, Ctx, DEFAULT_GRACE, Origin, UpArgs};
use super::paths;
use super::preflight;
use super::query;
use super::record::{self, DesiredState, InstanceRecord, InstanceState};
use super::render;
use super::restart;
use super::spawn::{self, SpawnSpec};
use super::supervise;
use super::workspace_bind::{self, DeclaredWorkspace};

/// `ctl` 入口：`workspace_cli` 来自全局 `--workspace`。
pub fn run(cmd: &CtlCmd, workspace_cli: Option<&str>) -> Result<(), CtlError> {
    ensure_platform()?;
    let ctx = Ctx::resolve()?;
    match &cmd.sub {
        CtlSubCmd::Start(c) => start_cmd(&ctx, c, workspace_cli),
        CtlSubCmd::Stop(c) => stop_cmd(&ctx, c),
        CtlSubCmd::Restart(c) => {
            let out = ops::restart(
                &ctx,
                &c.name,
                // 宽限由调用方给（`--grace`）：`serve` 优雅关停可能远超默认 10s，
                // 而 `restart` 是 profile 变更的官方补救路径，不该只能靠 SIGKILL。
                Duration::from_secs(c.grace_secs),
                Duration::from_secs(c.timeout_secs),
            )?;
            render::up(&out);
            Ok(())
        }
        CtlSubCmd::Run(c) => run_foreground(&ctx, c, workspace_cli),
        CtlSubCmd::List(c) => {
            let rows = query::ls(&ctx)?;
            render::ls(&rows, c.json);
            Ok(())
        }
        CtlSubCmd::Status(c) => {
            let (rec, p) = query::status(&ctx, &c.name)?;
            render::status(&rec, &p, c.json);
            Ok(())
        }
        CtlSubCmd::Logs(c) => logs_cmd(&ctx, c),
        CtlSubCmd::Prune(c) => {
            let items = query::prune(&ctx, c.dry_run, c.force)?;
            render::prune(&items, c.dry_run);
            Ok(())
        }
        CtlSubCmd::Gc(c) => gc_cmd(&ctx, c),
        // 声明类命令只写 `instances.toml`（实现在 `decl.rs`，与 socket 控制面共用）：
        // 一次性命令里不顺手起停进程，收敛语义只属于 `supervise`。
        CtlSubCmd::Add(c) => decl::cli_add(&ctx, c),
        CtlSubCmd::Remove(c) => decl::cli_remove(&ctx, c),
        CtlSubCmd::Disable(c) => decl::cli_toggle(&ctx, c, false),
        CtlSubCmd::Enable(c) => decl::cli_toggle(&ctx, c, true),
        CtlSubCmd::Supervise(c) => supervise_cmd(&ctx, c),
    }
}

/// 平台闸门：必须在**任何**子命令动作之前执行。
///
/// 非 Linux 上进程事实读不到（没有 procfs），而 `identity` / `probe` 把「读不到」
/// 表达成 `pid_alive = false`。若放行，`stop` 会清掉记录却不杀进程、`list` 会把每个
/// 实例都报成 `stopped`——这类静默误判比「明确说不能用」危险得多。
fn ensure_platform() -> Result<(), CtlError> {
    if super::PLATFORM_SUPPORTED {
        return Ok(());
    }
    Err(CtlError::general(
        "platform_unsupported",
        "crabmatectl 目前仅支持 Linux：进程身份校验与存活判定依赖 procfs（/proc），\
         在其它平台上这些事实读不到，`stop` / `list` 会给出与实际进程不符的结果",
    ))
}

fn require_workspace(workspace_cli: Option<&str>, what: &str) -> Result<String, CtlError> {
    workspace_cli.map(str::to_string).ok_or_else(|| {
        CtlError::usage(
            "missing_workspace",
            format!("{what} 需要 `--workspace <PATH>`（全局选项，写在子命令前后均可）"),
        )
    })
}

fn start_args(
    ctx: &Ctx,
    c: &StartCmd,
    workspace_cli: Option<&str>,
) -> Result<(UpArgs, Vec<String>), CtlError> {
    let name = c.name.clone().ok_or_else(|| {
        CtlError::usage(
            "missing_name",
            "需要实例名，或使用 `--all` 按 instances.toml 声明批量启动",
        )
    })?;
    let ws = manual_start_workspace(ctx, c, &name, workspace_cli)?;
    let args = UpArgs {
        name,
        workspace: ws.value,
        serve_config: c.serve_config.clone(),
        port: c.port,
        yes: c.yes,
        env: Default::default(),
        env_file: c.env_file.clone(),
        env_file_env: CredEnv::default(),
        timeout: Duration::from_secs(c.timeout_secs),
        origin: Origin::Cli,
        // 人工 `start` 不走 profile：预设只由声明式收敛（`supervise`）解析
        profile: None,
        profile_fingerprint: None,
        no_tools: false,
    };
    Ok((args, ws.notes))
}

/// `start` 解析出的工作区 +「为什么是这个目录」的来源提示。
struct StartWorkspace {
    value: Option<String>,
    /// 由 `render::notes` 原样打到 stdout —— 是说明，不是告警。
    notes: Vec<String>,
}

/// 人工 `start` 的 workspace 口径 —— **来源优先级**（#1629）。
///
/// 1. `--workspace`（CLI）—— 一次性覆盖；
/// 2. 声明里的 `workspace` —— 实例配置的事实来源，与 `restart` / `supervise` 同源；
/// 3. 运行期绑定 `.workspace-bound` —— 声明**省略** workspace 时沿用 client 选过的目录
///    （`stop` → `start` 不该丢掉它，与 `restart` / `supervise` / `ls` 同口径，#1183 §2 ②）；
/// 4. 都没有 ⇒ 待绑定；**仅限**「声明里存在且省略 workspace」这一种。
///
/// 声明里没有该实例 / 声明不可读仍报 `missing_workspace`：那时无从判断「是否待绑定」，
/// 而人手敲命令静默进入待绑定态只会让人以为实例坏了（#1183 §2 ④）。
///
/// 旧口径是「声明里写了 workspace 也不代读，人工 `start` 的唯一真源是命令行」—— 它是
/// 孤例（`restart` / `supervise` / `start --all` 全都直接消费声明值），而且方向反了：
/// 真正「悄悄换目录」的是 `restart`（CLI 覆盖一次性、无提示地回声明值）。要达成的目的
/// （别让人不知道目录换了）改由可观测性承担 —— 见 [`declared_notes`] / [`cli_override_notes`]。
fn manual_start_workspace(
    ctx: &Ctx,
    c: &StartCmd,
    name: &str,
    workspace_cli: Option<&str>,
) -> Result<StartWorkspace, CtlError> {
    let declared = declared_workspace(ctx, c, name);
    if let Some(w) = workspace_cli {
        return Ok(StartWorkspace {
            value: Some(w.to_string()),
            notes: cli_override_notes(&declared, w),
        });
    }
    match declared {
        DeclaredWorkspace::Pending => Ok(StartWorkspace {
            value: runtime_binding(ctx, name),
            notes: Vec::new(),
        }),
        DeclaredWorkspace::Bound(ws) => Ok(StartWorkspace {
            notes: declared_notes(ctx, name, &ws),
            value: Some(ws),
        }),
        DeclaredWorkspace::Absent => Err(missing_workspace(
            name,
            "声明里没有该实例：先 `crabmatectl add`，或直接给 `--workspace`",
        )),
        DeclaredWorkspace::Unreadable(why) => Err(missing_workspace(
            name,
            &format!("声明文件当前不可用（{why}），无法判断它是否待绑定"),
        )),
    }
}

/// 声明值作为本次来源：回显来源；与上次启动值不同就把差异说破。
///
/// 声明改了就跟着换目录本身是对的（`restart` / `supervise` 一直如此），但不提示就等于
/// 「悄悄换目录」——这条 note 正是让变更可见。
fn declared_notes(ctx: &Ctx, name: &str, declared: &str) -> Vec<String> {
    let mut notes = vec![format!("workspace 取自 instances.toml 声明：{declared}")];
    if let Some(prev) = previous_workspace(ctx, name) {
        let prev = prev.trim();
        if !prev.is_empty() && prev != declared {
            notes.push(format!(
                "声明里的 workspace 与上次启动值不同：{prev} → {declared}\
                 （要临时换目录请显式给 --workspace）"
            ));
        }
    }
    notes
}

/// `--workspace` 覆盖了声明值时，把「本次一次性、下次 `restart` 回声明值」说破。
///
/// 这条覆盖在旧实现里是**静默**的（`restart` / `supervise` 一律按声明重建，见
/// `relaunch::plan_restart`），那才是真正的「悄悄换目录」。
fn cli_override_notes(declared: &DeclaredWorkspace, cli: &str) -> Vec<String> {
    let DeclaredWorkspace::Bound(declared) = declared else {
        return Vec::new();
    };
    if same_workspace(cli, declared) {
        return Vec::new();
    }
    vec![format!(
        "--workspace {} 覆盖了声明值 {declared}：本次一次性生效，\
         下次 `crabmatectl restart` / `supervise` 会回到声明值",
        cli.trim()
    )]
}

/// 上次启动记录里的 workspace（`None` = 没有记录 / 记录里是待绑定）。
fn previous_workspace(ctx: &Ctx, name: &str) -> Option<String> {
    let path = ctx.record_path(name).ok()?;
    record::read_optional(&path).ok()??.workspace
}

/// CLI 值与声明值是否同一个目录。
///
/// 按与声明同一套口径（`~` 展开 + 绝对化）归一后比较；归一失败就退回原串比较 ——
/// 宁可不提示，也不要误报「覆盖」。
fn same_workspace(cli: &str, declared: &str) -> bool {
    match paths::absolutize(&paths::expand_tilde(cli.trim())) {
        Ok(p) => p.display().to_string() == declared,
        Err(_) => cli.trim() == declared,
    }
}

/// `missing_workspace` 的统一消息：**必须说清这次为什么没放宽**。
///
/// 一句笼统的「需要 `--workspace`」会让人先怀疑自己命令写错了，而真正的原因往往在声明
/// 一侧（没这个实例 / 文件不可读）。
fn missing_workspace(name: &str, why: &str) -> CtlError {
    CtlError::usage(
        "missing_workspace",
        format!(
            "`ctl up` 需要 `--workspace <PATH>`（全局选项，写在子命令前后均可）：{why}（{name}）"
        ),
    )
}

/// 读声明回答 [`DeclaredWorkspace`]（路径按 `--instances-file` 覆盖解析）。
///
/// 判定本身在 [`workspace_bind::declared_workspace`]：`query` 与 `ops` 也要问同一个问题
/// （「声明钉住工作区了吗，`ls` / `restart` 该不该让运行期绑定参与」），
/// 各抄一份就会在某次改动后各答各的。
fn declared_workspace(ctx: &Ctx, c: &StartCmd, name: &str) -> DeclaredWorkspace {
    match decl::target_path(ctx, c.instances_file.as_deref()) {
        Ok(p) => workspace_bind::declared_workspace(&p, name),
        Err(e) => DeclaredWorkspace::Unreadable(e.message),
    }
}

/// 子 serve 落盘的运行期绑定（client 经 `POST /workspace` 写下的值）。
///
/// `None` = 从未绑定，或实例目录不可用。空串是**合法值**（client 显式复位到默认目录），
/// 原样返回并交给 `ops::resolve_workspace` 归一成待绑定 —— 与 `restart` 同口径。
fn runtime_binding(ctx: &Ctx, name: &str) -> Option<String> {
    let home = ctx.paths.instance_home_checked(name).ok()?;
    record::read_workspace_binding(&home)
}

/// `start`：单实例，或 `--all` 按声明批量启动。
fn start_cmd(ctx: &Ctx, c: &StartCmd, workspace_cli: Option<&str>) -> Result<(), CtlError> {
    if c.all {
        return start_all(ctx, c);
    }
    let (args, notes) = start_args(ctx, c, workspace_cli)?;
    let out = ops::up(ctx, &args)?;
    // 已在运行 ⇒ 这次没选过目录（`ops::up` 直接复用健康实例），别把来源说成「本次」的（#1629）
    if !out.already_running {
        render::notes(&notes);
    }
    render::up(&out);
    Ok(())
}

/// `up --all`：**复用** `supervise` 的计划，只执行其中的 `Start`。
///
/// 回收语义仍归 `supervise` 独占——这里不执行 `Stop` / `Skipped`，否则「批量起」会变成
/// 「顺手停掉用户自己 `start` 起来的实例」。`Running` 不进入执行集合，所以重复执行是幂等的。
/// 另写一条「什么算需要起」才是这里最该避免的东西：声明解析、profile 指纹、端口池、
/// workspace 预检都只该有一份，第二份迟早与第一份漂移。
fn start_all(ctx: &Ctx, c: &StartCmd) -> Result<(), CtlError> {
    reject_name_with_all(c)?;
    reject_single_instance_flags(c)?;
    let path = decl::target_path(ctx, c.instances_file.as_deref())?;
    let file = instances::load(&path)?;
    let starts = starts_only(supervise::plan(ctx, &file)?);
    if c.dry_run {
        render::supervise(&starts, true, false);
        return Ok(());
    }
    let done = supervise::execute(ctx, starts, &one_shot_opts(c));
    render::supervise(&done, false, false);
    let failed = failed_count(&done);
    if failed == 0 {
        return Ok(());
    }
    Err(CtlError::general(
        "up_all_partial_failure",
        format!("{failed} 个实例未能启动（详见上方输出）"),
    ))
}

/// 计划里只保留启动步骤：回收由 `supervise` 决定，不在批量启动里顺手做。
fn starts_only(steps: Vec<supervise::Step>) -> Vec<supervise::Step> {
    steps
        .into_iter()
        .filter(|s| matches!(s, supervise::Step::Start { .. }))
        .collect()
}

/// `up --all` 的收敛参数：一次性执行，不巡检、不重启。
fn one_shot_opts(c: &StartCmd) -> supervise::Opts {
    supervise::Opts {
        timeout: Duration::from_secs(c.timeout_secs),
        grace: DEFAULT_GRACE,
        dry_run: c.dry_run,
        restart: restart::Restart::Never,
        backoff: restart::Backoff::default(),
        health: Duration::from_secs(30),
        // `up --all` 的范围由计划里的 `Start` 决定，不再二次裁剪
        scope: None,
    }
}

/// `--all` 与实例名二选一（缺名字由 `start_args` 负责，这里负责「两个都给」那种）。
fn reject_name_with_all(c: &StartCmd) -> Result<(), CtlError> {
    if c.name.is_none() {
        return Ok(());
    }
    Err(CtlError::usage(
        "conflicting_flags",
        "`--all` 与实例名互斥：给名字起一个用 `up <name>`，按声明批量起才用 `--all`",
    ))
}

/// `--all` 不接受单实例参数：它们在声明（或 profile）里，静默忽略会让人以为生效。
fn reject_single_instance_flags(c: &StartCmd) -> Result<(), CtlError> {
    let mut used = Vec::new();
    if c.serve_config.is_some() {
        used.push("--serve-config");
    }
    if c.port.is_some() {
        used.push("--port");
    }
    if c.yes {
        used.push("--yes");
    }
    // 凭据同理：`--all` 只认声明里的 `env_file`，命令行给的那份不会被读
    if c.env_file.is_some() {
        used.push("--env-file");
    }
    if used.is_empty() {
        return Ok(());
    }
    Err(CtlError::usage(
        "conflicting_flags",
        format!(
            "`--all` 与 {} 互斥：批量启动只认 instances.toml 的声明（或用 profile），\
             单实例参数在这里只会看起来生效",
            used.join(" / ")
        ),
    ))
}

fn failed_count(steps: &[supervise::Step]) -> usize {
    steps.iter().filter(|s| s.has_failed()).count()
}

/// `supervise`：读声明 → 计划 → 执行（`--watch` 则循环）。
fn supervise_cmd(ctx: &Ctx, c: &SuperviseCmd) -> Result<(), CtlError> {
    let (path, opts) = resolve_supervise_target(ctx, c)?;
    if let Some(spec) = c.socket.as_deref() {
        return socket_mode(ctx, c, &path, &opts, spec);
    }
    if c.watch {
        return watch_mode(ctx, c, &path, &opts);
    }
    let file = instances::load(&path)?;
    let steps = supervise::execute(ctx, supervise::scoped_plan(ctx, &file, &opts)?, &opts);
    // `--json` 已由 clap 的 `requires = "dry_run"` 约束到 dry-run 那一支；
    // 走到这里若是常驻模式早就 return 了，所以 `c.json` 只会与计划态一起出现。
    render::supervise(&steps, c.dry_run, c.json);

    let failed = failed_count(&steps);
    if failed == 0 {
        return Ok(());
    }
    Err(CtlError::general(
        "supervise_partial_failure",
        format!("{failed} 个实例未能收敛到期望态（详见上方输出）"),
    ))
}

/// 解析 `supervise` 的目标：声明路径 + 选项 + 名字校验（三种模式共用）。
///
/// 名字校验放在这里而不是各模式内部：`--watch` / `--socket` 每轮都重读计划，
/// 先一次性确认，用户才不会对着一屏空计划猜自己拼错了名字。
fn resolve_supervise_target(
    ctx: &Ctx,
    c: &SuperviseCmd,
) -> Result<(std::path::PathBuf, supervise::Opts), CtlError> {
    require_from_config(c)?;
    let path = decl::target_path(ctx, c.instances_file.as_deref())?;
    let opts = supervise_opts(c)?;
    ensure_declared(&path, c.name.as_deref())?;
    Ok((path, opts))
}

/// 把 `--restart` / `--backoff-*` / `--health-interval` 翻译成收敛参数。
///
/// `on-failure` 只在常驻模式下有意义：一次性收敛没有「下一轮巡检」，
/// 接受这个组合只会让用户以为崩溃会被自动拉起。
fn supervise_opts(c: &SuperviseCmd) -> Result<supervise::Opts, CtlError> {
    let restart = match c.restart {
        RestartArg::Never => restart::Restart::Never,
        RestartArg::OnFailure => restart::Restart::OnFailure,
    };
    if restart == restart::Restart::OnFailure && !c.watch && c.socket.is_none() {
        return Err(CtlError::usage(
            "restart_requires_resident",
            "`--restart on-failure` 只在常驻模式（`--watch` / `--socket`）下有效：\
             一次性收敛没有下一轮巡检",
        ));
    }
    Ok(supervise::Opts {
        timeout: Duration::from_secs(c.timeout_secs),
        grace: Duration::from_secs(c.grace_secs),
        dry_run: c.dry_run,
        restart,
        backoff: restart::Backoff::new(
            Duration::from_secs(c.backoff_initial_secs),
            Duration::from_secs(c.backoff_max_secs),
        ),
        health: Duration::from_secs(c.health_interval_secs),
        // `supervise <name>` 只监督这一个；省略则整份声明
        scope: c.name.clone(),
    })
}

fn watch_mode(
    ctx: &Ctx,
    c: &SuperviseCmd,
    path: &std::path::Path,
    opts: &supervise::Opts,
) -> Result<(), CtlError> {
    if c.dry_run {
        return Err(CtlError::usage(
            "conflicting_flags",
            "`--watch` 是持续收敛，不能与 `--dry-run` 同时使用",
        ));
    }
    // 0 会退化成忙轮询：每次都重新 stat + load
    let interval = Duration::from_secs(c.interval_secs.max(1));
    println!(
        "监听 {}（间隔 {}s）；声明变化即收敛，Ctrl-C 退出",
        path.display(),
        interval.as_secs()
    );
    let notifier = notify::Notifier::from_env();
    if notifier.is_enabled() {
        println!("已就绪通知：首轮收敛完成后向 systemd 发 READY=1");
        // 首轮最坏要等到 `--timeout` × 实例数：先给一条进度，`systemctl --user status`
        // 才不必在 `Activating` 里干等。逐条 i/N 要穿透 apply/tick/execute 三层，本期不做。
        notifier.status("首轮收敛中…");
    }
    supervise::watch(ctx, path, opts, interval, &|steps: &[supervise::Step]| {
        announce_ready(&notifier, true, steps);
    })
}

/// 常驻模式报就绪：`--watch` 用首轮收敛结果，纯控制面（无 `--watch`）用「控制面已可连」。
///
/// `NOTIFY_SOCKET` 未设置时 `Notifier` 自身即 no-op，故这里不再判「是不是在 systemd 里」：
/// 手工在终端跑 `supervise --watch` 的可见行为一字不变。
fn announce_ready(notifier: &notify::Notifier, watched: bool, steps: &[supervise::Step]) {
    let status = if watched {
        render::readiness_status(steps)
    } else {
        "控制面就绪（未启用 --watch，仅在收到请求后收敛）".to_string()
    };
    notifier.ready(&status);
}

/// `--from-config` 是当前唯一模式（`--watch` 仍需它）。
fn require_from_config(c: &SuperviseCmd) -> Result<(), CtlError> {
    if c.from_config {
        return Ok(());
    }
    Err(CtlError::usage(
        "missing_from_config",
        "`supervise` 需要 `--from-config`（按 instances.toml 收敛）",
    ))
}

/// 单实例监督只认声明。
///
/// **记录里只存 `env_keys`、不存 env 值**（刻意的安全边界），从记录重建启动规格会在
/// 重启后静默丢掉手工 `up -e FOO=bar` 给的变量 —— 一个「配置悄悄变了」的守护进程比
/// 没有更糟。所以这里拒绝：要么写进声明，要么用 `start` 自己管。
fn ensure_declared(path: &std::path::Path, name: Option<&str>) -> Result<(), CtlError> {
    let Some(name) = name else {
        return Ok(());
    };
    let file = instances::load(path)?;
    if file.instances.contains_key(name) {
        return Ok(());
    }
    Err(CtlError::usage(
        "not_declared",
        format!(
            "`{name}` 不在声明文件里：{}（单实例监督只认声明；临时实例请写进 instances.toml）",
            path.display()
        ),
    ))
}

/// `--socket`：常驻并接受本地控制面请求（`add` / `remove` / `list` / `disable` /
/// `enable` / `restart` / `status`）。
///
/// 主循环独占写盘：请求先改声明、再由本线程收敛，因此不存在「socket 与
/// `--watch` 同时改文件」的交错；配 `--watch` 时额外保留文件指纹轮询。
fn socket_mode(
    ctx: &Ctx,
    c: &SuperviseCmd,
    path: &std::path::Path,
    opts: &supervise::Opts,
    spec: &str,
) -> Result<(), CtlError> {
    if c.dry_run {
        return Err(CtlError::usage(
            "conflicting_flags",
            "`--socket` 是常驻服务，不能与 `--dry-run` 同时使用",
        ));
    }
    let sock = resolve_socket_path(ctx, spec)?;
    let server = control::Server::bind(&sock)?;
    println!(
        "控制面 {}（仅同用户可连）；{}，Ctrl-C 退出",
        sock.display(),
        if c.watch {
            "声明变化与 socket 请求都会收敛"
        } else {
            "仅在收到请求后收敛"
        }
    );
    let interval = Duration::from_secs(c.interval_secs.max(1));
    let mut cursor = supervise::Cursor::new();
    // 与 `--watch` 同一套节流：socket 模式下即使没有 `--watch`，只要开了
    // `--restart on-failure`，崩溃的实例也会被巡检拉起来。
    let mut health = restart::Health::new(opts.health);
    let notifier = notify::Notifier::from_env();
    // 首轮收敛提到循环外，只为那条顺序约束：`READY=1` 必须在它之后发。配了 `--watch`
    // 才有「收敛完成」这回事；纯控制面（socket bind 已成功）以「控制面已可连」为依据。
    // 循环体第一轮因此不再收敛，但指纹已由这次 tick 同步，那一轮本就是 `Unchanged`。
    let first = if c.watch {
        // 同 `--watch`：先报进度，再收敛，最后才 `READY`
        notifier.status("首轮收敛中…");
        cursor.tick(ctx, path, opts).unwrap_or_default()
    } else {
        Vec::new()
    };
    announce_ready(&notifier, c.watch, &first);
    loop {
        let mut changed = false;
        while let Some(incoming) = server.try_next() {
            let (resp, dirty) = control::handle(ctx, path, incoming.request);
            changed |= dirty;
            // 写盘在 `handle` 内已完成，这里才回响应：客户端收到 `ok` 时声明已落盘
            if incoming.reply.send(resp).is_err() {
                eprintln!("控制面请求的响应通道已关闭（客户端可能提前断开）");
            }
        }
        if changed {
            supervise::reconcile_once(ctx, path, opts);
            // 同步指纹：否则 `--watch` 会把本进程刚写的变化再收敛一遍
            cursor.sync(path);
        } else if c.watch {
            let _ = cursor.tick(ctx, path, opts);
        }
        health.tick(ctx, path, opts);
        std::thread::sleep(interval);
    }
}

/// socket 路径：省略值时用 `$XDG_RUNTIME_DIR/crabmate/ctl.sock`（建 `0700` 目录）；
/// 显式给出则只要求父目录已存在 —— 绝不去替用户改 `/tmp` 这类目录的权限。
fn resolve_socket_path(ctx: &Ctx, spec: &str) -> Result<PathBuf, CtlError> {
    if spec.trim().is_empty() {
        return ctx.paths.prepare_control_socket();
    }
    let p = paths::absolutize(spec)?;
    match p.parent() {
        Some(dir) if dir.is_dir() => Ok(p),
        _ => Err(CtlError::usage(
            "bad_socket_path",
            format!("socket 所在目录不存在：{}", p.display()),
        )),
    }
}

fn stop_cmd(ctx: &Ctx, c: &StopCmd) -> Result<(), CtlError> {
    let grace = Duration::from_secs(c.timeout_secs);
    if c.all {
        let rows = query::ls(ctx)?;
        if rows.is_empty() {
            println!("（没有实例）");
            return Ok(());
        }
        let mut failed = Vec::new();
        for (rec, _) in rows {
            match ops::down(ctx, &rec.name, grace) {
                Ok(out) => render::down(&out),
                Err(e) => {
                    eprintln!("实例 {} 停止失败：{e}", rec.name);
                    failed.push(rec.name);
                }
            }
        }
        if failed.is_empty() {
            return Ok(());
        }
        return Err(CtlError::general(
            "down_partial_failure",
            format!("以下实例未能停止：{}", failed.join(", ")),
        ));
    }
    let name = c.name.as_deref().ok_or_else(|| {
        CtlError::usage("missing_name", "需要实例名，或使用 `--all` 停止全部实例")
    })?;
    let out = ops::down(ctx, name, grace)?;
    render::down(&out);
    Ok(())
}

/// 读 `run --env-file`：坏文件在 spawn 之前就失败，而不是前台跑起来才发现没钥。
fn run_credentials(c: &RunCmd) -> Result<CredEnv, CtlError> {
    let Some(raw) = c.env_file.as_deref() else {
        return Ok(CredEnv::default());
    };
    env_file::load(&paths::absolutize(&paths::expand_tilde(raw.trim()))?)
}

/// `run` 的 workspace / 端口 / 凭据准备（拆出来压 `run_foreground` 的复杂度）。
fn prepare_run(
    ctx: &Ctx,
    c: &RunCmd,
    workspace_cli: Option<&str>,
) -> Result<(PathBuf, u16, CredEnv, Vec<String>), CtlError> {
    paths::validate_name(&c.name)?;
    let workspace = paths::absolutize(&require_workspace(workspace_cli, "ctl run")?)?;
    if !workspace.is_dir() {
        return Err(CtlError::usage(
            "bad_workspace",
            format!("workspace 不存在或不是目录：{}", workspace.display()),
        ));
    }
    ctx.paths.ensure_dirs()?;

    let port = match c.port {
        Some(p) => p,
        None => ctx.pool.first_free()?,
    };
    let credentials = run_credentials(c)?;
    // 与 `start` 同一套友好预检（越界才阻断）；`run` 是前台模式，预检同样适用。
    let pf = preflight::check(c.serve_config.as_deref(), &workspace)?;
    Ok((workspace, port, credentials, pf.warnings))
}

fn foreground_spec(
    ctx: &Ctx,
    c: &RunCmd,
    workspace: &std::path::Path,
    port: u16,
    credentials: &CredEnv,
) -> SpawnSpec {
    SpawnSpec {
        workspace: Some(workspace.to_path_buf()),
        serve_config: c.serve_config.as_ref().map(PathBuf::from),
        port,
        yes: c.yes,
        no_tools: false,
        env: Default::default(),
        env_file_env: credentials.clone(),
        log_path: ctx.paths.log_path(&c.name),
        home: ctx.paths.instance_home(&c.name),
        ready_json: false,
        // 前台模式：日志直接进调用方的 stdout/stderr
        inherit_io: true,
        // 前台模式：与 ctl 同组，Ctrl-C / SIGTERM 天然同时到达两者
        own_process_group: false,
    }
}

/// 写 `starting` 记录，返回记录路径供收尾使用。
fn write_run_record(
    ctx: &Ctx,
    c: &RunCmd,
    workspace: &std::path::Path,
    port: u16,
    pid: u32,
    env_keys: Vec<String>,
) -> Result<PathBuf, CtlError> {
    let mut rec = InstanceRecord::new(&c.name);
    rec.state = InstanceState::Starting;
    rec.desired_state = DesiredState::Running;
    rec.port = Some(port);
    rec.pid = Some(pid);
    rec.pgid = Some(pid as i32);
    rec.boot_id = identity::boot_id();
    rec.pid_start_ticks = identity::pid_start_ticks(pid);
    rec.started_at = Some(chrono::Utc::now().to_rfc3339());
    rec.workspace = Some(workspace.display().to_string());
    rec.config = c.serve_config.clone();
    rec.env_keys = env_keys;
    rec.yes = c.yes;
    // 前台模式同样归 `cli`：`supervise` 不接管人工起的实例。
    rec.managed_by = Some(Origin::Cli.as_str().to_string());
    let path = ctx.record_path(&c.name)?;
    record::write_atomic(&path, &rec)?;
    Ok(path)
}

/// 收尾落 `stopped`；记录读不到时不影响退出码。
fn mark_run_stopped(path: &std::path::Path) -> Result<(), CtlError> {
    let Ok(Some(mut rec)) = record::read_optional(path) else {
        return Ok(());
    };
    rec.state = InstanceState::Stopped;
    rec.pid = None;
    rec.pgid = None;
    rec.base_url = None;
    record::write_atomic(path, &rec)
}

/// 前台运行：与 `start` 的区别是**不脱管**——ctl 阻塞到子进程退出。
fn run_foreground(ctx: &Ctx, c: &RunCmd, workspace_cli: Option<&str>) -> Result<(), CtlError> {
    let (workspace, port, credentials, warnings) = prepare_run(ctx, c, workspace_cli)?;
    render::warn(&warnings);
    let spec = foreground_spec(ctx, c, &workspace, port, &credentials);
    let mut spawned = spawn::spawn_serve(&spec)?;
    let pid = spawned.pid();
    let rec_path = write_run_record(ctx, c, &workspace, port, pid, spawned.env_keys)?;

    println!("前台运行实例 {}（pid {pid}）；Ctrl-C 结束", c.name);

    let status = spawned
        .child
        .wait()
        .map_err(|e| CtlError::general("wait_failed", format!("等待子进程退出失败：{e}")))?;

    // 无论成功与否都落 stopped，避免留下「ready 但进程已没了」的记录
    mark_run_stopped(&rec_path)?;

    if status.success() {
        Ok(())
    } else {
        Err(CtlError::general(
            "child_failed",
            format!("实例 {} 退出码 {:?}", c.name, status.code()),
        ))
    }
}

/// `gc`：回收已停止实例的数据面（实例目录与日志）。
///
/// 默认只报计划 —— 删的是会话库与 cwd，不是一条可以重建的状态记录，所以要显式
/// `--yes`。`--older-than` 的解析放在这里（CLI 边界），`gc` 模块只认 `Duration`。
fn gc_cmd(ctx: &Ctx, c: &GcCmd) -> Result<(), CtlError> {
    let older_than = match c.older_than.as_deref() {
        Some(raw) => Some(gc::parse_age(raw)?),
        None => None,
    };
    let opts = gc::GcOpts {
        older_than,
        keep_data: c.keep_data,
    };
    let plan = gc::purge(ctx, &opts, c.yes)?;
    render::gc(&plan, c.yes);
    Ok(())
}

fn logs_cmd(ctx: &Ctx, c: &LogsCmd) -> Result<(), CtlError> {
    let text = query::logs(ctx, &c.name, c.tail)?;
    if !text.is_empty() {
        println!("{text}");
    }
    if !c.follow {
        return Ok(());
    }
    follow_file(&ctx.paths.log_path(&c.name));
}

/// 简单 `tail -f`：轮询文件增长（不引 inotify，容器 overlayfs 上更可靠）。
fn follow_file(path: &std::path::Path) -> ! {
    use std::io::{Read, Seek, SeekFrom};

    let mut offset = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let len = match std::fs::metadata(path) {
            Ok(m) => m.len(),
            // 文件暂时不可读（被删/轮转）：下次再试
            Err(_) => continue,
        };
        if len < offset {
            // 被截断或轮转：从头读
            offset = 0;
        }
        if len <= offset {
            continue;
        }
        if let Ok(mut f) = std::fs::File::open(path) {
            if f.seek(SeekFrom::Start(offset)).is_err() {
                offset = 0;
                continue;
            }
            let mut buf = String::new();
            if f.read_to_string(&mut buf).is_ok() {
                print!("{buf}");
                offset = len;
            }
        }
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
