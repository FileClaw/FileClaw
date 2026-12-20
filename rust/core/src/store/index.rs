//! Lookup tables for a single committed queue version.
use super::{Job, Priority, SiteIdentity, State, Uuid};
use std::collections::{BTreeSet, HashMap, HashSet};

type WaitingOrder = (std::cmp::Reverse<Priority>, usize);

#[derive(Default)]
pub(super) struct JobIndex {
    pub(super) positions: HashMap<Uuid, usize>,
    pub(super) waiting: HashMap<SiteIdentity, BTreeSet<WaitingOrder>>,
    members: HashMap<Uuid, HashSet<Uuid>>,
    pending_edits: HashMap<Uuid, Uuid>,
}

fn pending_edit(job: &Job) -> Option<Uuid> {
    job.conflict.edit_session.filter(|_| {
        matches!(
            job.state,
            State::Waiting | State::Active(_) | State::Conflict { .. }
        )
    })
}

impl JobIndex {
    pub(super) fn build(jobs: &[Job]) -> Self {
        let mut index = Self::default();
        for (position, job) in jobs.iter().enumerate() {
            index.positions.insert(job.id, position);
            index.track(position, job);
        }
        index
    }

    fn track(&mut self, position: usize, job: &Job) {
        if matches!(job.state, State::Waiting) {
            self.waiting
                .entry(job.site.clone())
                .or_default()
                .insert((std::cmp::Reverse(job.priority), position));
        }
        if let Some(parent) = job.kind.parent() {
            self.members.entry(parent).or_default().insert(job.id);
        }
        if let Some(edit) = pending_edit(job) {
            self.pending_edits.insert(edit, job.id);
        }
    }

    pub(super) fn replace(&mut self, position: usize, old: &Job, new: &Job) {
        if let Some(waiting) = self.waiting.get_mut(&old.site) {
            waiting.remove(&(std::cmp::Reverse(old.priority), position));
            if waiting.is_empty() {
                self.waiting.remove(&old.site);
            }
        }
        if let Some(parent) = old.kind.parent()
            && let Some(members) = self.members.get_mut(&parent)
        {
            members.remove(&old.id);
            if members.is_empty() {
                self.members.remove(&parent);
            }
        }
        if let Some(edit) = pending_edit(old) {
            self.pending_edits.remove(&edit);
        }
        self.track(position, new);
    }

    pub(super) fn view<'a>(&'a self, rows: &'a [Job]) -> IndexedJobs<'a> {
        IndexedJobs { rows, index: self }
    }
}

#[derive(Clone, Copy)]
pub struct IndexedJobs<'a> {
    rows: &'a [Job],
    index: &'a JobIndex,
}

impl<'a> IndexedJobs<'a> {
    pub fn empty() -> Self {
        static EMPTY: std::sync::LazyLock<JobIndex> = std::sync::LazyLock::new(JobIndex::default);
        EMPTY.view(&[])
    }

    pub fn rows(self) -> &'a [Job] {
        self.rows
    }

    pub fn job(self, id: Uuid) -> Option<&'a Job> {
        Some(&self.rows[*self.index.positions.get(&id)?])
    }

    pub fn pending_edit(self, edit: Uuid) -> Option<&'a Job> {
        self.job(*self.index.pending_edits.get(&edit)?)
    }

    pub fn include_members(self, ids: &mut HashSet<Uuid>) {
        let mut pending: Vec<_> = ids.iter().copied().collect();
        while let Some(id) = pending.pop() {
            if let Some(children) = self.index.members.get(&id) {
                for &child in children {
                    if ids.insert(child) {
                        pending.push(child);
                    }
                }
            }
        }
    }

    /// Keep a folder summary until its last member is removed.
    pub(super) fn removable(self, mut ids: HashSet<Uuid>) -> Vec<Uuid> {
        let mut affected = HashMap::<Uuid, usize>::new();
        ids.retain(|id| {
            let Some(job) = self.job(*id) else {
                return false;
            };
            if matches!(job.state, State::Active(_) | State::Expanded { .. }) {
                return false;
            }
            if let Some(parent) = job.kind.parent() {
                *affected.entry(parent).or_default() += 1;
            }
            true
        });
        for (parent, count) in affected {
            if self.index.members[&parent].len() == count {
                ids.insert(parent);
            }
        }
        ids.into_iter().collect()
    }
}
