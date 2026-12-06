//! `/chat`、`/chat/stream` 进程内限流（令牌桶）。
//!
//! 计数身份由配置 `web_chat_rate_limit_key` 决定：客户端 IP（默认）或调用方
//! Bearer / X-API-Key 指纹。限流只为阻止单个客户端持续打满队列，**不是**配额系统：
//! 状态仅在本进程内存中，重启清零，多副本各自独立（跨进程配额见 `docs/待办清单.md`）。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 空闲桶保留时长：超过后在下一次清理时丢弃，避免被大量客户端 IP 撑爆内存。
const IDLE_BUCKET_TTL: Duration = Duration::from_secs(600);

/// 清理节流间隔：桶数达到 [`PRUNE_MIN_ENTRIES`] 后最多每 60 秒做一次 O(n) `retain`，
/// 避免大量不同身份时每个请求都在全局锁内全量扫描。
const PRUNE_INTERVAL: Duration = Duration::from_secs(60);

/// 达到该桶数量后才启用空闲清理（小表无需扫描）。
const PRUNE_MIN_ENTRIES: usize = 1024;

/// 硬上限：插入新身份前若已达上限，淘汰最久未使用的桶。
const MAX_BUCKETS: usize = 4096;

/// 单次限流判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RateLimitDecision {
    Allow,
    /// `retry_after_secs` 为恢复到至少 1 个令牌所需的秒数（至少 1）。
    Reject {
        retry_after_secs: u64,
    },
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    last_refill: Instant,
    last_seen: Instant,
}

struct Inner {
    buckets: HashMap<String, Bucket>,
    last_prune: Instant,
}

/// 进程内令牌桶表（按身份键隔离）。
pub(crate) struct ChatRateLimiter {
    inner: Mutex<Inner>,
}

impl Default for ChatRateLimiter {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                buckets: HashMap::new(),
                last_prune: Instant::now(),
            }),
        }
    }
}

impl ChatRateLimiter {
    /// `per_minute == 0` 表示关闭，直接放行。
    ///
    /// `burst == 0` 时按 `per_minute` 处理；桶容量即允许的瞬时突发。
    pub(crate) fn check(&self, key: &str, per_minute: u32, burst: u32) -> RateLimitDecision {
        self.check_at(key, per_minute, burst, Instant::now())
    }

    /// 可注入时钟的纯逻辑，便于单测（不 sleep）。
    fn check_at(&self, key: &str, per_minute: u32, burst: u32, now: Instant) -> RateLimitDecision {
        if per_minute == 0 {
            return RateLimitDecision::Allow;
        }
        let burst = if burst == 0 { per_minute } else { burst };
        let refill_per_sec = f64::from(per_minute) / 60.0;
        let capacity = f64::from(burst);

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_if_needed(&mut inner, now, key);

        let bucket = inner.buckets.entry(key.to_string()).or_insert(Bucket {
            tokens: capacity,
            last_refill: now,
            last_seen: now,
        });
        let elapsed = now.saturating_duration_since(bucket.last_refill);
        if !elapsed.is_zero() {
            bucket.tokens = (bucket.tokens + elapsed.as_secs_f64() * refill_per_sec).min(capacity);
            bucket.last_refill = now;
        }
        bucket.last_seen = now;

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            RateLimitDecision::Allow
        } else {
            let missing = 1.0 - bucket.tokens;
            let secs = (missing / refill_per_sec).ceil().max(1.0) as u64;
            RateLimitDecision::Reject {
                retry_after_secs: secs,
            }
        }
    }
}

/// 空闲清理（节流）与硬上限淘汰。
///
/// 关键不变量：**绝不淘汰本次正在检查的 key**。否则其桶会被删除后以满容量重建，
/// 等于绕过限流；因此仅当当前 key 不在表中（即将插入新身份）时才淘汰最老桶。
fn prune_if_needed(inner: &mut Inner, now: Instant, current_key: &str) {
    if inner.buckets.len() >= PRUNE_MIN_ENTRIES
        && now.saturating_duration_since(inner.last_prune) >= PRUNE_INTERVAL
    {
        inner.last_prune = now;
        inner
            .buckets
            .retain(|_, b| now.saturating_duration_since(b.last_seen) < IDLE_BUCKET_TTL);
    }
    if inner.buckets.len() < MAX_BUCKETS || inner.buckets.contains_key(current_key) {
        return;
    }
    if let Some(oldest) = inner
        .buckets
        .iter()
        .min_by_key(|(_, b)| b.last_seen)
        .map(|(k, _)| k.clone())
    {
        inner.buckets.remove(&oldest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_per_minute_disables_limiter() {
        let limiter = ChatRateLimiter::default();
        for _ in 0..1000 {
            assert_eq!(limiter.check("ip:1", 0, 0), RateLimitDecision::Allow);
        }
    }

    #[test]
    fn burst_then_reject_with_retry_after() {
        let limiter = ChatRateLimiter::default();
        let now = Instant::now();
        assert_eq!(
            limiter.check_at("ip:1", 60, 2, now),
            RateLimitDecision::Allow
        );
        assert_eq!(
            limiter.check_at("ip:1", 60, 2, now),
            RateLimitDecision::Allow
        );
        match limiter.check_at("ip:1", 60, 2, now) {
            RateLimitDecision::Reject { retry_after_secs } => {
                assert!(retry_after_secs >= 1, "Retry-After 至少 1 秒");
            }
            RateLimitDecision::Allow => panic!("第三次请求应被限流"),
        }
    }

    #[test]
    fn burst_zero_defaults_to_per_minute() {
        let limiter = ChatRateLimiter::default();
        for _ in 0..10 {
            assert_eq!(limiter.check("ip:burst0", 10, 0), RateLimitDecision::Allow);
        }
        assert!(matches!(
            limiter.check("ip:burst0", 10, 0),
            RateLimitDecision::Reject { .. }
        ));
    }

    #[test]
    fn refills_over_time() {
        let limiter = ChatRateLimiter::default();
        let t0 = Instant::now();
        assert_eq!(
            limiter.check_at("ip:refill", 60, 1, t0),
            RateLimitDecision::Allow
        );
        assert!(matches!(
            limiter.check_at("ip:refill", 60, 1, t0),
            RateLimitDecision::Reject { .. }
        ));
        // 60 次/分 = 每秒 1 个令牌；推进 1 秒即可恢复一次。
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(
            limiter.check_at("ip:refill", 60, 1, t1),
            RateLimitDecision::Allow
        );
    }

    #[test]
    fn separate_keys_are_isolated() {
        let limiter = ChatRateLimiter::default();
        assert_eq!(limiter.check("ip:a", 60, 1), RateLimitDecision::Allow);
        assert!(matches!(
            limiter.check("ip:a", 60, 1),
            RateLimitDecision::Reject { .. }
        ));
        assert_eq!(limiter.check("ip:b", 60, 1), RateLimitDecision::Allow);
    }
}
