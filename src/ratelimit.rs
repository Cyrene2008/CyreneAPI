use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::{Duration, Instant}};

use crate::{config::RateLimitConfig, error::ApiError};

struct Bucket {
    tokens: f64,
    last_seen: Instant,
}

struct BucketTable {
    entries: HashMap<(IpAddr, String), Bucket>,
    last_sweep: Instant,
}

/// 按「客户端 IP + 模块」分桶的令牌桶限流器。
///
/// - 每个模块各自一份桶，`quote` 打满不影响 `time`；
/// - 限额来自 `ratelimit.per_module`，未列出的模块落到 `default`，再退到 `per_minute`；
/// - 额度为 0 的模块（如 `health`）完全不计数、不建桶。
pub struct RateLimiter {
    config: RateLimitConfig,
    buckets: Mutex<BucketTable>,
}

impl RateLimiter {
    pub fn new(config: &RateLimitConfig) -> Self {
        Self {
            config: config.clone(),
            buckets: Mutex::new(BucketTable { entries: HashMap::new(), last_sweep: Instant::now() }),
        }
    }

    /// 该模块每 IP 每分钟的额度；0 表示不计入限流。
    pub fn limit_for(&self, module: &str) -> u32 {
        self.config.limit_for(module)
    }

    pub fn check(&self, ip: IpAddr, module: &str) -> Result<(), ApiError> {
        self.check_at(ip, module, Instant::now())
    }

    fn check_at(&self, ip: IpAddr, module: &str, now: Instant) -> Result<(), ApiError> {
        let capacity = self.limit_for(module);
        if capacity == 0 { return Ok(()); }
        let capacity = f64::from(capacity);
        let per_second = capacity / 60.0;
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        // 由请求触发、每分钟最多清理一次，避免每次取令牌都持锁遍历所有来源。
        if now.saturating_duration_since(buckets.last_sweep) >= Duration::from_secs(60) {
            buckets.entries.retain(|_, bucket| now.saturating_duration_since(bucket.last_seen) < Duration::from_secs(120));
            buckets.last_sweep = now;
        }
        let bucket = buckets.entries.entry((ip, module.to_owned())).or_insert(Bucket { tokens: capacity, last_seen: now });
        // 时间戳取在锁外；并发请求拿锁的顺序可能与到达顺序不同。
        let now = now.max(bucket.last_seen);
        bucket.tokens = (bucket.tokens + now.saturating_duration_since(bucket.last_seen).as_secs_f64() * per_second).min(capacity);
        bucket.last_seen = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            let retry_after = ((1.0 - bucket.tokens) / per_second).ceil().max(1.0) as u64;
            Err(ApiError::RateLimited { retry_after })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(per_minute: u32, per_module: &[(&str, u32)]) -> RateLimitConfig {
        RateLimitConfig {
            enabled: true,
            per_minute,
            per_module: per_module.iter().map(|(key, value)| ((*key).to_string(), *value)).collect(),
        }
    }

    fn ip(address: &str) -> IpAddr {
        address.parse().unwrap()
    }

    #[test]
    fn replenishes_and_isolates_ips() {
        let limiter = RateLimiter::new(&config(2, &[]));
        let a = ip("127.0.0.1");
        let b = ip("127.0.0.2");
        let now = Instant::now();
        assert!(limiter.check_at(a, "time", now).is_ok());
        assert!(limiter.check_at(a, "time", now).is_ok());
        assert!(matches!(limiter.check_at(a, "time", now), Err(ApiError::RateLimited { retry_after: 30 })));
        assert!(limiter.check_at(b, "time", now).is_ok());
        assert!(limiter.check_at(a, "time", now + Duration::from_secs(30)).is_ok());
    }

    #[test]
    fn each_module_has_its_own_bucket() {
        let limiter = RateLimiter::new(&config(5, &[("quote", 1), ("time", 3)]));
        let client = ip("198.51.100.1");
        let now = Instant::now();
        assert!(limiter.check_at(client, "quote", now).is_ok());
        assert!(limiter.check_at(client, "quote", now).is_err(), "quote 额度为 1");
        // quote 打满不影响 time。
        for _ in 0..3 {
            assert!(limiter.check_at(client, "time", now).is_ok(), "time 应是独立桶");
        }
        assert!(limiter.check_at(client, "time", now).is_err(), "time 自己的 3 次已用完");
    }

    #[test]
    fn idle_buckets_expire_but_active_clients_keep_their_quota() {
        let limiter = RateLimiter::new(&config(2, &[]));
        let now = Instant::now();
        let idle = ip("192.0.2.1");
        let active = ip("192.0.2.2");
        assert!(limiter.check_at(idle, "calendar", now).is_ok());
        let later = now + Duration::from_secs(119);
        assert!(limiter.check_at(active, "calendar", later).is_ok());
        assert!(limiter.check_at(active, "calendar", later).is_ok());
        // 另一请求晚拿到锁，不能倒拨补充令牌的时钟。
        assert!(limiter.check_at(active, "calendar", now).is_err());
        assert!(limiter.check_at(active, "calendar", later).is_err());
        assert!(limiter.check_at(active, "calendar", later + Duration::from_secs(60)).is_ok());
        let table = limiter.buckets.lock().unwrap();
        assert_eq!(table.entries.len(), 1);
        assert!(table.entries.contains_key(&(active, "calendar".to_owned())));
    }

    #[test]
    fn zero_quota_module_is_not_limited() {
        let limiter = RateLimiter::new(&config(1, &[("health", 0)]));
        let client = ip("198.51.100.2");
        let now = Instant::now();
        for _ in 0..100 {
            assert!(limiter.check_at(client, "health", now).is_ok(), "health 额度 0 = 不计入限流");
        }
    }

    #[test]
    fn unlisted_module_falls_back_to_default_then_per_minute() {
        let limiter = RateLimiter::new(&config(7, &[("default", 2)]));
        assert_eq!(limiter.limit_for("openapi"), 2, "未列出模块落到 per_module.default");
        let limiter = RateLimiter::new(&config(7, &[]));
        assert_eq!(limiter.limit_for("openapi"), 7, "没有 per_module 时用 per_minute 兜底");
        let limiter = RateLimiter::new(&RateLimitConfig { enabled: false, per_minute: 7, per_module: HashMap::new() });
        assert_eq!(limiter.limit_for("quote"), 0, "总开关关闭时全部不限");
    }
}
