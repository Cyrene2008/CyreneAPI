use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::{Duration, Instant}};

use crate::{config::RateLimitConfig, error::ApiError};

struct Bucket {
    tokens: f64,
    last_seen: Instant,
}

pub struct RateLimiter {
    enabled: bool,
    capacity: u32,
    buckets: Mutex<HashMap<IpAddr, Bucket>>,
}

impl RateLimiter {
    pub fn new(config: &RateLimitConfig) -> Self {
        Self { enabled: config.enabled, capacity: config.per_minute.max(1), buckets: Mutex::new(HashMap::new()) }
    }

    pub fn check(&self, ip: IpAddr) -> Result<(), ApiError> {
        self.check_at(ip, Instant::now())
    }

    fn check_at(&self, ip: IpAddr, now: Instant) -> Result<(), ApiError> {
        if !self.enabled { return Ok(()); }
        let capacity = f64::from(self.capacity);
        let per_second = capacity / 60.0;
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        // 清理空闲 IP，地址只留在内存；不信任客户端的 X-Forwarded-For。
        buckets.retain(|_, bucket| now.saturating_duration_since(bucket.last_seen) < Duration::from_secs(120));
        let bucket = buckets.entry(ip).or_insert(Bucket { tokens: capacity, last_seen: now });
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

    #[test]
    fn replenishes_and_isolates_ips() {
        let limiter = RateLimiter::new(&RateLimitConfig { per_minute: 2, enabled: true });
        let a: IpAddr = "127.0.0.1".parse().unwrap();
        let b: IpAddr = "127.0.0.2".parse().unwrap();
        let now = Instant::now();
        assert!(limiter.check_at(a, now).is_ok());
        assert!(limiter.check_at(a, now).is_ok());
        assert!(matches!(limiter.check_at(a, now), Err(ApiError::RateLimited { retry_after: 30 })));
        assert!(limiter.check_at(b, now).is_ok());
        assert!(limiter.check_at(a, now + Duration::from_secs(30)).is_ok());
    }
}
