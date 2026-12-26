//! 输出层：人读表格与 `--json`。
//!
//! `--json` 是给脚本与客户端的**主契约**（状态文件只是可断线读取的缓存），
//! 字段名与状态文件保持一致，新增字段只增不删。

use std::path::Path;

use serde_json::json;

use super::decl;
use super::gc::{GcItem, GcPlan, GcTargetKind};
use super::ops::{DownOutcome, UpOutcome};
use super::probe::{Observed, Probe};
use super::query::PruneItem;
use super::record::InstanceRecord;
use super::supervise::Step;

/// `started_at` → 已运行秒数。
fn uptime_secs(rec: &InstanceRecord) -> Option<i64> {
    let started = rec.started_at.as_deref()?;
    let t = chrono::DateTime::parse_from_rfc3339(started).ok()?;
    Some(
        (chrono::Utc::now() - t.with_timezone(&chrono::Utc))
            .num_seconds()
            .max(0),
    )
}

fn human_uptime(secs: Option<i64>) -> String {
    match secs {
        None => "-".to_string(),
        Some(s) if s < 60 => format!("{s}s"),
        Some(s) if s < 3600 => format!("{}m{}s", s / 60, s % 60),
        Some(s) => format!("{}h{}m", s / 3600, (s % 3600) / 60),
    }
}

/// 单行 JSON（`ls --json` 的数组元素）。
pub fn row_json(rec: &InstanceRecord, p: &Probe) -> serde_json::Value {
    json!({
        "name": rec.name,
        "state": p.observed.as_str(),
        "desired_state": rec.desired_state.as_str(),
        "base_url": rec.base_url,
        "port": rec.port,
        "pid": rec.pid,
        "pgid": rec.pgid,
        "started_at": rec.started_at,
        "uptime_secs": uptime_secs(rec),
        "last_error": rec.last_error,
        "config_in_use": rec.config_in_use,
        "workspace": rec.workspace,
        "log": rec.log,
        "env_keys": rec.env_keys,
        "profile": rec.profile,
        "profile_in_use": rec.profile_in_use,
        // 退避重启进度：`--restart on-failure` 关闭时恒为 0 / null
        "restart_attempts": rec.restart_attempts,
        "next_restart_at": rec.next_restart_at,
        // 工具面的一部分：`--yes` 决定子实例的命令白名单是否生效，
        // 客户端要能展示它，不能只让人读 `status` 看得见。
        "yes": rec.yes,
    })
}

fn state_marker(observed: Observed) -> &'static str {
    match observed {
        Observed::Ready => "●",
        Observed::Starting => "◐",
        Observed::Held => "◐",
        Observed::Stale => "△",
        Observed::Stopped => "○",
        Observed::Failed => "×",
    }
}

/// `ls` 输出。
pub fn ls(rows: &[(InstanceRecord, Probe)], as_json: bool) {
    if as_json {
        let arr: Vec<serde_json::Value> = rows.iter().map(|(r, p)| row_json(r, p)).collect();
        println!("{}", serde_json::to_string_pretty(&arr).unwrap_or_default());
        return;
    }
    if rows.is_empty() {
        println!("（没有实例）");
        return;
    }
    println!(
        "{:<3} {:<16} {:<10} {:<26} {:<8} {:<8} WORKSPACE",
        "", "NAME", "STATE", "BASE_URL", "PID", "UPTIME"
    );
    for (rec, p) in rows {
        println!(
            "{:<3} {:<16} {:<10} {:<26} {:<8} {:<8} {}",
            state_marker(p.observed),
            rec.name,
            p.observed.as_str(),
            rec.base_url.as_deref().unwrap_or("-"),
            rec.pid.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
            human_uptime(uptime_secs(rec)),
            rec.workspace.as_deref().unwrap_or("-"),
        );
    }
}

/// `status --json` 的形状：`ls` 的一行 + 三项进程身份细节。
///
/// 抽成函数是为了能被契约测试直接比对键集：这份结构由 `crabmate-client` 直接消费，
/// 内联在 `println!` 里就只能靠「输出看起来对」来保证。
pub fn status_json(rec: &InstanceRecord, p: &Probe) -> serde_json::Value {
    let mut v = row_json(rec, p);
    if let Some(obj) = v.as_object_mut() {
        obj.insert("identity".to_string(), json!(identity_str(p)));
        obj.insert("pid_alive".to_string(), json!(p.pid_alive));
        obj.insert("tcp_ok".to_string(), json!(p.tcp_ok));
    }
    v
}

/// `status` 输出。
pub fn status(rec: &InstanceRecord, p: &Probe, as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&status_json(rec, p)).unwrap_or_default()
        );
        return;
    }
    println!("实例: {}", rec.name);
    println!(
        "  状态: {}{}",
        state_marker(p.observed),
        p.observed.as_str()
    );
    println!("  期望态: {}", rec.desired_state.as_str());
    println!("  base_url: {}", rec.base_url.as_deref().unwrap_or("-"));
    println!(
        "  端口: {}",
        rec.port
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".into())
    );
    println!("  pid/pgid: {:?}/{:?}", rec.pid, rec.pgid);
    println!("  已运行: {}", human_uptime(uptime_secs(rec)));
    println!("  进程身份: {}", identity_str(p));
    println!("  TCP 可达: {}", p.tcp_ok);
    println!("  workspace: {}", rec.workspace.as_deref().unwrap_or("-"));
    println!("  声明 config: {}", rec.config.as_deref().unwrap_or("-"));
    println!(
        "  实际 config: {}",
        rec.config_in_use.as_deref().unwrap_or("-")
    );
    println!("  日志: {}", rec.log.as_deref().unwrap_or("-"));
    println!("  环境变量(名): {}", rec.env_keys.join(", "));
    // `--yes` 决定工具面的白名单是否生效，属于「这个实例到底是什么」的一部分；
    // 只存在记录里而不显示，用户就只能靠翻命令行历史去确认。
    println!(
        "  跳过命令白名单: {}",
        if rec.yes { "是（--yes）" } else { "否" }
    );
    println!("  profile(声明): {}", rec.profile.as_deref().unwrap_or("-"));
    println!(
        "  profile(实际): {}",
        rec.profile_in_use.as_deref().unwrap_or("-")
    );
    if rec.profile != rec.profile_in_use {
        println!(
            "  提示: profile 已变更但实例未重启；执行 `crabmatectl restart {}` 才生效",
            rec.name
        );
    }
    if rec.restart_attempts > 0 || rec.next_restart_at.is_some() {
        println!(
            "  重启退避: 连续 {} 次，下次允许 {}（`--restart on-failure`）",
            rec.restart_attempts,
            rec.next_restart_at.as_deref().unwrap_or("-")
        );
    }
    if let Some(e) = rec.last_error.as_deref() {
        println!("  最近错误: {e}");
    }
}

fn identity_str(p: &Probe) -> &str {
    if p.identity.is_match() {
        "ok"
    } else {
        p.identity.reason().unwrap_or("—")
    }
}

/// 预检提示：走 stderr，不污染 `--json` 的 stdout。
pub fn warn(items: &[String]) {
    for w in items {
        eprintln!("WARN: {w}");
    }
}

/// `up` 的**说明**（如 `start` 的 workspace 取自哪个来源，#1629），**不是告警**。
///
/// 与 [`warn`] 分开是刻意的：`warn` 走 stderr 且带 `WARN:` 前缀，而一句「这次用了哪个目录」
/// 不该看着像出了问题 —— 说明走 stdout、原样打。
pub fn notes(items: &[String]) {
    for n in items {
        println!("{n}");
    }
}

/// `up` 输出。
pub fn up(out: &UpOutcome) {
    warn(&out.warnings);
    let rec = &out.record;
    if out.already_running {
        println!(
            "实例 {} 已在运行（未重复启动）：{}",
            rec.name,
            rec.base_url.as_deref().unwrap_or("-")
        );
        return;
    }
    match out.observed {
        Observed::Ready => println!(
            "实例 {} 已就绪：{}（pid {}）",
            rec.name,
            rec.base_url.as_deref().unwrap_or("-"),
            rec.pid.map(|v| v.to_string()).unwrap_or_else(|| "-".into())
        ),
        other => {
            println!("实例 {} 当前状态：{}", rec.name, other.as_str());
            if let Some(e) = rec.last_error.as_deref() {
                println!("  {e}");
            }
        }
    }
}

/// `down` 输出。
pub fn down(out: &DownOutcome) {
    if out.already_stopped {
        println!("实例 {} 未在运行（无需停止）", out.name);
        return;
    }
    if out.forced {
        println!(
            "实例 {} 已强制终止（宽限期内未退出，已用 SIGKILL）",
            out.name
        );
        println!(
            "  提示：serve 的优雅关停可能较慢；可用 `--timeout <SECS>` 放宽宽限期（见 `ctl logs`）"
        );
    } else {
        println!("实例 {} 已停止", out.name);
    }
}

/// `prune` 输出。
///
/// 被跳过的条目必须单独一行说明**为什么**：它们最需要被看见（记录指向活进程），
/// 混进「没清掉」里等于把最值得处理的情况静音。
pub fn prune(items: &[PruneItem], dry_run: bool) {
    if items.is_empty() {
        println!("没有可清理的记录");
        return;
    }
    for item in items {
        if let Some(reason) = item.refused.as_deref() {
            println!("跳过 {}（{}）：{reason}", item.name, item.observed.as_str());
            continue;
        }
        if dry_run {
            println!("将清理 {}（{}）", item.name, item.observed.as_str());
        } else {
            println!("已清理 {}（{}）", item.name, item.observed.as_str());
        }
    }
    if dry_run {
        println!("（dry-run：未实际删除；去掉 --dry-run 执行）");
    }
    // 被跳过时 `--force` 本来就是 false（见 `query::prune`），所以这里不必再问它：
    // 有 refused 条目就说明用户没加 `--force`。
    if items.iter().any(|i| i.refused.is_some()) {
        println!(
            "提示：跳过项由 `crabmatectl prune --force` 强制清理（会让仍在运行的进程失去记录）"
        );
    }
}

/// `gc` 输出。
///
/// 三类行刻意分开：**将删 / 已删**、**跳过（带原因）**、**只报告的残留**。混在一起
/// 会让「没删」看起来像「删了」，而这三类之后的动作完全不同（`--yes` / 先 `down` /
/// 人工确认）。
pub fn gc(plan: &GcPlan, applied: bool) {
    let reclaimable: Vec<&GcItem> = plan.items.iter().filter(|i| i.refused.is_none()).collect();
    if reclaimable.is_empty() && plan.orphans.is_empty() {
        println!("没有可回收的实例数据");
    }
    let verb = if applied { "已删除" } else { "将删除" };
    for item in &plan.items {
        print_gc_item(item, verb);
    }
    if !reclaimable.is_empty() {
        let total = human_bytes(reclaimable.iter().map(|i| i.bytes()).sum());
        if applied {
            println!("（合计释放 {total}）");
        } else {
            println!("（合计可释放 {total}；未实际删除，加 --yes 执行）");
        }
    }
    if !plan.orphans.is_empty() {
        println!(
            "提示：下列残留没有状态记录（多半是早前 `prune` 掉的），gc 不删它们 —— 请人工确认后清理："
        );
        for orphan in &plan.orphans {
            let paths: Vec<String> = orphan
                .paths
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            println!(
                "  {}：{}（{}）",
                orphan.name,
                paths.join("，"),
                human_bytes(orphan.bytes)
            );
        }
    }
}

fn print_gc_item(item: &GcItem, verb: &str) {
    if let Some(reason) = item.refused.as_deref() {
        println!("跳过 {}（{}）：{reason}", item.name, item.observed.as_str());
        return;
    }
    println!(
        "{verb} {}（{}，{}）",
        item.name,
        item.observed.as_str(),
        human_bytes(item.bytes())
    );
    for target in &item.targets {
        let what = match target.kind {
            GcTargetKind::Dir => "目录",
            GcTargetKind::File => "文件",
        };
        println!(
            "  [{what}] {}（{}）",
            target.path.display(),
            human_bytes(target.bytes)
        );
    }
}

/// 字节数的人读形式（`gc` 报「能释放多少」用；精确值仍可由 `ls -l` 得到）。
fn human_bytes(n: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = n as f64;
    if n < 1024 {
        return format!("{n} B");
    }
    if value < KIB * KIB {
        return format!("{:.1} KiB", value / KIB);
    }
    if value < KIB * KIB * KIB {
        return format!("{:.1} MiB", value / (KIB * KIB));
    }
    format!("{:.1} GiB", value / (KIB * KIB * KIB))
}

/// `add` 输出。
///
/// 必须当场说清三件事：它写的是**声明**不是进程；重复 `add` 不动既有条目
/// （覆盖会悄悄丢掉手工写的 `env`）；**省略 `--workspace` 时工作区是待绑定的**——不说
/// 这句，用户会以为实例已有目录，直到第一次工具调用撞上 `WORKSPACE_NOT_SET`。
pub fn decl_add(out: &decl::AddOutcome, path: &Path) {
    if out.created {
        println!("已在声明中新增实例 {}（{}）", out.name, path.display());
        if out.pending_workspace {
            println!(
                "  工作区待绑定：client 连上后经 `POST /workspace` 设置路径；\
                 在此之前工具调用返回 `WORKSPACE_NOT_SET`"
            );
        }
        println!(
            "  提示：只写了声明，进程还没起 —— 用 `crabmatectl start {}`，或让常驻 `supervise --watch` 收敛",
            out.name
        );
        return;
    }
    // 两个括号套在一起（`说明（…）（路径）`）读起来像笔误，路径单独一行
    println!("实例 {}：{}", out.name, out.note().unwrap_or("未改动"));
    println!("  声明文件：{}", path.display());
}

/// `remove` 输出：只删声明，不删数据。
pub fn decl_remove(out: &decl::RemoveOutcome, path: &Path) {
    if out.removed {
        println!("已从声明中删除实例 {}（{}）", out.name, path.display());
        println!("  提示：只删了声明，该实例的目录与日志仍在，运行中的进程也不会被停止");
        return;
    }
    println!(
        "实例 {} 不在声明中（{}），无需删除",
        out.name,
        path.display()
    );
}

/// `disable` / `enable` 输出。
///
/// 重点是把「配置已改」与「进程会怎样」分开说：这两个命令**不杀进程**，停/起都等
/// `supervise` 下一轮收敛（立即停止是 `down` 的事）。
pub fn decl_toggle(out: &decl::ToggleOutcome, path: &Path) {
    let verb = if out.enabled { "启用" } else { "停用" };
    if out.missing {
        println!(
            "实例 {} 不在声明中（{}），未{} —— 手工 `up` 起的实例不归声明管",
            out.name,
            path.display(),
            verb
        );
        return;
    }
    if out.changed {
        println!("已{}实例 {}（{}）", verb, out.name, path.display());
    } else {
        println!(
            "实例 {} 已是「{}」状态，未改动（{}）",
            out.name,
            verb,
            path.display()
        );
    }
    if out.cleared_down {
        println!("  已收回 `down` 留下的「用户显式停止」标记：下一轮收敛会重新拉起它");
    }
    if let Some(warn) = out.warning.as_deref() {
        eprintln!("WARN: {warn}");
    }
    println!(
        "  提示：只改了声明 —— 进程由常驻 `supervise --watch` 收敛{}",
        if out.enabled {
            "拉起"
        } else {
            "停掉（要立即停止请用 `crabmatectl stop`）"
        }
    );
}

/// `supervise` 输出：一行一个实例，先给动作再给原因。
///
/// `as_json` 只由 `--dry-run --json` 走到（CLI 侧用 `requires = "dry_run"` 钉死）。
/// 执行结果态（`started` / `stopped` / `failed`）**不走** JSON 面：一次性收敛的结论
/// 该由退出码与 `ls` / `status` 表达，再开一条形状只会多一份要维护的契约。
pub fn supervise(steps: &[Step], dry_run: bool, as_json: bool) {
    if as_json {
        let arr: Vec<serde_json::Value> = steps.iter().map(step_json).collect();
        println!("{}", serde_json::to_string_pretty(&arr).unwrap_or_default());
        return;
    }
    if dry_run {
        println!("（dry-run：只打印计划，不启动也不回收）");
    }
    if steps.is_empty() {
        println!("（声明为空，且没有需要回收的实例）");
        return;
    }
    for step in steps {
        println!("{}", supervise_line(step, dry_run));
    }
}

/// 声明不可用时的告警（走 stderr，并明确说「已暂停收敛」）。
pub fn supervise_refused(reason: &str) {
    eprintln!("WARN: 声明文件当前不可用，已暂停收敛（不启动、不回收）：{reason}");
}

/// 首轮收敛后写给 systemd 的 `STATUS=` 文案。
///
/// 与终端那份动作流水刻意不同：那里是逐条列出「对谁做了什么」（人读），
/// 这里只要一句能让 `systemctl --user status` 一眼看懂「成了没有、差谁」的话。
///
/// 回收（`Stop` / `Stopped`）与跳过（`Skipped`）都不计入失败：
/// 它们不是「该跑却没能跑起来」（`Skipped` 甚至是用户显式停的）。
pub fn readiness_status(steps: &[Step]) -> String {
    if steps.is_empty() {
        return "声明为空，无实例需要收敛".to_string();
    }
    let mut ready = 0usize;
    let mut failed: Vec<&str> = Vec::new();
    for step in steps {
        match step {
            Step::Running { .. } | Step::Started { .. } => ready += 1,
            Step::Failed { name, .. } => failed.push(name),
            Step::Start { .. } | Step::Stop { .. } | Step::Stopped { .. } => {}
            Step::Skipped { .. } => {}
        }
    }
    if failed.is_empty() {
        return format!("{ready} 个实例就绪");
    }
    format!(
        "{ready} 个实例就绪，{} 个未就绪：{}",
        failed.len(),
        failed.join(", ")
    )
}

/// 健康巡检的结果：**只在真有动作时输出**。
///
/// 被退避挡下的尝试刻意静默（`ctl status` 里能看到 `next_restart_at`）：
/// 崩溃循环最糟的输出是每 30 秒一条一模一样的日志。
pub fn restart(steps: &[Step]) {
    for step in steps {
        println!("{}", supervise_line(step, false));
    }
}

/// JSON 面的动作名（小写，客户端直接 `switch`；与 `ls --json` 的 `state` 同一风格）。
fn step_action(step: &Step) -> &'static str {
    match step {
        Step::Start { .. } => "start",
        Step::Stop { .. } => "stop",
        Step::Running { .. } => "running",
        Step::Started { .. } => "started",
        Step::Stopped { .. } => "stopped",
        Step::Skipped { .. } => "skipped",
        Step::Failed { .. } => "failed",
    }
}

/// `supervise --dry-run --json` 的单条计划。
///
/// 两条刻意的约束：
///
/// 1. **键集恒定** —— 每个 action 都带同样的键，用不到的为 `null`。客户端只需一处解析，
///    不必按 action 判断「这个字段在不在」；键集本身是对外契约，由
///    `fixtures/ctl_contract.json` 的 `supervise_step` 与 `cm_ctl::tests` 双向钉住。
/// 2. **只暴露 env 的键名** —— `StartSpec.env` 的值是配置、`env_file_env` 的值是凭据，
///    任一份落进 stdout 就等于「看一眼终端就拿到密码」。这与 `ls --json` 的 `env_keys`
///    是同一条边界，`step_json_hides_secret_values` 钉住它。
pub fn step_json(step: &Step) -> serde_json::Value {
    // 先铺满恒定键集（`null` 占位），再按 action 覆盖。刻意不先造 `json!({...})`
    // 再 `as_object_mut()`：那需要一次 `expect`，而生产路径的 unwrap/expect 有棘轮
    // （#1152）。直接用 `Map` 就没有这个口子。
    let mut obj = serde_json::Map::new();
    obj.insert("name".to_string(), json!(step.name()));
    obj.insert("action".to_string(), json!(step_action(step)));
    for key in [
        "reason",
        "restart",
        "port",
        "workspace",
        "profile",
        "no_tools",
        "env_keys",
        "cred_keys",
    ] {
        obj.insert(key.to_string(), serde_json::Value::Null);
    }
    match step {
        Step::Start {
            spec,
            restart,
            reason,
            ..
        } => {
            let env_keys: Vec<&String> = spec.env.keys().collect();
            // 凭据只取名字：`CredEnv` 的 `iter` 是唯一出口，值从不参与渲染。
            let cred_keys: Vec<&String> = spec.env_file_env.iter().map(|(k, _)| k).collect();
            obj.insert("reason".to_string(), json!(reason));
            obj.insert("restart".to_string(), json!(restart));
            obj.insert("port".to_string(), json!(spec.port));
            obj.insert("workspace".to_string(), json!(spec.workspace));
            obj.insert("profile".to_string(), json!(spec.profile));
            obj.insert("no_tools".to_string(), json!(spec.no_tools));
            obj.insert("env_keys".to_string(), json!(env_keys));
            obj.insert("cred_keys".to_string(), json!(cred_keys));
        }
        Step::Stop { reason, .. } | Step::Started { reason, .. } | Step::Skipped { reason, .. } => {
            obj.insert("reason".to_string(), json!(reason));
        }
        // `--json` 目前只在 dry-run 下暴露（计划态），下面是完整匹配，不留 `_` 兜底：
        // 将来若给结果态也开 JSON 面，得显式决定这些字段怎么落。
        Step::Failed { error, .. } => {
            obj.insert("reason".to_string(), json!(error));
        }
        Step::Running { .. } | Step::Stopped { .. } => {}
    }
    serde_json::Value::Object(obj)
}

fn supervise_line(step: &Step, dry_run: bool) -> String {
    match step {
        Step::Start {
            name,
            spec,
            restart,
            reason,
        } => {
            let verb = if *restart { "重启" } else { "启动" };
            let port = spec
                .port
                .map(|p| p.to_string())
                .unwrap_or_else(|| "自动".to_string());
            let mark = if dry_run { "+" } else { "●" };
            format!(
                "{mark} {name:<16} {verb}：端口 {port}，workspace {}（{reason}）",
                spec.workspace
                    .as_deref()
                    .unwrap_or("（待绑定：等 client 设置）")
            )
        }
        Step::Stop { name, reason } => {
            let mark = if dry_run { "−" } else { "○" };
            format!("{mark} {name:<16} 回收（{reason}）")
        }
        Step::Running { name } => format!("● {name:<16} 已就绪（无动作）"),
        Step::Started {
            name,
            restarted,
            reason,
        } => {
            // 显式回显「重启了什么、为什么」，否则用户只能从日志里猜
            let verb = if *restarted { "已重启" } else { "已启动" };
            format!("● {name:<16} {verb}（{reason}）")
        }
        Step::Stopped { name } => format!("○ {name:<16} 已回收"),
        Step::Skipped { name, reason } => format!("· {name:<16} 跳过：{reason}"),
        Step::Failed { name, error } => format!("× {name:<16} 失败：{error}"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::cm_ctl::env_file::CredEnv;
    use crate::cm_ctl::supervise::{StartSpec, Step};

    use super::{step_json, supervise_line};

    /// 计划行对待绑定实例必须显示「待绑定」，不能借 `run_command_working_dir`
    /// 或任何占位路径把它伪装成已选目录（#1183 §2 ②：`ls` / `status` / `--dry-run`
    /// 都要让「未绑定」对人可见）。
    #[test]
    fn dry_run_marks_pending_workspace() {
        let spec = StartSpec {
            workspace: None,
            serve_config: None,
            port: Some(8081),
            env: BTreeMap::new(),
            env_file_env: CredEnv::default(),
            profile: None,
            profile_fingerprint: None,
            no_tools: false,
        };
        let line = supervise_line(
            &Step::Start {
                name: "alpha".to_string(),
                spec,
                restart: false,
                reason: "声明新增".to_string(),
            },
            true,
        );

        assert!(line.starts_with('+'), "dry-run 用 `+` 前缀：{line}");
        assert!(
            line.contains("待绑定"),
            "待绑定实例的计划行必须写明「等 client 设置」，否则用户会以为它已有工作区：{line}"
        );
    }

    /// 对照组：有工作区时照原样回显路径——否则上一条的占位文案会把真实路径也吃掉。
    #[test]
    fn dry_run_shows_bound_workspace_path() {
        let spec = StartSpec {
            workspace: Some("/tmp/proj-a".to_string()),
            serve_config: None,
            port: None,
            env: BTreeMap::new(),
            env_file_env: CredEnv::default(),
            profile: None,
            profile_fingerprint: None,
            no_tools: false,
        };
        let line = supervise_line(
            &Step::Start {
                name: "alpha".to_string(),
                spec,
                restart: true,
                reason: "profile 变更".to_string(),
            },
            true,
        );

        assert!(line.contains("/tmp/proj-a"), "{line}");
        assert!(
            !line.contains("待绑定"),
            "已绑定的实例不应显示待绑定：{line}"
        );
    }

    /// `--json` 计划里只能出现 env 的**名**。
    ///
    /// 值一旦进 stdout，`supervise --dry-run --json` 就成了「一条打印凭据的命令」——
    /// 而它的典型用途恰恰是把输出贴进 issue、交给客户端或写进脚本日志。
    #[test]
    fn step_json_hides_secret_values() {
        let mut env = BTreeMap::new();
        env.insert("RUST_LOG".to_string(), "debug".to_string());
        let mut cred = CredEnv::default();
        cred.insert("API_KEY".to_string(), "sk-fake-not-a-real-key".to_string());
        let spec = StartSpec {
            workspace: None,
            serve_config: None,
            port: None,
            env,
            env_file_env: cred,
            profile: None,
            profile_fingerprint: None,
            no_tools: false,
        };
        let v = step_json(&Step::Start {
            name: "alpha".to_string(),
            spec,
            restart: false,
            reason: "声明新增".to_string(),
        });

        let text = v.to_string();
        assert!(!text.contains("debug"), "env 值不得进 JSON：{text}");
        assert!(
            !text.contains("sk-fake-not-a-real-key"),
            "凭据值不得进 JSON：{text}"
        );
        assert_eq!(v["action"], "start");
        assert_eq!(v["env_keys"], serde_json::json!(["RUST_LOG"]));
        assert_eq!(v["cred_keys"], serde_json::json!(["API_KEY"]));
    }
}
