//! Dispatch, worker lifecycle and completion notifications.
use super::*;
impl ffi::ConnectionBrowser {
    pub(crate) fn dispatch_transfer(self: Pin<&mut Self>) {
        self.dispatch(true);
    }

    /// Start every eligible job, then publish the rows. With `publish_now` false and
    /// transfers still running, the next progress sample publishes them instead.
    fn dispatch(mut self: Pin<&mut Self>, publish_now: bool) {
        if (*self.processing() || !self.rust().transfers.requested_edits.is_empty())
            && *self.queue_ready()
            && !self.as_mut().start_eligible()
        {
            return;
        }
        if publish_now || self.rust().transfers.active.is_empty() {
            if !self.as_mut().flush_successes() {
                self.publish_transfers();
            }
        } else {
            self.rust_mut().transfers.rows_stale = true;
        }
    }

    pub(super) fn flush_successes(mut self: Pin<&mut Self>) -> bool {
        if self.rust().transfers.successful_removals.is_empty() || !*self.queue_ready() {
            return false;
        }
        let ids = std::mem::take(&mut self.as_mut().rust_mut().transfers.successful_removals);
        self.persist_reserved(
            move |store| store.remove_successful(ids),
            |object, result| object.after_job_edit(result),
        );
        true
    }

    /// False after a storage error, which publishes the rows itself.
    fn start_eligible(mut self: Pin<&mut Self>) -> bool {
        if self.rust().transfers.pending_writes > 0 {
            return true;
        }
        let Ok(store) = self.rust().transfers.store().cloned() else {
            return true;
        };
        let Ok(runtime) = runtime() else { return true };
        let mut sessions = HashMap::new();
        let mut lost = Vec::new();
        for (serial, (session, cap)) in &self.rust().transfers.sessions {
            if session.is_closed() {
                lost.push((*serial, session.clone()));
                continue;
            }
            let entry = sessions
                .entry(session.identity().clone())
                .or_insert_with(|| (*serial, session.clone(), *cap));
            entry.2.restrict(*cap);
            if *serial < entry.0 {
                entry.0 = *serial;
                entry.1 = session.clone();
            }
        }
        // A transfer on a lost connection ends by itself. Once all have, one tab per site
        // logs in again for those that wait.
        lost.sort_by_key(|(serial, _)| *serial);
        let mut asked = HashSet::new();
        lost.retain(|(_, session)| {
            let queue = &self.rust().transfers;
            !sessions.contains_key(session.identity())
                && !queue
                    .active
                    .values()
                    .any(|active| Arc::ptr_eq(&active.session, session))
                && queue.awaits(session.identity())
                && asked.insert(session.identity().clone())
        });
        for (serial, _) in lost {
            self.as_mut().session_lost(serial);
        }
        if sessions.is_empty() {
            return true;
        }
        loop {
            let queue = &self.rust().transfers;
            let limits = store.limits();
            // Only one interactive edit may borrow capacity from paused workers.
            if queue.active.values().any(|a| a.interactive)
                || (!*self.processing() && queue.active.values().any(|a| !a.control.is_paused()))
                || (*self.processing() && queue.active.len() >= limits.transfers as usize)
            {
                break;
            }
            let active = queue
                .active
                .values()
                .map(|worker| (&worker.paths, worker.session.identity()))
                .collect::<Vec<_>>();
            let active_ids = queue.active.keys().copied().collect();
            let only = (!*self.processing()).then_some(&queue.requested_edits);
            let eligible_sites = sessions.iter().filter_map(|(site, (_, _, limit))| {
                if only.is_none()
                    && limit.cap.is_some_and(|cap| {
                        active.iter().filter(|(_, s)| *s == site).count() >= cap as usize
                    })
                {
                    None
                } else {
                    Some(site)
                }
            });
            let candidate = store.first_waiting(eligible_sites, only, |job| {
                let (_, session, limit) = sessions.get(&job.site)?;
                next_eligible(
                    std::slice::from_ref(job),
                    &job.site,
                    limit.cap,
                    limits,
                    &active,
                    &active_ids,
                    only,
                )?;
                Some((job.clone(), session.clone(), *limit))
            });
            let Some((job, session, limit)) = candidate else {
                break;
            };
            if let Err(error) =
                self.as_mut()
                    .start_transfer(runtime, job, session.clone(), store.clone(), limit)
            {
                self.storage_error(error);
                return false;
            }
        }
        true
    }

    fn start_transfer(
        mut self: Pin<&mut Self>,
        runtime: &tokio::runtime::Runtime,
        job: Job,
        session: Arc<BrowserSession>,
        store: Arc<Store>,
        site: SiteLimits,
    ) -> Result<()> {
        let id = job.id;
        // Reserve the slot immediately, but never start network work before the
        // journal confirms this attempt. Later bulk edits use the same FIFO.
        let (confirm, committed) = tokio::sync::oneshot::channel();
        let startup_store = store.clone();
        self.as_mut().rust_mut().transfers.writer.submit(move || {
            let result = startup_store.change_job(id, |row| {
                ensure!(
                    matches!(row.state, State::Waiting),
                    "Transfer is no longer waiting"
                );
                row.state = State::Active(Attempt::from_checkpoint(row.resume.clone()));
                Ok(())
            });
            let _ = confirm.send(result);
        })?;

        if job.conflict.batch.is_some() {
            self.as_mut().rust_mut().transfers.completion_pending = true;
        }
        let journal = store.clone();
        let options = store.options();
        let download = matches!(job.paths, TransferPaths::Download { .. });
        let throttle = if download {
            self.rust().transfers.download_throttle.clone()
        } else {
            self.rust().transfers.upload_throttle.clone()
        };
        let retry = self.as_mut().rust_mut().transfers.retries.remove(&id);
        let retry = retry.unwrap_or_default();
        // Going on compares what is there with the source first. Reading all of it again at
        // the end as well would take longer than to start over after each lost connection.
        let resumed_by_user = job.resume.is_some() && retry.failures == 0;
        let mut control = TransferControl::with_journal(move |event| journal.record(id, event))
            .with_throttle(throttle)
            .with_download_verification(
                download
                    && (*self.verify_downloads()
                        || job.conflict.batch.is_none()
                        || resumed_by_user),
            )
            .with_preallocation(options.preallocate)
            .with_replacement(options.replacement);
        let site_limit = if site.parallel.disabled {
            1
        } else {
            site.cap.unwrap_or(6).clamp(1, 6) as usize
        };
        if download && job.conflict.batch.is_some() {
            let options = fileclaw_sftp::transfer::DownloadOptions {
                workers: (*self.download_workers()).clamp(1, 6) as usize,
                site_limit,
                threshold_mib: (*self.download_threshold()).clamp(8, 65536) as u64,
                ..Default::default()
            };
            control = control.with_download_workers(session.clone(), options);
        }
        if !download && job.conflict.batch.is_some() {
            let options = fileclaw_sftp::transfer::ParallelOptions {
                threshold_mib: site.parallel.threshold_mib as u64,
                workers: site.upload_workers.clamp(1, 6) as usize,
                site_limit,
                ..Default::default()
            };
            control = control.with_upload_workers(
                session.clone(),
                options,
                self.rust().transfers.download_throttle.clone(),
            );
        }
        if job.conflict.batch.is_none() {
            control.track_edit();
        }
        if let Some(checkpoint) = job.resume.clone() {
            control = control.resume_from(checkpoint);
        }
        let (completed, completion) = watch::channel(false);
        let attempt = Uuid::new_v4();
        let interactive = !*self.processing();
        // The paused transfers next to an interactive one would keep a lost connection.
        let may_retry = !interactive || self.rust().transfers.active.is_empty();
        self.as_mut().rust_mut().transfers.active.insert(
            id,
            Active {
                interactive,
                attempt,
                paths: job.paths.clone(),
                folder: job.kind.parent(),
                control: control.clone(),
                cancelling: false,
                session: session.clone(),
                completion,
                bytes: 0,
                progress: control.progress(),
                sampled_at: Instant::now(),
                started: Instant::now(),
                speed: Speed::new(Instant::now()),
                publishing: false,
                paused: false,
                waiting: false,
            },
        );

        let qt_thread = self.qt_thread();
        runtime.spawn(async move {
            if let Err(error) = committed.await.context("Queue writer stopped").and_then(|result| result) {
                completed.send_replace(true);
                let _ = qt_thread.queue(move |mut object| {
                    object.as_mut().rust_mut().transfers.active.remove(&id);
                    object.storage_error(error);
                });
                return;
            }
            let mut transfer = tokio::spawn({
                let (job, session, control) = (job.clone(), session.clone(), control.clone());
                let (left, store) = (retry.left.clone(), store.clone());
                async move {
                    let mut removed = Vec::new();
                    for partial in left {
                        if session.remove_partial(&job.paths, &partial).await.is_ok() {
                            removed.push(partial);
                        }
                    }
                    if !removed.is_empty() {
                        // If this fails, the job goes on listing files that are gone.
                        let _ = tokio::task::spawn_blocking(move || {
                            store.change_job(id, |job| {
                                job.retained_partials.retain(|partial| !removed.contains(partial));
                                Ok(())
                            })
                        }).await;
                    }
                    let request = match &job.kind {
                        JobKind::File => TransferRequest::File,
                        JobKind::Folder => TransferRequest::ScanTree,
                        JobKind::Member { root, directory, .. } => TransferRequest::TreeMember { root, directory: *directory },
                    };
                    session.transfer(&job.paths, request, job.policy, &control).await
                }
            });
            let mut unanswered = None;
            let result = tokio::select! {
                result = &mut transfer => result.context("The transfer ended unexpectedly").and_then(|result| result),
                () = control.cancel_overdue() => {
                    unanswered = Some(transfer);
                    Err(TransferIssue::Cancelled.into())
                }
            };
            // Cancelling may be what a transfer was doing when it lost the connection.
            let result = match result {
                Err(_) if control.is_cancelled() => Err(TransferIssue::Cancelled.into()),
                result => result,
            };
            let cancelled = result.as_ref().is_err_and(|error| matches!(error.downcast_ref(),
                Some(TransferIssue::Cancelled)));
            let published = matches!(result, Ok(TransferResult::Published(_)));
            let conflict = result.as_ref().is_err_and(|error| matches!(error.downcast_ref(),
                Some(TransferIssue::DestinationExists | TransferIssue::ReplacementUnavailable)));
            let deleted_edit = result.as_ref().is_err_and(|error| matches!(error.downcast_ref(),
                Some(TransferIssue::EditedFileDeleted)))
                .then_some(job.conflict.edit_session).flatten();
            // Both sides' size and time, for conditional overwrites and the prompt.
            let stamps = if conflict { Some(session.stamps(&job.paths).await) } else { None };

            let (tab, paths, before) = (session.clone(), job.paths.clone(), job.resume.clone());
            let saved = tokio::task::spawn_blocking(move || match result {
                Ok(TransferResult::Expanded(tree)) => store.expand(id, tree).map(|()| None),
                Ok(TransferResult::Published(bytes)) => store
                    .finish_with_digest(id, State::Succeeded { bytes }, control.edit_digest())
                    .map(|()| None),
                Err(error) => {
                    let saved = match store.job(id).map(|job| job.state) {
                        Some(State::Active(attempt)) => attempt.saved_bytes(),
                        _ => 0,
                    };
                    let next = match error.downcast_ref() {
                        Some(TransferIssue::ConnectionInterrupted) if may_retry => retry.next(saved),
                        // What the server kept after a crash may not match the checkpoint.
                        Some(TransferIssue::ResumeRejected) if retry.failures > 0 => retry.next(0),
                        _ => None,
                    };
                    if let Some(mut next) = next {
                        let resume = matches!(error.downcast_ref(), Some(TransferIssue::ConnectionInterrupted));
                        next.left = store.queue_again(id, resume, before)?;
                        tab.log_retry(&paths, &error);
                        return Ok(Some(next));
                    }
                    if matches!(error.downcast_ref(),
                        Some(TransferIssue::ConnectionInterrupted | TransferIssue::ResumeRejected))
                    {
                        tab.log_failure(&paths, &error);
                    }
                    let mut state = transfer_failure(error);
                    if let (State::Conflict { source, target, .. }, Some(stamps)) = (&mut state, stamps) {
                        (*source, *target) = stamps;
                    }
                    store.finish(id, state).map(|()| None)
                }
            }).await.context("Recording the transfer outcome").and_then(|result| result);
            match unanswered {
                // The session has to stay open until the server has answered.
                Some(transfer) => {
                    tokio::spawn(async move {
                        let _ = transfer.await;
                        completed.send_replace(true);
                    });
                }
                None => {
                    completed.send_replace(true);
                }
            }
            let direction = match &job.paths {
                TransferPaths::Upload { .. } => "upload",
                TransferPaths::Download { .. } => "download",
            };
            let _ = qt_thread.queue(move |mut object| {
                if object.rust().transfers.active.get(&id).is_none_or(|a| a.attempt != attempt) { return; }
                let retired = object.as_mut().rust_mut().transfers.retire(id);
                if retired.is_some_and(|worker| worker.interactive) && *object.processing() {
                    object.rust().transfers.resume_workers();
                }
                match saved {
                    Ok(Some(retry)) => {
                        object.as_mut().rust_mut().transfers.retries.insert(id, retry);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        object.storage_error(error.context("Could not save the transfer outcome. Review the destination after reopening"));
                        return;
                    }
                }
                if let Some(edit) = deleted_edit {
                    object.as_mut().end_deleted_edit(edit);
                }
                // Consume successful edits before automatic queue removal, even if the tab closed.
                if published {
                    if job.conflict.batch.is_none()
                        && (object.rust().transfers.auto_remove_successful
                            || object.rust().transfers.remove_after_stop.contains(&id))
                        && let Ok(store) = object.rust().transfers.store()
                    {
                        let store=store.clone();
                        store.with_index(|jobs|object.as_mut().sync_edits(jobs));
                    }
                    object.as_mut().notify_destination(&job, session.identity());
                    let serial = object.rust().transfers.sessions.iter()
                        .find(|(_, (registered, _))| Arc::ptr_eq(registered, &session))
                        .map(|(serial, _)| *serial);
                    if let Some(serial) = serial {
                        object.as_mut().transfer_completed(&QString::from(direction), serial, &QString::from(id.to_string()));
                    }
                }
                let stopping = object.as_mut().rust_mut().transfers.remove_after_stop.remove(&id);
                let auto_remove = object.rust().transfers.auto_remove_successful;
                if stopping {
                    object.persist_reserved(move |store| {
                        store.remove_inactive(|view| {
                            let mut ids = HashSet::from([id]);
                            view.include_members(&mut ids);
                            ids.retain(|candidate| view.job(*candidate).is_some_and(|row| {
                                matches!(row.state, State::Waiting)
                                    || *candidate == id && matches!(row.state, State::Succeeded { .. } | State::Cancelled)
                            }));
                            ids
                        })
                    }, |object, result| object.after_job_edit(result));
                    return;
                }
                if published && auto_remove {
                    object.as_mut().rust_mut().transfers.successful_removals.insert(id);
                }
                if conflict {
                    object.as_mut().dispatch(true);
                    object.as_mut().prompt_conflict(id);
                } else {
                    object.as_mut().dispatch(false);
                }
                if !cancelled && job.conflict.batch.is_some() {
                    object.check_queue_finished();
                }
            });
        });
        Ok(())
    }

    fn notify_destination(mut self: Pin<&mut Self>, job: &Job, site: &SiteIdentity) {
        let folders = self.as_mut().rust_mut().transfers.changed_folders(job);
        // Every tab on the site for an upload. The local folders belong to no session.
        let (remote, serials) = match &job.paths {
            TransferPaths::Upload { .. } => {
                let sessions = &self.rust().transfers.sessions;
                let tabs = sessions
                    .iter()
                    .filter_map(|(id, (tab, _))| (tab.identity() == site).then_some(*id))
                    .collect();
                (true, tabs)
            }
            TransferPaths::Download { .. } => (false, vec![0]),
        };
        for folder in folders {
            let folder = QString::from(folder.to_string_lossy().as_ref());
            for serial in &serials {
                self.as_mut().destination_changed(remote, *serial, &folder);
            }
        }
    }

    pub(super) fn check_queue_finished(mut self: Pin<&mut Self>) {
        let pending = self.rust().transfers.pending_writes != 0;
        self.as_mut().rust_mut().transfers.completion_deferred = pending;
        let queue = &self.rust().transfers;
        if !pending
            && queue.completion_pending
            && *self.processing()
            && *self.queue_ready()
            && queue.active.is_empty()
            && queue.store().is_ok_and(|store| {
                store.with_jobs(|jobs| {
                    jobs.iter().all(|job| {
                        !matches!(
                            job.state,
                            State::Waiting | State::Active(_) | State::Conflict { .. }
                        )
                    })
                })
            })
        {
            let mut state = self.as_mut().rust_mut();
            state.transfers.completion_pending = false;
            state.transfers.reported_folders.clear();
            self.queue_finished();
        }
    }
}
