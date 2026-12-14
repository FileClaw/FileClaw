//! Speed limits shared by every transfer in one direction, as a token bucket.
//!
//! The bucket fills at the configured rate and holds at most `burst` seconds of it, so a
//! transfer that was idle may briefly go faster than the limit before settling at it.
//! Transfers ask for a grant before each read and read no more than they were granted,
//! so the limit is exact over time. Changing the limit applies to running transfers.

use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use tokio::sync::Notify;

#[derive(Default)]
pub struct Throttle {
    bucket: Mutex<Bucket>,
    changed: Notify,
}

#[derive(Default)]
struct Bucket {
    /// Bytes per second. Zero turns the limit off.
    rate: u64,
    capacity: f64,
    tokens: f64,
    updated: Option<Instant>,
}

impl Bucket {
    fn refill(&mut self, now: Instant) {
        if let Some(updated) = self.updated {
            let elapsed = now.saturating_duration_since(updated).as_secs_f64();
            self.tokens = (self.tokens + elapsed * self.rate as f64).min(self.capacity);
        }
        self.updated = Some(now);
    }
}

impl Throttle {
    /// Sets the limit in bytes per second, or turns it off with 0. `burst` is how many
    /// seconds of transfer an idle bucket can save up.
    pub fn set(&self, rate: u64, burst: Duration) {
        let mut bucket = self.bucket.lock().expect("throttle lock poisoned");
        let now = Instant::now();
        bucket.refill(now);
        let capacity = (rate as f64 * burst.as_secs_f64()).max(1.0);
        if bucket.rate == 0 && rate != 0 {
            // A new limit starts with a full bucket, as an idle one would.
            bucket.tokens = capacity;
        }
        bucket.rate = rate;
        bucket.capacity = capacity;
        bucket.tokens = bucket.tokens.min(capacity);
        drop(bucket);
        self.changed.notify_waiters();
    }

    pub fn rate(&self) -> u64 {
        self.bucket.lock().expect("throttle lock poisoned").rate
    }

    /// Waits until some of `wanted` bytes may be transferred and returns how many, at least
    /// one. Waits stay short (about a twentieth of a second at most), so pausing and
    /// cancelling remain prompt.
    pub async fn grant(&self, wanted: usize) -> usize {
        if wanted == 0 {
            return 0;
        }
        loop {
            let wait = {
                let mut bucket = self.bucket.lock().expect("throttle lock poisoned");
                if bucket.rate == 0 {
                    return wanted;
                }
                bucket.refill(Instant::now());
                // Avoid many tiny reads: wait for a reasonable share before granting.
                let minimum = (bucket.rate / 20).clamp(1, 32 * 1024).min(wanted as u64) as f64;
                let minimum = minimum.min(bucket.capacity);
                if bucket.tokens >= minimum {
                    let granted = bucket.tokens.min(wanted as f64).floor().max(1.0);
                    bucket.tokens -= granted;
                    return granted as usize;
                }
                Duration::from_secs_f64((minimum - bucket.tokens) / bucket.rate as f64)
            };
            let changed = self.changed.notified();
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = changed => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn unlimited_grants_everything() {
        let throttle = Throttle::default();
        assert_eq!(throttle.grant(65536).await, 65536);
        assert_eq!(throttle.grant(0).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn holds_the_rate_after_the_burst() {
        let throttle = Throttle::default();
        throttle.set(100_000, Duration::from_secs(1));
        let start = tokio::time::Instant::now();
        let mut total = 0;
        while total < 500_000 {
            total += throttle.grant(65536).await;
        }
        // One second of burst, then 400 000 bytes at 100 000 bytes per second.
        let elapsed = start.elapsed().as_secs_f64();
        assert!((3.9..4.2).contains(&elapsed), "took {elapsed} s");
    }

    #[tokio::test(start_paused = true)]
    async fn shares_one_limit_between_transfers() {
        let throttle = Arc::new(Throttle::default());
        throttle.set(50_000, Duration::from_secs(1));
        let start = tokio::time::Instant::now();
        let tasks = (0..4).map(|_| {
            let throttle = throttle.clone();
            tokio::spawn(async move {
                let mut total = 0;
                while total < 50_000 {
                    total += throttle.grant(8192).await;
                }
                total
            })
        });
        let mut sum = 0;
        for task in tasks {
            sum += task.await.unwrap();
        }
        assert!(sum >= 200_000);
        // About 50 000 bytes of burst, then the remaining ~150 000 bytes at 50 000 per second.
        let elapsed = start.elapsed().as_secs_f64();
        assert!((2.8..3.4).contains(&elapsed), "took {elapsed} s");
    }

    #[tokio::test(start_paused = true)]
    async fn lifting_the_limit_wakes_waiters() {
        let throttle = Arc::new(Throttle::default());
        throttle.set(10, Duration::from_secs(1));
        assert_eq!(throttle.grant(10).await, 10);
        let waiting = tokio::spawn({
            let throttle = throttle.clone();
            async move { throttle.grant(1_000_000).await }
        });
        tokio::task::yield_now().await;
        throttle.set(0, Duration::from_secs(1));
        assert_eq!(waiting.await.unwrap(), 1_000_000);
    }
}
