//! Queue rows, progress sampling and publication.
use super::*;
/// Rows by job, as `progressRows` publishes them.
type ProgressRows = QMap<QMapPair_QString_QVariant>;

impl Queue {
    fn rows(&mut self, processing: bool, jobs: &[Job]) -> (QVariant, [QVariant; 3]) {
        let sites: HashSet<_> = self
            .sessions
            .values()
            .filter(|(session, _)| !session.is_closed())
            .map(|(session, _)| session.identity())
            .collect();
        let mut folders = HashMap::<Uuid, FolderProgress>::new();
        let mut batches = HashMap::<Uuid, usize>::new();
        for job in jobs {
            if let Some(batch) = job.conflict.batch.filter(|_| job.accepts_batch_action()) {
                *batches.entry(batch).or_default() += 1;
            }
            if let Some(folder) = job.kind.parent() {
                folders.entry(folder).or_default().record(job);
            }
        }
        let mut rows = QList::<QVariant>::default();
        rows.reserve(jobs.len() as isize);
        // Keep each unchanged category shared with Qt until its first different row.
        let mut groups: [Option<QList<QVariant>>; 3] = Default::default();
        let mut lengths = [0; 3];
        let mut positions = HashMap::with_capacity(jobs.len());
        for (position, job) in jobs.iter().enumerate() {
            let id = job.id;
            let folder = folders.get(&id);
            let matching_site = sites.contains(&job.site);
            let (category, row) = if folder.is_some() || self.active.contains_key(&job.id) {
                self.row(processing, job, folder, &batches, matching_site)
            } else {
                let processing = processing || self.requested_edits.contains(&job.id);
                let shares_batch = shares_batch(job, &batches);
                match self.cached_rows.get(&id) {
                    Some(entry)
                        if entry.processing == processing
                            && entry.matching_site == matching_site
                            && entry.shares_batch == shares_batch
                            && &entry.job == job =>
                    {
                        (entry.category, entry.row.clone())
                    }
                    _ => {
                        let (category, row) =
                            self.row(processing, job, None, &batches, matching_site);
                        let entry = CachedRow {
                            job: job.clone(),
                            processing,
                            matching_site,
                            shares_batch,
                            category,
                            row: row.clone(),
                        };
                        self.cached_rows.insert(id, entry);
                        (category, row)
                    }
                }
            };
            let offset = lengths[category];
            let previous = &self.groups[category];
            if groups[category].is_none() && previous.get(offset) != Some(&row) {
                groups[category] = Some(prefix(previous, offset));
            }
            if let Some(group) = &mut groups[category] {
                group.append_clone(&row);
            }
            lengths[category] += 1;
            positions.insert(id, (position as isize, category, offset));
            rows.append(row);
        }
        self.published = rows;
        for (index, group) in groups.into_iter().enumerate() {
            if let Some(group) = group {
                self.groups[index] = group;
            } else if lengths[index] < self.groups[index].len() {
                self.groups[index] = prefix(&self.groups[index], lengths[index]);
            }
        }
        self.positions = positions;
        self.batches = batches;
        // Forget the rows of jobs that left the queue.
        let positions = &self.positions;
        self.cached_rows.retain(|id, _| positions.contains_key(id));
        self.published_values()
    }

    /// `transferRows`, then the rows of each category, for the rows last built.
    fn published_values(&self) -> (QVariant, [QVariant; 3]) {
        (
            QVariant::from(&self.published),
            self.groups.each_ref().map(QVariant::from),
        )
    }

    /// `shown` with the rows of running jobs brought up to date, and whether every one of
    /// them still fits the lists. A job that has ended keeps its last row, without a speed,
    /// until the lists are rebuilt: they still have it as waiting.
    ///
    /// Progress-only ticks never detach either of the full Qt lists.
    fn refresh_active(
        &self,
        processing: bool,
        store: &Store,
        shown: &ProgressRows,
    ) -> (ProgressRows, bool) {
        let mut progress = ProgressRows::default();
        for (id, row) in shown.iter() {
            progress.insert_clone(id, &without_speed(row));
        }
        let mut fits = true;
        for id in self.active.keys() {
            let row = self.positions.get(id).and_then(|(_, category, _)| {
                let job = store.job(*id)?;
                let (now, row) = self.row(
                    processing,
                    &job,
                    None,
                    &self.batches,
                    self.connected_to(&job.site),
                );
                (now == *category).then_some(row)
            });
            match row {
                Some(row) => progress.insert(QString::from(id.to_string()), row),
                None => fits = false,
            }
        }
        (progress, fits)
    }

    fn row(
        &self,
        processing: bool,
        job: &Job,
        folder: Option<&FolderProgress>,
        batches: &HashMap<Uuid, usize>,
        matching_site: bool,
    ) -> (usize, QVariant) {
        let folder_status = match job.state {
            State::Expanded { skipped } => Some(folder.map_or_else(
                || FolderProgress::default().status(skipped),
                |progress| progress.status(skipped),
            )),
            _ => None,
        };
        let active = self.active.get(&job.id);
        let processing = processing || self.requested_edits.contains(&job.id);
        let cancelling = active.is_some_and(|active| active.cancelling);
        let publishing = active.is_some_and(|active| active.control.is_publishing());
        let paused = active.is_some_and(|active| active.control.is_paused());
        let can_resume = matching_site
            && matches!(
                job.state,
                State::Interrupted {
                    checkpoint: Some(_),
                    ..
                }
            );
        let interrupted;
        let scan_status;
        let mut phase = None;
        let (category, status) = match &job.state {
            State::Waiting if active.is_some() => ("queued", "Starting"),
            State::Waiting if !matching_site && self.retries.contains_key(&job.id) => {
                ("queued", "Waiting to reconnect")
            }
            State::Waiting if !matching_site => ("queued", "Waiting for the original site"),
            State::Waiting if job.priority != Priority::Normal => {
                ("queued", queued_at(job.priority))
            }
            State::Waiting => ("queued", "Queued"),
            State::Active(_) if active.is_none() => ("failed", "Transfer outcome needs review"),
            State::Active(_) if cancelling => ("queued", "Cancelling"),
            State::Active(_) if publishing => ("queued", "Finalizing"),
            State::Active(_) if paused => ("queued", "Paused"),
            State::Active(_) if active.is_some_and(|a| a.control.is_pausing()) => {
                ("queued", "Pausing")
            }
            State::Active(_) if matches!(job.kind, JobKind::Folder) => {
                phase = Some("Scanning folder");
                scan_status = format!(
                    "Scanning folder · {} entries",
                    active.map_or(0, |a| a.control.discovered())
                );
                ("queued", scan_status.as_str())
            }
            State::Active(_) if active.is_some_and(|active| active.waiting) => {
                // Sorted by status, a row keeps its place while it waits.
                phase = Some("Transferring");
                ("queued", "Waiting for the server")
            }
            State::Active(_) => ("queued", "Transferring"),
            State::Expanded { .. } => folder_status.as_ref().map_or(
                ("failed", "Folder entries are unavailable"),
                |(category, status)| (*category, status.as_str()),
            ),
            State::Succeeded { .. } => ("successful", "Completed"),
            State::Failed(reason) | State::Uncertain { reason, .. } => ("failed", reason.as_str()),
            State::Interrupted { reason, .. } => {
                let reason = reason
                    .as_deref()
                    .unwrap_or("Transfer interrupted before the destination file was finalized");
                if can_resume {
                    interrupted = format!("{reason} · Resume available");
                    ("failed", interrupted.as_str())
                } else {
                    ("failed", reason)
                }
            }
            State::Cancelled => ("failed", "Cancelled"),
            State::Skipped => ("failed", "Skipped"),
            State::Conflict { replace: true, .. } => (
                "failed",
                "A file with this name already exists at the destination",
            ),
            State::Conflict { replace: false, .. } => {
                ("failed", "The server cannot safely replace the destination")
            }
        };
        let (direction, source, destination) = match &job.paths {
            TransferPaths::Upload { local, remote } => {
                ("Upload", local.to_string_lossy(), remote.to_string_lossy())
            }
            TransferPaths::Download { remote, local } => (
                "Download",
                remote.to_string_lossy(),
                local.to_string_lossy(),
            ),
        };
        let bytes = match job.state {
            State::Succeeded { bytes } => bytes,
            _ => active.map_or(0, |item| item.bytes),
        };
        let rate = active.map_or(0.0, |item| item.speed.rate(self.momentary));
        // Speed in bytes per second and seconds left; QML formats both.
        let (speed, remaining) =
            if rate > 0.0 && processing && matches!(job.state, State::Active(_)) {
                let remaining = job.size.map_or_else(String::new, |total| {
                    format!("{:.0}", (total.saturating_sub(bytes) as f64 / rate).ceil())
                });
                (format!("{rate:.0}"), remaining)
            } else {
                (String::new(), String::new())
            };
        // Whole seconds since the transfer began, while it runs.
        let elapsed = active
            .filter(|_| matches!(job.state, State::Active(_)))
            .map_or_else(String::new, |item| {
                item.sampled_at
                    .saturating_duration_since(item.started)
                    .as_secs()
                    .to_string()
            });
        let partials = job
            .retained_partials
            .iter()
            .map(Vec::as_slice)
            .chain(job.state.partial())
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join("\n");
        // An existing destination's details, for the conflict prompt.
        let (source_stamp, target_stamp) = match job.state {
            State::Conflict { source, target, .. } => (source, target),
            _ => Default::default(),
        };
        let stamp = |value: Option<i64>| value.map_or_else(String::new, |value| value.to_string());
        let mut row = QMap::<QMapPair_QString_QVariant>::default();
        for (key, value) in [
            ("priority", job.priority.key().into()),
            (
                "sourceSize",
                stamp(source_stamp.size.map(|size| size as i64)),
            ),
            ("sourceModified", stamp(source_stamp.modified)),
            (
                "targetSize",
                stamp(target_stamp.size.map(|size| size as i64)),
            ),
            ("targetModified", stamp(target_stamp.modified)),
            ("id", job.id.to_string()),
            ("category", category.into()),
            ("direction", direction.into()),
            ("source", source.into_owned()),
            ("destination", destination.into_owned()),
            ("site", job.site.label()),
            (
                "connections",
                active
                    .map(|a| {
                        let details = a.control.connection_details();
                        let (count, reason) = &*details.borrow();
                        if reason.is_empty() {
                            format!("{count} SSH")
                        } else {
                            format!("{count} SSH · {reason}")
                        }
                    })
                    .unwrap_or_default(),
            ),
            ("phase", phase.unwrap_or(status).into()),
            ("status", status.into()),
            (
                "conflictAction",
                job.conflict
                    .batch
                    .map_or("", |_| job.conflict.action.key())
                    .into(),
            ),
            ("speed", speed),
            ("remaining", remaining),
            ("elapsed", elapsed),
            ("bytes", bytes.to_string()),
            ("partials", partials),
            (
                "total",
                job.size.map_or_else(String::new, |size| size.to_string()),
            ),
        ] {
            row.insert(QString::from(key), QVariant::from(&QString::from(value)));
        }
        for (key, value) in [
            ("isDirectory", job.kind.is_directory()),
            (
                "canRemove",
                !matches!(job.state, State::Active(_) | State::Expanded { .. }),
            ),
            (
                "canCancel",
                folder.is_some_and(|group| group.can_cancel)
                    || !cancelling
                        && !publishing
                        && matches!(job.state, State::Waiting | State::Active(_)),
            ),
            ("canRequeue", can_requeue(job)),
            ("canRetry", matching_site && job.state.restartable()),
            ("canResume", can_resume),
            (
                "canPrioritize",
                folder.is_some_and(|group| group.can_prioritize)
                    || matches!(job.state, State::Waiting | State::Active(_)),
            ),
            (
                "interrupted",
                matches!(job.state, State::Interrupted { .. }),
            ),
            ("canResolve", matches!(job.state, State::Conflict { .. })),
            ("canApplyBatch", shares_batch(job, batches)),
            (
                "canReplace",
                matches!(job.state, State::Conflict { replace: true, .. }),
            ),
        ] {
            row.insert(QString::from(key), QVariant::from(&value));
        }
        let group = CATEGORIES
            .iter()
            .position(|name| *name == category)
            .unwrap_or(1);
        (group, QVariant::from(&row))
    }
}
impl ffi::ConnectionBrowser {
    fn update_working(self: Pin<&mut Self>) {
        let working = self
            .rust()
            .transfers
            .active
            .values()
            .any(|worker| !worker.control.is_paused());
        self.set_transfers_working(working);
    }
    pub(crate) fn sample_transfer_progress(mut self: Pin<&mut Self>) {
        let now = Instant::now();
        let mut changed = false;
        let mut newly_paused = false;
        for active in self.as_mut().rust_mut().transfers.active.values_mut() {
            let bytes = *active.progress.borrow();
            let publishing = active.control.is_publishing();
            let paused = active.control.is_paused();
            changed |= active.speed.sample(now, bytes, paused);
            // The elapsed time moves on each second even while no bytes arrive.
            changed |= now.saturating_duration_since(active.started).as_secs()
                != active
                    .sampled_at
                    .saturating_duration_since(active.started)
                    .as_secs();
            let waiting = active
                .session
                .silence()
                .is_some_and(|silence| silence >= SILENCE_SHOWN);
            changed |= active.bytes != bytes
                || active.publishing != publishing
                || active.paused != paused
                || active.waiting != waiting;
            active.bytes = bytes;
            active.sampled_at = now;
            active.publishing = publishing;
            newly_paused |= paused && !active.paused;
            active.paused = paused;
            active.waiting = waiting;
        }
        if newly_paused && !*self.processing() && !self.rust().transfers.requested_edits.is_empty()
        {
            self.dispatch_transfer();
            return;
        }
        self.as_mut().update_working();
        // Jobs that started or ended also change the rows shown, before the lists catch up.
        if (changed || self.rust().transfers.rows_stale)
            && let Some(store) = self.rust().transfers.store.clone()
        {
            let shown = self.progress_rows().value().unwrap_or_default();
            let (progress, fits) =
                self.rust()
                    .transfers
                    .refresh_active(*self.processing(), &store, &shown);
            if !fits {
                self.as_mut().rust_mut().transfers.rows_stale = true;
            }
            self.set_progress_rows(QVariant::from(&progress));
        }
    }

    /// Rebuilds the lists if jobs started or ended since the last time.
    pub(crate) fn refresh_transfer_lists(mut self: Pin<&mut Self>) {
        if self.rust().transfers.rows_stale && !self.as_mut().flush_successes() {
            self.publish_transfers();
        }
    }

    pub(crate) fn publish_transfers(mut self: Pin<&mut Self>) {
        // A structural refresh borrows the committed version. Only cache misses clone jobs.
        let store = self.rust().transfers.store.clone();
        let mut build = |jobs: IndexedJobs<'_>| {
            self.as_mut().sync_edits(jobs);
            self.as_mut().rust_mut().transfers.rows_stale = false;
            let processing = *self.processing();
            self.as_mut()
                .rust_mut()
                .transfers
                .rows(processing, jobs.rows())
        };
        let (rows, groups) = match store {
            Some(store) => store.with_index(build),
            None => build(IndexedJobs::empty()),
        };
        let running = !self.rust().transfers.active.is_empty();
        self.as_mut().update_working();

        self.as_mut().set_transfers_running(running);
        self.set_transfer_groups(rows, groups);
    }

    fn set_transfer_groups(mut self: Pin<&mut Self>, rows: QVariant, groups: [QVariant; 3]) {
        let queue = &self.rust().transfers;
        let mut progress = ProgressRows::default();
        for id in queue.active.keys() {
            if let Some(&(position, _, _)) = queue.positions.get(id)
                && let Some(row) = queue.published.get(position)
            {
                progress.insert(QString::from(id.to_string()), row.clone());
            }
        }
        self.as_mut().set_progress_rows(QVariant::from(&progress));
        let [queued, failed, successful] = groups;
        self.as_mut().set_queued_transfers(queued);
        self.as_mut().set_failed_transfers(failed);
        self.as_mut().set_successful_transfers(successful);
        self.set_transfer_rows(rows);
    }
}

/// The row of a job that no longer runs, so that its speed is not added to the total.
fn without_speed(row: &QVariant) -> QVariant {
    let mut fields: QMap<QMapPair_QString_QVariant> = row.value().unwrap_or_default();
    for key in ["speed", "remaining"] {
        fields.insert(QString::from(key), QVariant::from(&QString::default()));
    }
    QVariant::from(&fields)
}

fn prefix(rows: &QList<QVariant>, length: isize) -> QList<QVariant> {
    let mut result = QList::default();
    result.reserve(length);
    for row in rows.iter().take(length as usize) {
        result.append_clone(row);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_priority_changes_share_completed_rows_until_removal() {
        let mut queue = Queue::default();
        let completed = Job {
            id: Uuid::new_v4(),
            site: serde_json::from_value(serde_json::json!({
                "endpoint": {"host":"localhost","port":22,"user":"fixture"},
                "fingerprint":"SHA256:fixture"
            }))
            .unwrap(),
            paths: TransferPaths::Upload {
                local: "/a".into(),
                remote: fileclaw_sftp::browser::RemotePath::from(b"/b".as_slice()),
            },
            size: Some(1),
            priority: Priority::Normal,
            policy: DestinationPolicy::KeepExisting,
            state: State::Succeeded { bytes: 1 },
            kind: JobKind::File,
            retained_partials: Vec::new(),
            resume: None,
            conflict: ConflictHandling::default(),
        };
        let pending = Job {
            id: Uuid::new_v4(),
            state: State::Waiting,
            ..completed.clone()
        };
        let mut jobs = [pending, completed];
        queue.rows(true, &jobs);
        let history = queue.groups[2].clone();
        let waiting = queue.groups[0].clone();
        jobs[0].priority = Priority::High;
        queue.rows(true, &jobs);
        assert!(std::ptr::eq(
            history.get(0).unwrap(),
            queue.groups[2].get(0).unwrap()
        ));
        assert_ne!(waiting.get(0), queue.groups[0].get(0));
        queue.rows(true, &jobs[..1]);
        assert_eq!(queue.groups[2].len(), 0);
        assert!(!queue.positions.contains_key(&jobs[1].id));
    }
}
