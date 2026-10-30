use std::{collections::HashMap, hash::Hash, sync::Mutex, time::{Duration, Instant}};

/// 仅进程内的单调时钟 TTL 缓存，不存 query、cookie 或用户标识。
pub struct Cache<K, V> {
    ttl: Duration,
    entries: Mutex<HashMap<K, (Instant, V)>>,
}

impl<K: Eq + Hash, V: Clone> Cache<K, V> {
    pub fn new(ttl: Duration) -> Self {
        Self { ttl, entries: Mutex::new(HashMap::new()) }
    }

    pub fn get(&self, key: &K) -> Option<V> {
        self.get_at(key, Instant::now())
    }

    fn get_at(&self, key: &K, now: Instant) -> Option<V> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, (expires, _)| *expires > now);
        entries.get(key).map(|(_, value)| value.clone())
    }

    pub fn insert(&self, key: K, value: V) {
        self.insert_at(key, value, Instant::now());
    }

    fn insert_at(&self, key: K, value: V, now: Instant) {
        if self.ttl.is_zero() { return; }
        let Some(expires) = now.checked_add(self.ttl) else { return; };
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, (expires, _)| *expires > now);
        entries.insert(key, (expires, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_expires_without_wall_clock_sleep() {
        let cache = Cache::new(Duration::from_secs(10));
        let now = Instant::now();
        cache.insert_at("key", 7, now);
        assert_eq!(cache.get_at(&"key", now + Duration::from_secs(9)), Some(7));
        assert_eq!(cache.get_at(&"key", now + Duration::from_secs(10)), None);
    }

    #[test]
    fn zero_ttl_disables_storage() {
        let cache = Cache::new(Duration::ZERO);
        cache.insert("key", 7);
        assert_eq!(cache.get(&"key"), None);
    }
}
