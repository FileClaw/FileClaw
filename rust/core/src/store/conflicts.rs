//! Apply one conflict decision, a batch rule or persistent defaults atomically.
use super::{ConflictAction, DestinationPolicy, Job, State, Store, Uuid};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConflictScope {
    Queue,
    Future,
    QueueAndFuture,
}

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

    /// Resolve this file and apply the additional rule in the same commit.
    /// Updating the defaults and applying a queue rule are independent choices.
    pub fn resolve_with_rule(
        &self,
        id: Uuid,
        action: ConflictAction,
        scope: ConflictScope,
    ) -> Result<()> {
        self.update(|file| {
            let jobs = &mut file.jobs;
            Self::resolve_selected(jobs, id, action, "", false)?;
            if matches!(scope, ConflictScope::Future | ConflictScope::QueueAndFuture) {
                file.conflict_defaults.uploads = action;
                file.conflict_defaults.downloads = action;
            }
            if scope == ConflictScope::Future {
                return Ok(());
            }
            for job in jobs
                .iter_mut()
                .filter(|job| job.id != id && job.conflict.batch.is_some())
            {
                match job.state {
                    // An active transfer can still encounter a conflict, or a
                    // folder scan may enqueue children that inherit its rule.
                    State::Active(_) => job.conflict.set_rule(action),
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
            Ok(())
        })
    }
}
