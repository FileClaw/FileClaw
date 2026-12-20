//! Apply one conflict decision, a batch rule or persistent defaults atomically.
use super::{ConflictAction, DestinationPolicy, Job, State, Store, TransferPaths, Uuid};
use anyhow::{Context, Result, ensure};

impl Store {
    pub fn resolve_conflict(
        &self,
        id: Uuid,
        action: ConflictAction,
        name: &str,
        apply_batch: bool,
    ) -> Result<()> {
        self.edit(|jobs| Self::resolve_selected(jobs, id, action, name, apply_batch))
    }

    fn resolve_selected(
        jobs: &mut [Job],
        id: Uuid,
        action: ConflictAction,
        name: &str,
        apply_batch: bool,
    ) -> Result<()> {
        let job = jobs
            .iter_mut()
            .find(|job| job.id == id)
            .context("The transfer is no longer available")?;
        let State::Conflict {
            replace,
            source,
            target,
        } = job.state
        else {
            anyhow::bail!("This transfer has no destination conflict");
        };
        ensure!(
            action != ConflictAction::Ask,
            "Choose an action for this conflict"
        );
        ensure!(
            replace || action.overwrites(source, target) != Some(true),
            "The server cannot safely replace this destination"
        );
        let batch = job.conflict.batch.filter(|_| apply_batch);

        if action == ConflictAction::Rename && !name.is_empty() {
            job.paths.rename_destination(name)?;
            job.conflict.rename_base = None;
            job.conflict.rename_index = 0;
            job.conflict.set_rule(ConflictAction::Ask);
            job.policy = DestinationPolicy::KeepExisting;
            job.state = State::Waiting;
        } else {
            job.conflict.action = action;
            job.apply_rule(replace, source, target)?;
        }

        if let Some(batch) = batch {
            for sibling in jobs.iter_mut().filter(|sibling| {
                sibling.id != id
                    && sibling.conflict.batch == Some(batch)
                    && sibling.accepts_batch_action()
            }) {
                sibling.conflict.set_rule(action);
                if let State::Conflict {
                    replace,
                    source,
                    target,
                } = sibling.state
                    && let Err(error) = sibling.apply_rule(replace, source, target)
                {
                    sibling.state =
                        State::Failed(format!("Could not rename the destination · {error:#}"));
                }
            }
        }
        Ok(())
    }

    /// Commit the selected policy, other queued jobs and optional defaults together.
    pub fn resolve_always(
        &self,
        id: Uuid,
        action: ConflictAction,
        name: &str,
        queue_only: bool,
        direction_only: bool,
    ) -> Result<()> {
        self.update(|file| {
            let jobs = &mut file.jobs;
            Self::resolve_selected(jobs, id, action, name, false)?;
            let selected = jobs
                .iter_mut()
                .find(|job| job.id == id)
                .context("Missing selected transfer")?;
            let upload = matches!(selected.paths, TransferPaths::Upload { .. });
            let uploads = !direction_only || upload;
            let downloads = !direction_only || !upload;
            if selected.conflict.batch.is_some()
                && !(action == ConflictAction::Rename && !name.is_empty())
            {
                selected.conflict.retry_action = action;
            }
            for job in jobs.iter_mut().filter(|job| {
                job.id != id
                    && job.conflict.batch.is_some()
                    && match job.paths {
                        TransferPaths::Upload { .. } => uploads,
                        TransferPaths::Download { .. } => downloads,
                    }
            }) {
                match job.state {
                    State::Waiting => {
                        job.conflict.set_rule(action);
                        job.policy = DestinationPolicy::KeepExisting;
                    }
                    State::Conflict {
                        replace,
                        source,
                        target,
                    } => {
                        job.conflict.set_rule(action);
                        if let Err(error) = job.apply_rule(replace, source, target) {
                            job.state = State::Failed(format!(
                                "Could not rename the destination · {error:#}"
                            ));
                        }
                    }
                    _ => {}
                }
            }
            if !queue_only {
                if uploads {
                    file.conflict_defaults.uploads = action;
                }
                if downloads {
                    file.conflict_defaults.downloads = action;
                }
            }
            Ok(())
        })
    }
}
