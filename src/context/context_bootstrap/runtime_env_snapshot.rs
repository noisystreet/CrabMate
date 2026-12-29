//! 运行时环境快照：「我在什么环境里」的只读事实（`#1526` A1a 首轮注入，A1b 起改在 `prepare`
//! 阶段注入、**内容变化才重建**）。
//!
//! **位置契约**：注入到**开头**（开头连续 `system` 之后、首条真实 user 之前），不追加到末尾——
//! 末尾那条 `role: user` 会被模型当成「最新一条用户发言」，于是每轮先应一句「环境快照已收到」。
//! 实证参考 SWE-agent `config/default.yaml`：`working_dir` 在首条 instance（user）模板里一次给出，
//! 后续每步只有 `OBSERVATION`。
//!
//! **为什么需要**：全仓原本只有 `diagnostic_summary` 输出 `std::env::consts::OS`，而它是**工具返回**
//! ——模型得先想到去调才知道。默认可见之后，它就不会写出 Windows 路径、假设机器上没有的工具链、
//! 或把「进程 cwd」与「会话工作区根」当成同一件事。
//!
//! **脱敏是本模块的硬约束**（快照会随请求发往第三方网关）：
//! - `cwd` 与工作区根：会话根内给相对路径，根外给「（工作区外）+ 末段」——上级目录
//!   （`/home/<user>/…`）等于把账户名带出去；而**只留裸末段**会与工作区根同名（`cwd` 在
//!   `…/instances/server`、根在 `…/crabmate/server` 时两边都叫 `server`），模型会误判
//!   「cwd 就是根」，因此标注不可省。
//! - 允许根只报**数量**，不列路径。
//! - 不含主机名、不含任何环境变量取值。
//!
//! 探测复用 [`crate::cm_tool_exec::capture_trimmed`]，按
//! `runtime_env_snapshot_probe_cache_ttl_secs` 做进程内缓存：`rustc -V` 在一个进程生命周期内
//! 基本不变，**每轮**都起子进程是白付的启动成本——TTL 命中时是纯内存读，未命中才起
//! `rustc -V` / `cargo -V` 两个子进程（落在 async 的 `prepare` 路径上，见下方风险说明）。

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::cm_config::AgentConfig;
use crate::cm_tool_exec::capture_trimmed;

/// 探测结果的进程内缓存：`(取样时刻, 已渲染的「工具链」一行)`。
///
/// 用 `Mutex` 而非 `OnceLock`：TTL 到期需要重探，`OnceLock` 只能写一次。
static PROBE_CACHE: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// 渲染快照正文；关闭（`_enabled = false` 或预算 `0`）时返回 `None`。
///
/// 双闸与其它注入项一致：`_enabled` 表达意图，`max_chars = 0` 是运行期硬关。
/// `session_permission_level` 是本会话**实际生效**的等级（可能被角色 / 上限钳制）；
/// `None` 时回退 `cfg.permission.permission_level`（进程默认）。
#[must_use]
pub fn build_runtime_env_snapshot_markdown(
    workspace_root: &Path,
    cfg: &AgentConfig,
    session_permission_level: Option<&str>,
) -> Option<String> {
    let c = &cfg.context_bootstrap_inject;
    if !c.runtime_env_snapshot_enabled || c.runtime_env_snapshot_max_chars == 0 {
        return None;
    }
    let mut out = render_body(
        workspace_root,
        cfg,
        c.runtime_env_snapshot_probe_cache_ttl_secs,
        session_permission_level,
    );
    truncate_in_place_with_notice(&mut out, c.runtime_env_snapshot_max_chars);
    Some(out)
}

/// 供 `prepare_messages_for_model`：**内容变了才重建**，未变化则原地保留（`#1526` A1b）。
///
/// **为什么不每轮重发**：重建点是「追加到消息末尾」，而末尾那条 `role: user` 会被模型当成
/// 「最新一条用户发言」，于是它每轮先回一句「环境快照已收到」再干活；实测 worker3 会话里
/// 23% 的 assistant 回复被这句占了开头，还出现过一次它自己调和 `cwd` 与根矛盾的废话。
/// 正文逐字未变时保留原条，快照就不再抢末位。
///
/// 关闭（`_enabled = false` / `max_chars = 0`）时**仍会 strip 旧条**：旧副本留着会与
/// 当前配置各说一套（这正是 `#1475` 的坑）。
pub fn sync_runtime_env_snapshot_user_message(
    messages: &mut Vec<crate::cm_types::Message>,
    workspace_root: Option<&Path>,
    cfg: &AgentConfig,
    session_permission_level: Option<&str>,
) {
    let root = workspace_root
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new(""));
    // 关闭也要走 retain：提前 return 会留下过期副本（#1475）。
    let Some(body) = build_runtime_env_snapshot_markdown(root, cfg, session_permission_level)
    else {
        messages.retain(|m| !crate::cm_types::is_runtime_env_snapshot_injection(m));
        return;
    };
    // 已有唯一一条且正文逐字相同 ⇒ 原样留着，不 strip、不重插。
    if has_unchanged_snapshot(messages, &body) {
        return;
    }
    messages.retain(|m| !crate::cm_types::is_runtime_env_snapshot_injection(m));
    if messages.is_empty() {
        return;
    }
    // 注入到**开头**（首条真实 user 之前），而不是末尾。
    // 末尾那条 `role: user` 会被模型当成「最新一条用户发言」，于是每轮先应一句
    // 「环境快照已收到」再干活；放开头它只是会话起点的事实陈述。
    // 实证：SWE-agent 把 `working_dir` 放进首条 instance（user）模板，后续每步只有 OBSERVATION。
    let at = snapshot_insert_index(messages);
    messages.insert(
        at,
        crate::cm_types::Message {
            role: "user".to_string(),
            content: Some(body.into()),
            reasoning_content: None,
            reasoning_details: None,
            tool_calls: None,
            name: Some(crate::cm_types::CRABMATE_RUNTIME_ENV_SNAPSHOT_NAME.to_string()),
            tool_call_id: None,
        },
    );
}

/// 快照插入位置：最后一条**开头连续** `system` 之后。
///
/// **只**跨越开头连续的 system，不碰中段/末尾的临时 system——`system_execution_constraint_hint`
/// 会 push 到末尾，若按「最后一个 system」定位会把快照顶到它后面，等于又回到抢末位。
///
/// role 用 `trim().eq_ignore_ascii_case` 判定，与 [`crate::cm_types`] 里
/// `role_is_system_for_vendor` 同一口径；精确比较会在 role 写成 `System` 时把快照插到
/// system prompt **之前**。
fn snapshot_insert_index(messages: &[crate::cm_types::Message]) -> usize {
    messages
        .iter()
        .position(|m| !m.role.trim().eq_ignore_ascii_case("system"))
        .unwrap_or(messages.len())
}

/// 是否已有一条正文与 `body` 逐字相同的快照。
///
/// 多于一条时一律返回 `false`（交给调用方统一 strip + push 收敛成一条）——重复本身
/// 就是需要重建的信号，不该因为「其中一条对得上」而放过。
fn has_unchanged_snapshot(messages: &[crate::cm_types::Message], body: &str) -> bool {
    let mut existing = messages
        .iter()
        .filter(|m| crate::cm_types::is_runtime_env_snapshot_injection(m));
    let Some(first) = existing.next() else {
        return false;
    };
    if existing.next().is_some() {
        return false;
    }
    crate::cm_types::message_content_as_str(&first.content).is_some_and(|c| c == body)
}

fn render_body(
    workspace_root: &Path,
    cfg: &AgentConfig,
    ttl_secs: u64,
    session_permission_level: Option<&str>,
) -> String {
    let root = Some(workspace_root).filter(|p| !p.as_os_str().is_empty());
    let mut lines = vec![
        "## 运行时环境快照（内容变化时刷新；只读事实）".to_string(),
        String::new(),
        format!(
            "- 平台: {} / {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        format!(
            "- 会话工作区根: {}",
            root.map_or_else(|| "(未设置)".to_string(), workspace_root_label)
        ),
    ];
    if let Ok(cwd) = std::env::current_dir() {
        lines.push(format!(
            "- 进程 cwd: {}",
            root.map_or_else(|| basename_or_unknown(&cwd), |r| display_in_root(&cwd, r))
        ));
    }
    lines.push(format!(
        "- 工作区允许根: {} 个",
        cfg.workspace_roots.workspace_allowed_roots.len()
    ));
    lines.push(format!("- 工具链: {}", probe_toolchain(ttl_secs)));
    lines.push(format!(
        "- 权限等级（{}）: {}",
        if session_permission_level.is_some() {
            "本会话生效"
        } else {
            "进程默认"
        },
        session_permission_level.unwrap_or_else(|| cfg.permission.permission_level.as_str())
    ));
    lines.push(String::new());
    lines.push(
        "路径已脱敏：会话根内用相对路径，根外标注「（工作区外）」+ 末段；不含主机名与环境变量取值。"
            .to_string(),
    );
    lines.join("\n")
}

/// 会话根的展示形态。
///
/// **不能**用 [`display_in_root`]：`display_in_root(root, root)` 恒为 `.`，而「我在哪个项目里」
/// 恰恰是这条快照最该回答的问题。改为给**末段**（项目目录名）——既让模型认得出工作区，
/// 又不把 `/home/<user>/...` 的上级目录带出去。
fn workspace_root_label(root: &Path) -> String {
    format!("./（{}）", basename_or_unknown(root))
}

/// `path` 相对 `root` 的展示形态；不在根内则标注「（工作区外）」+ 末段。
///
/// **不能**只留裸末段：`cwd` 在 `…/instances/server`、根在 `…/crabmate/server` 时两边都叫
/// `server`，模型会把 cwd 误认成工作区根（worker3 的 `worker3` 则因看不出归属而多花一句话
/// 去调和）。标注既保住脱敏（上级目录仍不外发），又把「这不是根」说明白。
fn display_in_root(path: &Path, root: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rest) if rest.as_os_str().is_empty() => ".".to_string(),
        Ok(rest) => format!("./{}", rest.display()),
        Err(_) => format!("（工作区外）{}", basename_or_unknown(path)),
    }
}

fn basename_or_unknown(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(未知)".to_string())
}

/// 工具链版本一行；`ttl_secs = 0` 表示禁用缓存（每次重探）。
fn probe_toolchain(ttl_secs: u64) -> String {
    if ttl_secs == 0 {
        return render_toolchain();
    }
    let ttl = Duration::from_secs(ttl_secs);
    if let Ok(guard) = PROBE_CACHE.lock()
        && let Some((at, body)) = guard.as_ref()
        && at.elapsed() < ttl
    {
        return body.clone();
    }
    let body = render_toolchain();
    if let Ok(mut guard) = PROBE_CACHE.lock() {
        *guard = Some((Instant::now(), body.clone()));
    }
    body
}

fn render_toolchain() -> String {
    let rustc = capture_trimmed("rustc", &["-V"]).unwrap_or_else(|| "rustc 不可用".to_string());
    let cargo = capture_trimmed("cargo", &["-V"]).unwrap_or_else(|| "cargo 不可用".to_string());
    format!("{rustc} · {cargo}")
}

/// 软上限：截断提示本身不计入 `max_chars`（与 `living_docs` / 依赖摘要同一约定），
/// 因此被截断的正文会比预算多出约 40 字符。
///
/// **原地改写**并写入本模块专属的提示文案（与 `crate::text_util` 三份纯函数契约不同），
/// 故留本地。
fn truncate_in_place_with_notice(out: &mut String, max_chars: usize) {
    if out.chars().count() <= max_chars {
        return;
    }
    let keep = max_chars.saturating_sub(24);
    let head: String = out.chars().take(keep).collect();
    *out = format!("{head}\n\n[... 已按 runtime_env_snapshot_max_chars 截断 ...]");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn cfg_with(enabled: bool, max_chars: usize) -> AgentConfig {
        let mut cfg = crate::cm_config::load_config(None).expect("embed default config");
        cfg.context_bootstrap_inject.runtime_env_snapshot_enabled = enabled;
        cfg.context_bootstrap_inject.runtime_env_snapshot_max_chars = max_chars;
        cfg
    }

    /// 双闸：`_enabled = false` 或预算 `0` 都不产出（与其它注入项同一套语义）。
    #[test]
    fn disabled_or_zero_budget_yields_none() {
        let root = Path::new(".");
        assert!(
            build_runtime_env_snapshot_markdown(root, &cfg_with(false, 2000), None).is_none(),
            "enabled=false 时不得注入"
        );
        assert!(
            build_runtime_env_snapshot_markdown(root, &cfg_with(true, 0), None).is_none(),
            "max_chars=0 时不得注入"
        );
        assert!(
            build_runtime_env_snapshot_markdown(root, &cfg_with(true, 2000), None).is_some(),
            "默认配置应产出正文"
        );
    }

    /// 脱敏口径：会话根内的路径给相对形态，根外**只留末段**且标注「（工作区外）」。
    ///
    /// 这是本模块唯一不可逆的约束（快照发往第三方网关），故单独钉住。
    #[test]
    fn paths_outside_root_lose_their_parents() {
        let root = PathBuf::from("/srv/workspace");
        assert_eq!(display_in_root(&root, &root), ".");
        assert_eq!(
            display_in_root(&root.join("src/main.rs"), &root),
            "./src/main.rs"
        );
        // 根外：只保留末段，`/home/alice/...` 里的 `alice` 不得出现。
        let outside = display_in_root(Path::new("/home/alice/secret"), &root);
        assert_eq!(outside, "（工作区外）secret");
        assert!(
            !outside.contains("alice"),
            "根外路径泄露了上级目录: {outside}"
        );
    }

    /// 根外路径必须带「工作区外」标注，不能与同名的工作区根混淆。
    ///
    /// 实测事故：`cwd=/…/instances/server` 与 `root=/…/crabmate/server` 在「只留末段」
    /// 的旧口径下都渲染成 `server`，模型据此认定「cwd 就是工作区根」。
    #[test]
    fn outside_root_is_marked_so_it_cannot_pass_as_the_root() {
        let root = PathBuf::from("/home/gzz/crabmate/server");
        let cwd = PathBuf::from("/home/gzz/.local/state/crabmate/instances/server");
        let shown = display_in_root(&cwd, &root);
        assert_eq!(shown, "（工作区外）server", "根外必须标注，否则与根同名");
        // 与「根自身」的展示形态必须可区分。
        assert_ne!(shown, ".", "根外不得渲染成 `.`");
        assert_ne!(shown, "server", "根外不得是裸末段");
        assert!(
            !shown.contains("gzz") && !shown.contains(".local"),
            "不得带出上级目录: {shown}"
        );
    }

    /// 会话根必须给出**末段**（项目名），而不是恒定的 `.`。
    ///
    /// 回归守卫：初版误用 `display_in_root(root, root)`，那一行恒为 `.`——等于没回答
    /// 「我在哪个项目里」，而这是整条快照最该回答的问题。
    #[test]
    fn workspace_root_label_keeps_the_project_name() {
        let label = workspace_root_label(Path::new("/srv/acme/crabmate"));
        assert_eq!(label, "./（crabmate）");
        assert!(!label.contains("acme"), "不得带出上级目录: {label}");
    }

    /// 正文包含关键事实且**不含**绝对路径的上级片段。
    #[test]
    fn body_reports_platform_and_toolchain() {
        let cfg = cfg_with(true, 4000);
        let root = std::env::current_dir().expect("cwd");
        let body = build_runtime_env_snapshot_markdown(&root, &cfg, None).expect("应产出正文");
        assert!(body.contains("运行时环境快照"), "{body}");
        assert!(body.contains(std::env::consts::OS), "应报告平台: {body}");
        assert!(body.contains("工具链:"), "{body}");
        assert!(body.contains("工作区允许根:"), "{body}");
    }

    /// 预算极小时截断（`max_chars` 是**软**上限：截断提示本身不计入预算）。
    #[test]
    fn tiny_budget_is_truncated() {
        let cfg = cfg_with(true, 64);
        let root = std::env::current_dir().expect("cwd");
        let body = build_runtime_env_snapshot_markdown(&root, &cfg, None).expect("应产出正文");
        assert!(
            body.contains("已按 runtime_env_snapshot_max_chars 截断"),
            "应出现截断标记（而不是静默丢弃）: {body}"
        );
        // 上界只为挡住「无界增长」；`+64` 容纳截断提示本身（见 `truncate_in_place_with_notice` 的软上限说明）。
        assert!(body.chars().count() <= 64 + 64, "截断后仍无界增长: {body}");
    }

    /// `#1526` A1b：每轮同步幂等（只留一条），关闭时**剥掉旧条**而不是留旧副本。
    ///
    /// 后半段是 `#1475` 的坑：关闭时若提前 `return`（不做 retain），旧副本会继续留在
    /// 消息里，与新配置「各说一套」。
    #[test]
    fn sync_keeps_one_and_strips_when_disabled() {
        let root = std::env::current_dir().expect("cwd");
        let mut messages = vec![crate::cm_types::Message::user_only("hi")];

        sync_runtime_env_snapshot_user_message(
            &mut messages,
            Some(&root),
            &cfg_with(true, 2000),
            None,
        );
        sync_runtime_env_snapshot_user_message(
            &mut messages,
            Some(&root),
            &cfg_with(true, 2000),
            None,
        );
        let shots = messages
            .iter()
            .filter(|m| crate::cm_types::is_runtime_env_snapshot_injection(m))
            .count();
        assert_eq!(shots, 1, "重复同步不应堆叠快照条");

        sync_runtime_env_snapshot_user_message(
            &mut messages,
            Some(&root),
            &cfg_with(false, 2000),
            None,
        );
        assert_eq!(messages.len(), 1, "enabled=false 时应只剩真实消息");
        sync_runtime_env_snapshot_user_message(
            &mut messages,
            Some(&root),
            &cfg_with(true, 0),
            None,
        );
        assert_eq!(messages.len(), 1, "预算 0 同样视为关闭");
    }

    /// 正文未变时**原地保留**：不重插、也不挪位置。
    ///
    /// 回归守卫（`#1526` 后续）：旧实现每轮 `retain` + `push`，快照恒落在消息末尾，模型把它
    /// 当成当前指令，每轮先回一句「环境快照已收到」再干活 —— worker3 会话 47 条 assistant 里
    /// 有 11 条如此，且全部集中在同一个长回合（第 9 个 turn）的连续迭代中。
    #[test]
    fn unchanged_snapshot_keeps_its_original_position() {
        let root = std::env::current_dir().expect("cwd");
        let cfg = cfg_with(true, 2000);
        // 真实会话形状：system 打头，其后是首条真实 user。
        let mut messages = vec![
            crate::cm_types::Message::system_only("sys"),
            crate::cm_types::Message::user_only("hi"),
        ];
        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);
        assert_eq!(messages.len(), 3, "首轮应注入一条");
        assert!(
            crate::cm_types::is_runtime_env_snapshot_injection(&messages[1]),
            "快照应插在 system 之后、首条真实 user 之前"
        );
        let first_body = crate::cm_types::message_content_as_str(&messages[1].content)
            .expect("快照正文")
            .to_string();

        // 模拟下一轮：真实用户消息追加到末尾之后，再同步一次。
        messages.push(crate::cm_types::Message::user_only("继续"));
        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);

        assert_eq!(messages.len(), 4, "内容未变不应新增快照条");
        assert!(
            crate::cm_types::is_runtime_env_snapshot_injection(&messages[1]),
            "快照应留在原位（索引 1），不得被挪动"
        );
        assert_eq!(
            crate::cm_types::message_content_as_str(&messages[1].content).expect("正文"),
            first_body,
            "未变化时正文不得被重写"
        );
        assert!(
            !crate::cm_types::is_runtime_env_snapshot_injection(messages.last().expect("非空")),
            "末位应是真实用户消息，而不是快照"
        );
    }

    /// 正文变化（会话级权限等级切换）时才重建，且重建后仍只留一条、仍落在开头。
    #[test]
    fn changed_snapshot_is_rebuilt_once() {
        let root = std::env::current_dir().expect("cwd");
        let cfg = cfg_with(true, 4000);
        let mut messages = vec![
            crate::cm_types::Message::system_only("sys"),
            crate::cm_types::Message::user_only("hi"),
        ];
        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);
        let before = crate::cm_types::message_content_as_str(&messages[1].content)
            .expect("正文")
            .to_string();

        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, Some("read"));

        let shots: Vec<_> = messages
            .iter()
            .filter(|m| crate::cm_types::is_runtime_env_snapshot_injection(m))
            .collect();
        assert_eq!(shots.len(), 1, "重建不得堆叠出第二条");
        let after = crate::cm_types::message_content_as_str(&shots[0].content)
            .expect("正文")
            .to_string();
        assert_ne!(before, after, "正文应随权限等级变化");
        assert!(
            after.contains("权限等级（本会话生效）: read"),
            "应换成会话级等级: {after}"
        );
        // 「变了就重建」的重建结果**仍在开头**，不是被顶到末尾。
        assert!(
            crate::cm_types::is_runtime_env_snapshot_injection(&messages[1]),
            "重建后应仍在开头位置"
        );
    }

    /// 历史里残留两条快照时收敛为一条。
    ///
    /// `has_unchanged_snapshot` 不能因为「其中一条对得上」就放过——重复本身就是重建信号。
    #[test]
    fn duplicate_snapshots_collapse_to_one() {
        let root = std::env::current_dir().expect("cwd");
        let cfg = cfg_with(true, 2000);
        let mut messages = vec![
            crate::cm_types::Message::system_only("sys"),
            crate::cm_types::Message::user_only("hi"),
        ];
        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);
        // 复制 index 1 的快照，构造「历史里残留两条」。
        messages.push(messages[1].clone());
        assert_eq!(messages.len(), 4, "构造出两条同内容快照");

        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);

        let shots = messages
            .iter()
            .filter(|m| crate::cm_types::is_runtime_env_snapshot_injection(m))
            .count();
        assert_eq!(shots, 1, "重复快照应收敛成一条");
    }

    /// 位置契约：快照落在**首条真实 user 之前**，且不在末位。
    ///
    /// 这是本次改动的核心——末尾那条 `role: user` 会被模型当成「最新一条用户发言」，
    /// 于是每轮先回一句「环境快照已收到」。放开头它只是会话起点的事实陈述。
    #[test]
    fn snapshot_goes_before_first_real_user() {
        let root = std::env::current_dir().expect("cwd");
        let cfg = cfg_with(true, 2000);
        let mut messages = vec![
            crate::cm_types::Message::system_only("sys"),
            crate::cm_types::Message::user_only("真实提问"),
        ];
        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);

        assert_eq!(messages.len(), 3);
        assert!(
            crate::cm_types::is_runtime_env_snapshot_injection(&messages[1]),
            "快照应紧跟 system"
        );
        assert_eq!(
            crate::cm_types::message_content_as_str(&messages[2].content),
            Some("真实提问"),
            "首条真实 user 应留在快照之后"
        );
        assert!(
            !crate::cm_types::is_runtime_env_snapshot_injection(messages.last().expect("非空")),
            "末位不得是快照"
        );
    }

    /// 开头有多条 system 时，快照插在**最后一条之后**，不得插进 system 之间。
    #[test]
    fn snapshot_goes_after_all_leading_systems() {
        let root = std::env::current_dir().expect("cwd");
        let cfg = cfg_with(true, 2000);
        let mut messages = vec![
            crate::cm_types::Message::system_only("base"),
            crate::cm_types::Message::system_only("increment"),
            crate::cm_types::Message::user_only("真实提问"),
        ];
        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);

        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].role, "system", "system prompt 应仍在最前");
        assert_eq!(messages[1].role, "system", "第二条 system 不得被插断");
        assert!(
            crate::cm_types::is_runtime_env_snapshot_injection(&messages[2]),
            "快照应插在全部开头 system 之后"
        );
    }

    /// 没有 system 头时插到 index 0（仍在首条真实 user 之前）。
    #[test]
    fn snapshot_at_head_when_no_system_prefix() {
        let root = std::env::current_dir().expect("cwd");
        let cfg = cfg_with(true, 2000);
        let mut messages = vec![crate::cm_types::Message::user_only("真实提问")];
        sync_runtime_env_snapshot_user_message(&mut messages, Some(&root), &cfg, None);

        assert_eq!(messages.len(), 2);
        assert!(
            crate::cm_types::is_runtime_env_snapshot_injection(&messages[0]),
            "无 system 头时应插到最前"
        );
        assert_eq!(
            crate::cm_types::message_content_as_str(&messages[1].content),
            Some("真实提问")
        );
    }

    /// 会话级生效权限优先于进程默认——A1b 相对 A1a 的唯一语义增量。
    #[test]
    fn session_permission_overrides_process_default() {
        let root = std::env::current_dir().expect("cwd");
        let cfg = cfg_with(true, 4000);

        let session = snapshot_body(&root, &cfg, Some("read"));
        assert!(
            session.contains("权限等级（本会话生效）: read"),
            "会话级等级应被采用: {session}"
        );

        let process = snapshot_body(&root, &cfg, None);
        assert!(
            process.contains(&format!(
                "权限等级（进程默认）: {}",
                cfg.permission.permission_level.as_str()
            )),
            "None 时应回退进程默认: {process}"
        );
    }

    fn snapshot_body(root: &Path, cfg: &AgentConfig, level: Option<&str>) -> String {
        let mut messages = vec![
            crate::cm_types::Message::system_only("sys"),
            crate::cm_types::Message::user_only("hi"),
        ];
        sync_runtime_env_snapshot_user_message(&mut messages, Some(root), cfg, level);
        assert_eq!(messages.len(), 3, "应注入一条快照");
        assert!(
            crate::cm_types::is_runtime_env_snapshot_injection(&messages[1]),
            "快照应插在 system 之后"
        );
        crate::cm_types::message_content_as_str(&messages[1].content)
            .expect("快照正文")
            .to_string()
    }
}
