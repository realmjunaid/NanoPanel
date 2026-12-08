use std::collections::HashMap;
use std::sync::Mutex;

use crate::db::now;

/// Sliding-window failure counter keyed by IP or username.
pub struct RateLimiter {
    max: usize,
    window: i64,
    hits: Mutex<HashMap<String, Vec<i64>>>,
}

impl RateLimiter {
    pub fn new(max: usize, window_secs: i64) -> RateLimiter {
        RateLimiter { max, window: window_secs, hits: Mutex::new(HashMap::new()) }
    }

    pub fn is_blocked(&self, key: &str) -> bool {
        let t = now();
        let mut m = self.hits.lock().unwrap();
        if let Some(v) = m.get_mut(key) {
            v.retain(|&x| t - x < self.window);
            v.len() >= self.max
        } else {
            false
        }
    }

    /// Record a failure. Returns true when this failure reached the limit.
    pub fn fail(&self, key: &str) -> bool {
        let t = now();
        let mut m = self.hits.lock().unwrap();
        if m.len() > 10_000 {
            m.retain(|_, v| v.iter().any(|&x| t - x < self.window));
        }
        let v = m.entry(key.to_string()).or_default();
        v.retain(|&x| t - x < self.window);
        v.push(t);
        v.len() == self.max
    }

    pub fn clear(&self, key: &str) {
        self.hits.lock().unwrap().remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blocks_after_max() {
        let r = RateLimiter::new(3, 60);
        assert!(!r.is_blocked("a"));
        r.fail("a");
        r.fail("a");
        assert!(!r.is_blocked("a"));
        assert!(r.fail("a"));
        assert!(r.is_blocked("a"));
        assert!(!r.is_blocked("b"));
        r.clear("a");
        assert!(!r.is_blocked("a"));
    }
}
