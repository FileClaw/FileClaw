use crate::store::{ConflictAction, ConflictHandling, Job, Limits, State};
use anyhow::{Result, ensure};
use fileclaw_sftp::browser::SiteIdentity;
use fileclaw_sftp::error_message;
use fileclaw_sftp::transfer::{DestinationPolicy, FileStamp, TransferIssue, TransferPaths};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};
use uuid::Uuid;
/// How far back the momentary speed looks.
const MOMENTARY_WINDOW: Duration = Duration::from_secs(2);

/// A transfer's speed, both momentary and averaged since it started.
#[derive(Debug)]
pub struct Speed {
    /// Progress samples from the last two seconds, oldest first.
    samples: VecDeque<(Instant, u64)>,
    /// The first sample, and time spent paused since, for the average speed.
    first: (Instant, u64),
    last: Instant,
    paused: bool,
    paused_for: Duration,
    momentary_rate: f64,
    average_rate: f64,
}

impl Speed {
    pub fn new(now: Instant) -> Self {
        Self {
            samples: VecDeque::from([(now, 0)]),
            first: (now, 0),
            last: now,
            paused: false,
            paused_for: Duration::ZERO,
            momentary_rate: 0.0,
            average_rate: 0.0,
        }
    }

    /// Records progress. Returns whether either speed changed.
    pub fn sample(&mut self, now: Instant, bytes: u64, paused: bool) -> bool {
        // Time after a paused sample counts as paused.
        if self.paused {
            self.paused_for += now.saturating_duration_since(self.last);
        }
        self.paused = paused;
        self.last = now;
        let shown = (self.momentary_rate, self.average_rate);
        self.samples.push_back((now, bytes));
        while self.samples.len() > 2
            && self
                .samples
                .get(1)
                .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= MOMENTARY_WINDOW)
        {
            self.samples.pop_front();
        }
        let rate = |from: (Instant, u64), excluded: Duration| {
            let elapsed = now
                .saturating_duration_since(from.0)
                .saturating_sub(excluded)
                .as_secs_f64();
            if elapsed > 0.0 {
                bytes.saturating_sub(from.1) as f64 / elapsed
            } else {
                0.0
            }
        };
        self.momentary_rate = self
            .samples
            .front()
            .map_or(0.0, |oldest| rate(*oldest, Duration::ZERO));
        self.average_rate = rate(self.first, self.paused_for);
        shown != (self.momentary_rate, self.average_rate)
    }

    pub fn rate(&self, momentary: bool) -> f64 {
        if momentary {
            self.momentary_rate
        } else {
            self.average_rate
        }
    }
}

pub fn next_job<'a>(
    jobs: &'a [Job],
    site: &SiteIdentity,
    site_limit: Option<i32>,
    limits: Limits,
    active: &[(&TransferPaths, &SiteIdentity)],
) -> Option<&'a Job> {
    next_eligible(
        jobs,
        site,
        site_limit,
        limits,
        active,
        &HashSet::new(),
        None,
    )
}

/// With an explicit edit selection the caller has confirmed that all ordinary
/// workers are paused. They reserve their paths and IDs, but consume no bandwidth.
pub fn next_eligible<'a>(
    jobs: &'a [Job],
    site: &SiteIdentity,
    site_limit: Option<i32>,
    limits: Limits,
    active: &[(&TransferPaths, &SiteIdentity)],
    active_ids: &HashSet<Uuid>,
    only: Option<&HashSet<Uuid>>,
) -> Option<&'a Job> {
    if only.is_none()
        && (active.len() >= limits.transfers as usize
            || site_limit.is_some_and(|limit| {
                active
                    .iter()
                    .filter(|(_, active_site)| *active_site == site)
                    .count()
                    >= limit as usize
            }))
    {
        return None;
    }
    let uploading = active
        .iter()
        .filter(|(paths, _)| matches!(paths, TransferPaths::Upload { .. }))
        .count();
    let downloading = active.len() - uploading;
    let matching = jobs.iter().filter(|job| {
        if &job.site != site
            || !matches!(job.state, State::Waiting)
            || active_ids.contains(&job.id)
            || only.is_some_and(|ids| !ids.contains(&job.id))
        {
            return false;
        }
        let can_dispatch = only.is_some()
            || match job.paths {
                TransferPaths::Upload { .. } => Limits::allows(limits.uploads, uploading),
                TransferPaths::Download { .. } => Limits::allows(limits.downloads, downloading),
            };
        can_dispatch
            && active.iter().all(|(paths, active_site)| {
                !destinations_overlap(&job.paths, &job.site, paths, active_site)
            })
    });
    // The highest level wins; among equals, the earliest in the queue.
    matching.fold(None, |best: Option<&Job>, job| match best {
        Some(best) if best.priority >= job.priority => Some(best),
        _ => Some(job),
    })
}

fn destinations_overlap(
    left: &TransferPaths,
    left_site: &SiteIdentity,
    right: &TransferPaths,
    right_site: &SiteIdentity,
) -> bool {
    match (left, right) {
        (
            TransferPaths::Download { local: left, .. },
            TransferPaths::Download { local: right, .. },
        ) => left.starts_with(right) || right.starts_with(left),
        (
            TransferPaths::Upload { remote: left, .. },
            TransferPaths::Upload { remote: right, .. },
        ) => {
            left_site.shares_server_with(right_site)
                && (remote_path_contains(left.as_bytes(), right.as_bytes())
                    || remote_path_contains(right.as_bytes(), left.as_bytes()))
        }
        _ => false,
    }
}

fn remote_path_contains(parent: &[u8], path: &[u8]) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(b"/") || parent == b"/")
}

impl Job {
    pub fn retry(&mut self) -> Result<()> {
        ensure!(self.state.restartable(), "This transfer cannot be retried");
        if let State::Interrupted {
            partial: Some(partial),
            ..
        } = &mut self.state
        {
            self.retained_partials.push(std::mem::take(partial));
        }
        self.state = State::Waiting;
        self.resume = None;
        self.conflict.action = self.conflict.retry_action;
        self.policy = DestinationPolicy::KeepExisting;
        Ok(())
    }
    /// Cancel a job that is not running. It may have been waiting to go on.
    pub fn cancel_waiting(&mut self) {
        if matches!(self.state, State::Waiting) {
            let resume = self.resume.take();
            self.retained_partials
                .extend(resume.map(|saved| saved.partial));
            self.state = State::Cancelled;
        }
    }

    pub fn resume_from_checkpoint(&mut self) -> Result<()> {
        let State::Interrupted {
            checkpoint: Some(checkpoint),
            ..
        } = &self.state
        else {
            anyhow::bail!("This transfer has no verified checkpoint");
        };
        self.resume = Some(checkpoint.clone());
        self.conflict.action = ConflictAction::Ask;
        self.state = State::Waiting;
        self.policy = DestinationPolicy::KeepExisting;
        Ok(())
    }
}

pub fn can_requeue(job: &Job) -> bool {
    // View/Edit jobs have no batch and point to temporary editor files.
    job.conflict.batch.is_some()
        && (job.state.restartable()
            || matches!(
                job.state,
                State::Succeeded { .. } | State::Skipped | State::Conflict { .. }
            ))
}

pub fn reset_job(job: &mut Job, batch: Uuid) {
    if let State::Interrupted {
        partial: Some(partial),
        ..
    } = &mut job.state
    {
        job.retained_partials.push(std::mem::take(partial));
    }
    job.state = State::Waiting;
    job.resume = None;
    job.policy = DestinationPolicy::KeepExisting;
    // Never replay a previous overwrite decision when repeating a transfer.
    job.conflict = ConflictHandling::new(batch, ConflictAction::Ask);
}

pub fn remove_inactive(jobs: &mut Vec<Job>, ids: &HashSet<Uuid>) {
    // A worker may have claimed a waiting job since the menu opened.
    let mut affected = HashSet::new();
    jobs.retain(|job| {
        if !ids.contains(&job.id) || matches!(job.state, State::Active(_) | State::Expanded { .. })
        {
            return true;
        }
        affected.extend(job.kind.parent());
        false
    });
    for parent in jobs.iter().filter_map(|job| job.kind.parent()) {
        affected.remove(&parent);
    }
    jobs.retain(|job| !affected.contains(&job.id));
}

pub fn transfer_failure(error: anyhow::Error) -> State {
    match error.downcast_ref() {
        Some(TransferIssue::Cancelled) => State::Cancelled,
        Some(TransferIssue::ConnectionInterrupted | TransferIssue::ResumeRejected) => {
            State::Interrupted {
                reason: Some(error_message(&error)),
                partial: None,
                checkpoint: None,
            }
        }
        Some(TransferIssue::DestinationExists) => State::Conflict {
            replace: true,
            source: FileStamp::default(),
            target: FileStamp::default(),
        },
        Some(TransferIssue::ReplacementUnavailable) => State::Conflict {
            replace: false,
            source: FileStamp::default(),
            target: FileStamp::default(),
        },
        Some(
            TransferIssue::PublicationUncertain { .. }
            | TransferIssue::LocalPublicationUncertain { .. },
        ) => State::Uncertain {
            reason: format!(
                "{} · Check the destination before transferring it again",
                error_message(&error)
            ),
            partial: None,
        },
        _ => State::Failed(error_message(&error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Attempt, JobKind, Priority};
    use fileclaw_sftp::browser::RemotePath;
    use std::path::PathBuf;

    fn test_site(host: &str, fingerprint: &str) -> SiteIdentity {
        serde_json::from_value(serde_json::json!({
            "endpoint": { "host": host, "port": 40222, "user": "fixture" },
            "fingerprint": fingerprint,
        }))
        .unwrap()
    }

    fn upload(remote: &str) -> TransferPaths {
        TransferPaths::Upload {
            local: PathBuf::from("/source"),
            remote: RemotePath::from(remote),
        }
    }

    fn download(local: &str) -> TransferPaths {
        TransferPaths::Download {
            remote: RemotePath::from("/source"),
            local: PathBuf::from(local),
        }
    }

    fn queued(site: &SiteIdentity, paths: TransferPaths, high: bool) -> Job {
        Job {
            id: Uuid::new_v4(),
            site: site.clone(),
            paths,
            size: None,
            priority: if high {
                Priority::High
            } else {
                Priority::Normal
            },
            policy: DestinationPolicy::KeepExisting,
            state: State::Waiting,
            kind: JobKind::File,
            conflict: ConflictHandling::default(),
            retained_partials: Vec::new(),
            resume: None,
        }
    }

    #[test]
    fn removal_preserves_active_jobs_and_their_folder_until_the_last_member_is_removed() {
        let site = test_site("host", "a");
        let mut folder = queued(&site, download("/folder"), false);
        folder.kind = JobKind::Folder;
        folder.state = State::Expanded { skipped: 0 };
        let mut member = queued(&site, download("/folder/file"), false);
        member.kind = JobKind::Member {
            folder: folder.id,
            root: folder.paths.clone(),
            directory: false,
        };
        member.state = State::Active(Attempt::default());
        let waiting = queued(&site, download("/waiting"), false);
        let ids = HashSet::from([folder.id, member.id, waiting.id]);
        let mut jobs = vec![folder, member, waiting];
        remove_inactive(&mut jobs, &ids);
        assert_eq!(jobs.len(), 2);
        jobs[1].state = State::Cancelled;
        remove_inactive(&mut jobs, &ids);
        assert!(jobs.is_empty());
    }

    #[test]
    fn paused_workers_reserve_destinations_but_allow_an_explicit_edit() {
        let site = test_site("host", "a");
        let jobs = [
            queued(&site, download("/locked"), true),
            queued(&site, download("/other"), true),
            queued(&site, download("/edit"), false),
        ];
        let ids = HashSet::from([jobs[0].id, jobs[2].id]);
        let paused = download("/locked");
        let active = [(&paused, &site)];
        let next = next_eligible(
            &jobs,
            &site,
            Some(1),
            Limits::default(),
            &active,
            &HashSet::new(),
            Some(&ids),
        );
        assert_eq!(next.unwrap().id, jobs[2].id);
        assert!(next_job(&jobs, &site, Some(1), Limits::default(), &active).is_none());
    }

    #[test]
    fn renamed_attempt_is_ineligible_until_previous_worker_retires() {
        let site = test_site("host", "a");
        let jobs = [
            queued(&site, download("/new"), true),
            queued(&site, download("/other"), false),
        ];
        let active = download("/old");
        let next = next_eligible(
            &jobs,
            &site,
            None,
            Limits {
                transfers: 3,
                downloads: 0,
                ..Default::default()
            },
            &[(&active, &site)],
            &HashSet::from([jobs[0].id]),
            None,
        );
        assert_eq!(next.unwrap().id, jobs[1].id);
    }

    #[test]
    fn retry_forgets_previous_overwrite() {
        let mut job = queued(&test_site("host", "a"), download("/file"), false);
        job.state = State::Failed("offline".into());
        job.conflict.action = ConflictAction::Overwrite;
        job.retry().unwrap();
        assert_eq!(job.conflict.action, ConflictAction::Ask);
        job.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::OverwriteIfNewer);
        job.state = State::Failed("offline".into());
        job.retry().unwrap();
        assert_eq!(job.conflict.action, ConflictAction::OverwriteIfNewer);
    }

    #[test]
    fn a_raised_transfer_takes_the_next_free_slot() {
        let site = test_site("host", "a");
        let mut jobs: Vec<_> = (1..=5)
            .map(|index| queued(&site, download(&format!("/file{index}")), false))
            .collect();
        let limits = Limits {
            transfers: 2,
            uploads: 0,
            downloads: 0,
        };
        // Two run, and the last of the three waiting is raised to high priority.
        jobs[0].state = State::Active(Attempt::default());
        jobs[1].state = State::Active(Attempt::default());
        jobs[4].priority = Priority::Highest;
        let (first, second) = (jobs[0].paths.clone(), jobs[1].paths.clone());
        let running = [(&first, &site), (&second, &site)];
        assert!(next_job(&jobs, &site, None, limits, &running).is_none());
        // One finishes: the raised transfer goes before the earlier normal ones.
        let running = [(&second, &site)];
        let next = next_job(&jobs, &site, None, limits, &running).unwrap();
        assert_eq!(next.id, jobs[4].id);
        // Without it, queue order decides.
        jobs[4].priority = Priority::Normal;
        let next = next_job(&jobs, &site, None, limits, &running).unwrap();
        assert_eq!(next.id, jobs[2].id);
        // Higher levels go first, and lower ones after the normal ones.
        jobs[2].priority = Priority::Lowest;
        jobs[3].priority = Priority::Low;
        let next = next_job(&jobs, &site, None, limits, &running).unwrap();
        assert_eq!(next.id, jobs[4].id);
        jobs[4].priority = Priority::Lowest;
        let next = next_job(&jobs, &site, None, limits, &running).unwrap();
        assert_eq!(next.id, jobs[3].id);
    }

    #[test]
    fn applies_global_and_direction_limits_before_priority() {
        let site = test_site("host", "a");
        let jobs = [
            queued(&site, download("/first"), false),
            queued(&site, download("/second"), true),
            queued(&site, upload("/third"), true),
        ];
        let in_flight = upload("/uploading");
        let limits = Limits {
            transfers: 2,
            uploads: 1,
            downloads: 1,
        };
        assert_eq!(
            next_job(&jobs, &site, None, limits, &[(&in_flight, &site)])
                .unwrap()
                .id,
            jobs[1].id
        );
        assert!(
            next_job(
                &jobs,
                &site,
                None,
                limits,
                &[(&in_flight, &site), (&jobs[1].paths, &site)]
            )
            .is_none()
        );
    }

    #[test]
    fn momentary_speed_follows_the_last_two_seconds_and_average_skips_pauses() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut speed = Speed::new(start);
        // 1 MB/s for four seconds, then 100 kB/s.
        for tick in 1..=16u64 {
            speed.sample(at(tick * 250), tick * 250_000, false);
        }
        assert!((speed.rate(true) - 1_000_000.0).abs() < 1.0);
        let mut bytes = 4_000_000;
        for tick in 17..=28u64 {
            bytes += 25_000;
            speed.sample(at(tick * 250), bytes, false);
        }
        assert!(
            (speed.rate(true) - 100_000.0).abs() < 1.0,
            "{}",
            speed.rate(true)
        );
        assert!(
            (speed.rate(false) - 4_300_000.0 / 7.0).abs() < 1.0,
            "{}",
            speed.rate(false)
        );

        // Ten paused seconds do not lower the average.
        for tick in 29..=68u64 {
            speed.sample(at(tick * 250), bytes, true);
        }
        speed.sample(at(69 * 250), bytes, false);
        assert!(
            (speed.rate(false) - 4_300_000.0 / 7.25).abs() < 1.0,
            "{}",
            speed.rate(false)
        );
        assert_eq!(speed.rate(true), 0.0);
    }

    #[test]
    fn zero_lifts_a_direction_limit_but_not_the_total() {
        let site = test_site("host", "a");
        let jobs = [queued(&site, download("/next"), false)];
        let running = [download("/one"), download("/two"), download("/three")];
        let active = running
            .iter()
            .map(|paths| (paths, &site))
            .collect::<Vec<_>>();
        let unlimited = Limits {
            transfers: 4,
            uploads: 1,
            downloads: 0,
        };
        assert!(next_job(&jobs, &site, None, unlimited, &active).is_some());
        assert!(next_job(&jobs, &site, Some(3), unlimited, &active).is_none());
        let total = Limits {
            transfers: 3,
            ..unlimited
        };
        assert!(next_job(&jobs, &site, None, total, &active).is_none());
        assert!(
            Limits {
                transfers: 1,
                uploads: 0,
                downloads: 0
            }
            .validate()
            .is_ok()
        );
        assert!(
            Limits {
                transfers: 0,
                uploads: 0,
                downloads: 0
            }
            .validate()
            .is_err()
        );
        assert!(
            Limits {
                transfers: 1,
                uploads: 11,
                downloads: 0
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn overlapping_destinations_wait_even_when_the_job_has_priority() {
        let site = test_site("host", "a");
        let alias = test_site("alias", "a");
        let separate_server = test_site("elsewhere", "b");
        let paths = upload("/folder/item");
        let running = upload("/folder");
        let jobs = [
            queued(&site, paths, true),
            queued(&site, upload("/folder-two"), false),
        ];
        let limits = Limits {
            transfers: 4,
            uploads: 4,
            downloads: 4,
        };
        assert_eq!(
            next_job(&jobs, &site, None, limits, &[(&running, &alias)])
                .unwrap()
                .id,
            jobs[1].id
        );
        assert_eq!(
            next_job(&jobs, &site, None, limits, &[(&running, &separate_server)])
                .unwrap()
                .id,
            jobs[0].id
        );

        let other_download = download("/data/item");
        let local = [queued(&site, download("/data/item"), true)];
        assert!(
            next_job(
                &local,
                &site,
                None,
                limits,
                &[(&other_download, &separate_server)]
            )
            .is_none()
        );
    }
}
