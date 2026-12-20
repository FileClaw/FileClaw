//! One running sort and at most one pending request per model.
use super::Job;
use cxx_qt::CxxQtType;
use std::sync::{Arc, Mutex, mpsc};

pub(super) struct Latest<T> {
    pending: Arc<Mutex<Option<T>>>,
    wake: mpsc::SyncSender<()>,
}
struct Receiver<T> {
    pending: Arc<Mutex<Option<T>>>,
    wake: mpsc::Receiver<()>,
}

fn latest<T>() -> (Latest<T>, Receiver<T>) {
    let (wake, receiver) = mpsc::sync_channel(1);
    let pending = Arc::new(Mutex::new(None));
    (
        Latest {
            pending: pending.clone(),
            wake,
        },
        Receiver {
            pending,
            wake: receiver,
        },
    )
}

impl<T> Latest<T> {
    /// An existing wakeup also covers a replacement. Never block the GUI on a sort.
    fn replace(&self, job: T) -> Option<T> {
        let mut slot = self.pending.lock().expect("pending sort");
        let previous = slot.replace(job);
        let rejected = match self.wake.try_send(()) {
            Err(mpsc::TrySendError::Disconnected(())) => slot.take(),
            Ok(()) | Err(mpsc::TrySendError::Full(())) => None,
        };
        drop(slot);
        drop(previous);
        rejected
    }
}

impl<T> Receiver<T> {
    fn next(&self) -> Option<T> {
        while self.wake.recv().is_ok() {
            if let Some(job) = self.pending.lock().expect("pending sort").take() {
                return Some(job);
            }
        }
        None
    }
}

#[test]
fn busy_sort_retains_only_the_latest_listing() {
    let (tx, rx) = latest();
    let retained = Arc::new(());
    tx.replace((0, retained.clone()));
    let active = rx.next().unwrap();
    for generation in 1..=10_000 {
        assert!(tx.replace((generation, retained.clone())).is_none());
        assert_eq!(Arc::strong_count(&retained), 3);
    }
    drop(active);
    drop(tx);
    assert_eq!(rx.next().unwrap().0, 10_000);
    assert!(rx.next().is_none());
}

pub(super) fn submit_sort<T>(
    worker: &mut Option<Latest<T>>,
    job: T,
    spawn: impl FnOnce() -> std::io::Result<Latest<T>>,
) -> Option<T> {
    if worker.is_none() {
        *worker = spawn().ok();
    }
    let Some(sender) = worker else {
        return Some(job);
    };
    let rejected = sender.replace(job);
    if rejected.is_some() {
        *worker = None;
    }
    rejected
}

#[test]
fn sort_spawn_failure_returns_job_for_fallback_and_allows_retry() {
    let mut worker = None;
    assert_eq!(
        submit_sort(&mut worker, 1, || Err(std::io::Error::other("no threads"))),
        Some(1)
    );
    let (tx, rx) = latest();
    assert_eq!(submit_sort(&mut worker, 2, || Ok(tx)), None);
    assert_eq!(rx.next().unwrap(), 2);
    drop(rx);
    assert_eq!(submit_sort(&mut worker, 3, || unreachable!()), Some(3));
    assert!(worker.is_none());
}

pub(super) fn spawn_worker() -> std::io::Result<Latest<Job>> {
    let (sender, receiver) = latest::<Job>();
    std::thread::Builder::new()
        .name("file list sort".into())
        .spawn(move || {
            while let Some(job) = receiver.next() {
                if job.stale() {
                    continue;
                }
                job.prepare_types();
                let Some((sorted, visible)) = job.compute() else {
                    continue;
                };
                if job.stale() {
                    continue;
                }
                let filtered = job.filter.is_some();
                let (generation, listing) = (job.generation, job.listing);
                let _ = job.thread.queue(move |mut model| {
                    if model.rust().generation != generation {
                        return;
                    }
                    model.as_mut().set_sorting(false);
                    model.show(listing, sorted, visible, filtered);
                });
            }
        })?;
    Ok(sender)
}
