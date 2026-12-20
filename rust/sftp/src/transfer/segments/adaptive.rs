//! Per-attempt feedback. A sample observes acknowledged payload bytes only.
//! Connection establishment is overlapped with work and excluded from samples.
use super::*;
use crate::browser::{BrowserSession, SiteIdentity};
use std::sync::{Mutex, Weak};
use tokio::time::Instant;

static BUSY: Mutex<Vec<Weak<SiteIdentity>>> = Mutex::new(Vec::new());

pub(crate) fn register(site: &SiteIdentity) -> Arc<SiteIdentity> {
    let id = Arc::new(site.clone());
    let mut jobs = BUSY.lock().unwrap();
    jobs.retain(|entry| entry.strong_count() > 0);
    jobs.push(Arc::downgrade(&id));
    id
}
pub(super) fn contested(site: &SiteIdentity) -> bool {
    BUSY.lock()
        .unwrap()
        .iter()
        .filter_map(Weak::upgrade)
        .filter(|s| s.as_ref() == site)
        .take(2)
        .count()
        > 1
}

pub(super) fn bypass(
    control: &TransferControl,
    session: &BrowserSession,
    options: ParallelOptions,
) -> bool {
    if !options.automatic {
        return false;
    }
    let reason = if session.fast_channel() {
        "Low channel latency"
    } else if contested(session.identity()) {
        "Sharing site with another transfer"
    } else if control
        .throttle
        .as_ref()
        .is_some_and(|t| (1..=8 * MIB).contains(&t.rate()))
    {
        "Speed limit"
    } else {
        return false;
    };
    control.connections(1, reason);
    true
}

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Hold,
    Add,
    Remove(&'static str),
}

pub(super) struct Feedback {
    since: Instant,
    bytes: u64,
    history: [f64; 9],
    previous: f64,
    warming: bool,
    good: u8,
    bad: u8,
    setup: f64,
    until: Instant,
    interval: Duration,
}
impl Feedback {
    pub fn new(interval: Duration) -> Self {
        let now = Instant::now();
        Self {
            since: now,
            bytes: 0,
            history: [0.; 9],
            previous: 0.,
            warming: false,
            good: 0,
            bad: 0,
            setup: 0.65,
            until: now,
            interval,
        }
    }
    pub fn reset(&mut self, bytes: u64) {
        self.bytes = bytes;
        self.since = Instant::now();
        self.good = 0;
        self.previous = 0.;
        self.warming = false;
        self.bad = 0;
    }
    pub fn joined(&mut self, bytes: u64, cost: Duration) {
        self.reset(bytes);
        self.warming = true;
        self.setup = cost.as_secs_f64().max(0.1);
        self.until = self.since + self.interval;
    }
    pub fn backoff(&mut self, bytes: u64) {
        self.reset(bytes);
        self.until = self.since + Duration::from_secs(15);
    }
    pub fn observe(
        &mut self,
        bytes: u64,
        size: u64,
        count: usize,
        cap: usize,
        limit: u64,
        busy: bool,
    ) -> Action {
        if count > cap {
            return Action::Remove("Connection cap reduced");
        }
        if busy && count > 1 {
            return Action::Remove("Sharing site with another transfer");
        }
        // The first completed range after joining still includes requests
        // from the previous pool and the new transport's initial window.
        if self.warming {
            self.reset(bytes);
            return Action::Hold;
        }
        let elapsed = self.since.elapsed();
        if elapsed < self.interval {
            return Action::Hold;
        }
        let rate = bytes.saturating_sub(self.bytes) as f64 / elapsed.as_secs_f64();
        self.bytes = bytes;
        self.since = Instant::now();
        if limit > 0 && rate >= 0.9 * limit as f64 {
            self.good = 0;
            return if count > 1 {
                Action::Remove("Near speed limit")
            } else {
                Action::Hold
            };
        }
        let reference = self.history[count - 1];
        let previous = std::mem::replace(&mut self.previous, rate);
        if reference > 0. && count > 1 {
            if rate < reference * 1.10 {
                self.good = 0;
                self.bad = self.bad.saturating_add(1);
                return if self.bad >= 2 {
                    Action::Remove("No sustained gain")
                } else {
                    Action::Hold
                };
            }
            self.bad = 0;
            self.good = self.good.saturating_add(1);
            if self.good < 2 {
                return Action::Hold;
            }
        }
        // Ideal time saved by one additional worker must cover setup cost.
        if busy
            || count >= cap
            || self.since < self.until
            || rate == 0.
            || size.saturating_sub(bytes) as f64 / rate < self.setup * (count + 1) as f64
        {
            return Action::Hold;
        }
        self.history[count] = if previous > 0. {
            (previous + rate) / 2.
        } else {
            rate
        };
        Action::Add
    }
}

pub(super) struct Plan<'a> {
    pub path: &'a RemotePath,
    pub session: &'a BrowserSession,
    pub options: ParallelOptions,
    pub upload: Option<(&'a SftpSession, Uuid, watch::Sender<bool>)>,
}

impl Plan<'_> {
    pub fn cap(&self, control: &TransferControl) -> usize {
        self.options
            .workers
            .min(self.options.site_limit)
            .min(
                control
                    .worker_cap
                    .load(std::sync::atomic::Ordering::Relaxed),
            )
            .clamp(1, 8)
    }
    pub async fn add(&self, identity: SourceIdentity) -> Result<Option<Worker>> {
        let Some((raw, helper)) = connect(self.session, self.options, 1).await? else {
            return Ok(None);
        };
        if let Some((sftp, marker, stop)) = &self.upload {
            return uploads::join_writer(
                sftp,
                self.path,
                self.session,
                (raw, helper),
                marker,
                stop.clone(),
            )
            .await;
        }
        match Worker::open(raw, helper, self.path, identity, false).await {
            Err(e) if e.is::<SftpError>() => Ok(None),
            other => other.map(Some),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;
    const SECOND: Duration = Duration::from_secs(1);

    #[tokio::test(start_paused = true)]
    async fn two_samples_confirm_gain_and_two_slow_intervals_release_a_worker() {
        let mut f = Feedback::new(SECOND);
        advance(SECOND).await;
        assert_eq!(f.observe(10, 1000, 1, 4, 0, false), Action::Add);
        advance(SECOND * 3).await;
        f.joined(40, SECOND * 3);
        assert_eq!(f.observe(40, 1000, 2, 4, 0, false), Action::Hold);
        advance(SECOND).await;
        assert_eq!(f.observe(52, 1000, 2, 4, 0, false), Action::Hold);
        advance(SECOND).await;
        assert_eq!(f.observe(64, 1000, 2, 4, 0, false), Action::Add);
        f.joined(64, SECOND);
        assert_eq!(f.observe(64, 1000, 3, 4, 0, false), Action::Hold);
        advance(SECOND).await;
        assert_eq!(f.observe(75, 1000, 3, 4, 0, false), Action::Hold);
        advance(SECOND).await;
        assert_eq!(
            f.observe(86, 1000, 3, 4, 0, false),
            Action::Remove("No sustained gain")
        );
        f.backoff(86);
        advance(SECOND * 10).await;
        assert_eq!(f.observe(206, 1000, 2, 4, 0, false), Action::Hold);
        advance(SECOND * 6).await;
        assert_eq!(f.observe(278, 1000, 2, 4, 0, false), Action::Add);
    }

    #[tokio::test(start_paused = true)]
    async fn restored_ranges_do_not_inflate_the_initial_rate() {
        let mut f = Feedback::new(SECOND);
        f.reset(900);
        advance(SECOND).await;
        assert_eq!(f.observe(910, 1000, 1, 4, 0, false), Action::Add);
        assert_eq!(f.history[1], 10.);
    }

    #[tokio::test(start_paused = true)]
    async fn limits_competition_and_pause_override_growth() {
        let mut f = Feedback::new(SECOND);
        advance(SECOND).await;
        assert_eq!(f.observe(10, 1000, 1, 4, 10, false), Action::Hold);
        advance(SECOND).await;
        assert_eq!(
            f.observe(20, 1000, 2, 4, 11, false),
            Action::Remove("Near speed limit")
        );
        for cap in [1, 3, 1, 2, 1] {
            let action = f.observe(20, 1000, 2, cap, 0, false);
            assert_eq!(action == Action::Remove("Connection cap reduced"), cap == 1);
        }
        assert_eq!(
            f.observe(20, 1000, 2, 4, 0, true),
            Action::Remove("Sharing site with another transfer")
        );
        advance(SECOND * 60).await;
        f.reset(20);
        assert_eq!(f.observe(20, 1000, 1, 4, 0, false), Action::Hold);
        advance(SECOND).await;
        assert_eq!(f.observe(30, 32, 1, 4, 0, false), Action::Hold);
        advance(SECOND).await;
        assert_eq!(f.observe(40, 1000, 1, 4, 0, true), Action::Hold);
    }
}
