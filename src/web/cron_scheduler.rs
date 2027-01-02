//! `serve` 内定时对话：顶层 **`[[scheduled_agent_task]]`** 的 **croner** 六段表达式，按 **UTC** 触发。
//!
//! 不引独立调度库：每个任务一个 `tokio::spawn` 出来的循环——算下次触发 → 睡到点 →
//! 触发一轮 `run_scheduled_json_turn`（与 `tokio-cron-scheduler` 时代走同一条 `chat` 队列路径）。

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use croner::parser::{CronParser, Seconds};
use log::{info, warn};

use crate::chat_job_queue;
use crate::config::ScheduledAgentTask;
use crate::types::LlmSeedOverride;

use axum::extract::FromRef;

use super::app_state::AppState;
use super::app_state_facets::WebChatTurnAppFacet;
use super::chat_handlers::{normalize_agent_role, prepare_json_chat_enqueue};

/// 单次 `sleep` 的切片上限：分段等待既能吸收系统时钟跳变（NTP 校正 / 挂起恢复），
/// 也避免一次睡一个超长 `Duration`。
const SLEEP_SLICE: Duration = Duration::from_secs(60);

/// 解析 `schedule`：**croner 六段、秒必填**、UTC。
///
/// 与旧 `tokio-cron-scheduler` 的 `Job::new_async` 同源同选项（其内部即
/// `CronParser::builder().seconds(Seconds::Required).dom_and_dow(true)`），所以既有配置串的含义不变。
/// 启动校验（`cm_config::scheduled_agent_task`）与触发共用本入口，避免两处解析口径漂移。
pub(crate) fn parse_schedule_cron(schedule: &str) -> Result<croner::Cron, String> {
    CronParser::builder()
        .seconds(Seconds::Required)
        .dom_and_dow(true)
        .build()
        .parse(schedule)
        .map_err(|e| e.to_string())
}

/// `now` **之后**（不含 `now`）的下一次触发时刻；算不出未来时刻时返回 `None`。
fn next_occurrence_after(cron: &croner::Cron, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    cron.find_next_occurrence(&now, false).ok()
}

/// 睡到 `target`（UTC）：每段醒来重算剩余时间。
async fn sleep_until_utc(target: DateTime<Utc>) {
    loop {
        let Ok(remain) = (target - Utc::now()).to_std() else {
            // 目标时刻已过（时钟回拨 / 调度迟到）：直接触发。
            return;
        };
        if remain.is_zero() {
            return;
        }
        tokio::time::sleep(remain.min(SLEEP_SLICE)).await;
    }
}

/// 启动 cron：按当前配置注册任务并 `tokio::spawn` 各自的定时循环。
pub(crate) fn spawn_serve_cron_scheduler(state: Arc<AppState>, tasks: Vec<ScheduledAgentTask>) {
    for t in tasks {
        let cron = match parse_schedule_cron(&t.schedule) {
            Ok(c) => c,
            Err(e) => {
                warn!(
                    target: "crabmate",
                    "跳过定时任务 id={} schedule={} err={}",
                    t.id,
                    t.schedule,
                    e
                );
                continue;
            }
        };
        info!(
            target: "crabmate",
            "定时任务已注册 id={} schedule={}",
            t.id,
            t.schedule
        );
        spawn_task_loop(Arc::clone(&state), t, cron);
    }
}

/// 单个任务的定时循环：睡到下次触发时刻，`spawn` 一轮对话。
///
/// 触发本身 `spawn` 出去而不 `await`：与旧库「每次 tick 独立起一次」一致，一次慢入队不会推迟后续触发；
/// 重入同样允许，由 `chat` 队列自己限流（满则 warn 丢弃）。
fn spawn_task_loop(state: Arc<AppState>, task: ScheduledAgentTask, cron: croner::Cron) {
    tokio::spawn(async move {
        loop {
            let Some(next) = next_occurrence_after(&cron, Utc::now()) else {
                warn!(
                    target: "crabmate",
                    "定时任务 id={} 算不出下一次触发时刻，停止调度",
                    task.id
                );
                return;
            };
            sleep_until_utc(next).await;
            tokio::spawn(run_scheduled_json_turn(Arc::clone(&state), task.clone()));
        }
    });
}

async fn run_scheduled_json_turn(state: Arc<AppState>, task: ScheduledAgentTask) {
    let state = WebChatTurnAppFacet::from_ref(&state);
    let agent_role: Option<String> = match normalize_agent_role(task.agent_role.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            warn!(
                target: "crabmate",
                "定时任务跳过 id={} agent_role 非法：{}",
                task.id,
                e
            );
            return;
        }
    };
    let conversation_id = if task.new_conversation {
        state.next_conversation_id()
    } else {
        match task.conversation_id.as_deref() {
            Some(s) => s.to_string(),
            None => {
                warn!(
                    target: "crabmate",
                    "定时任务跳过 id={}：缺少 conversation_id 且未设 new_conversation",
                    task.id
                );
                return;
            }
        }
    };
    let prepared = match prepare_json_chat_enqueue(
        &state,
        task.message.as_str(),
        None,
        // 定时任务不做计划确认（无客户端可确认）。
        None,
        &[],
        agent_role.clone(),
        None,
        // 定时任务不带 `permission_level`：沿用会话持久意图（从未指定则按配置默认）。
        None,
        conversation_id.clone(),
    )
    .await
    {
        Ok(p) => p,
        Err((status, body)) => {
            warn!(
                target: "crabmate",
                "定时任务 id={} 准备入队失败 http={} code={} msg={}",
                task.id,
                status,
                body.0.code,
                body.0.message
            );
            return;
        }
    };
    let job_id = state.chat.chat_queue.next_job_id();
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    info!(
        target: "crabmate",
        "定时任务入队 id={} job_id={} conversation_id={} user_preview={}",
        task.id,
        job_id,
        prepared.conversation_id,
        crate::redact::preview_chars(
            &prepared.msg_for_log,
            crate::redact::MESSAGE_LOG_PREVIEW_CHARS
        )
    );
    if let Err(e) = state
        .chat
        .chat_queue
        .try_submit_json(chat_job_queue::JsonSubmitParams {
            envelope: chat_job_queue::WebChatJobEnvelope {
                job_id,
                queue_deps: state.chat.chat_queue_job_deps.clone(),
                app: state.chat_job_app_facet(),
                conversation_id: prepared.conversation_id,
                messages: prepared.turn_seed.messages,
                expected_revision: prepared.turn_seed.expected_revision,
                request_agent_role: agent_role,
                persisted_active_agent_role: prepared.turn_seed.persisted_active_agent_role,
                request_session_mode: None,
                persisted_active_session_mode: prepared.turn_seed.persisted_active_session_mode,
                request_permission_level: None,
                persisted_active_permission_level: prepared
                    .turn_seed
                    .persisted_active_permission_level,
                work_dir: prepared.work_dir,
                workspace_is_set: prepared.workspace_is_set,
                temperature_override: None,
                seed_override: LlmSeedOverride::FromConfig,
                client_sse_protocol: None,
                llm_override: None,
                executor_llm_override: None,
                readonly_tool_ttl_cache_secs: None,
                request_audit: crate::WebRequestAudit::scheduled_placeholder(),
                request_id: None,
                github_token: None,
            },
            reply_tx,
        })
    {
        warn!(
            target: "crabmate",
            "定时任务 id={} 队列已满（max_pending={}）",
            task.id,
            e.max_pending
        );
        return;
    }
    tokio::spawn(async move {
        let outcome = reply_rx.await;
        match outcome {
            Ok(Ok(_msgs)) => {
                info!(
                    target: "crabmate",
                    "定时任务完成 id={} job_id={}",
                    task.id,
                    job_id,
                );
            }
            Ok(Err(chat_job_queue::ChatJsonJobFailure::ConversationConflict)) => {
                warn!(
                    target: "crabmate",
                    "定时任务失败 id={} job_id={} conversation revision 冲突",
                    task.id,
                    job_id
                );
            }
            Ok(Err(chat_job_queue::ChatJsonJobFailure::Agent(e))) => {
                warn!(
                    target: "crabmate",
                    "定时任务 Agent 失败 id={} job_id={} {}",
                    task.id,
                    job_id,
                    e.diag_log_kv()
                );
            }
            Err(_) => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, s)
            .single()
            .expect("测试时间必须唯一")
    }

    #[test]
    fn parse_schedule_cron_accepts_six_field_utc_expression() {
        let cron = parse_schedule_cron("0 0 9 * * *").expect("六段秒级表达式应解析成功");
        assert_eq!(
            next_occurrence_after(&cron, utc(2026, 1, 1, 8, 0, 0)),
            Some(utc(2026, 1, 1, 9, 0, 0)),
            "每天 UTC 09:00 的下一次触发应为当天 09:00"
        );
    }

    #[test]
    fn parse_schedule_cron_rejects_five_field_expression() {
        // 秒字段必填（与旧 `tokio-cron-scheduler` 的 `Seconds::Required` 一致）；
        // 放宽成五段会静默改掉既有配置串的含义。
        assert!(parse_schedule_cron("0 9 * * *").is_err());
        assert!(parse_schedule_cron("不是 cron").is_err());
    }

    #[test]
    fn next_occurrence_is_strictly_after_now() {
        let cron = parse_schedule_cron("0 * * * * *").expect("每分钟第 0 秒");
        let base = utc(2026, 1, 1, 8, 0, 0);
        assert_eq!(
            next_occurrence_after(&cron, base),
            Some(utc(2026, 1, 1, 8, 1, 0)),
            "inclusive=false：恰好落在触发点上时取下一次"
        );
    }

    #[tokio::test]
    async fn sleep_until_utc_waits_for_future_target() {
        let target = Utc::now() + chrono::Duration::milliseconds(80);
        // 5s 上限只为防挂死；正常应在 ~80ms 后返回。
        tokio::time::timeout(Duration::from_secs(5), sleep_until_utc(target))
            .await
            .expect("睡到目标时刻应返回");
        assert!(
            Utc::now() >= target,
            "不得早于目标时刻返回（否则同一秒可能重复触发）"
        );
    }

    #[tokio::test]
    async fn sleep_until_utc_returns_immediately_for_past_target() {
        // 时钟回拨 / 调度迟到：目标时刻已过必须立刻返回，不能白等到下个切片。
        let past = Utc::now() - chrono::Duration::seconds(30);
        tokio::time::timeout(Duration::from_millis(200), sleep_until_utc(past))
            .await
            .expect("目标时刻已过应立即返回");
    }
}
