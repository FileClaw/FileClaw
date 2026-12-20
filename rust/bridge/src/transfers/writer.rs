//! Serialize bulk edits and publish only after durable acknowledgement.
use super::*;
use std::sync::mpsc;

// Leave room for startup and cleanup from every worker, including an editor.
const USER_LIMIT: usize = 32;
const CAPACITY: usize = USER_LIMIT + 2 * (Limits::MAX as usize + 1);
type Write = Box<dyn FnOnce() + Send>;
#[derive(Default)]
pub(super) struct Writer(Option<mpsc::SyncSender<Write>>);
impl Writer {
    pub(super) fn submit(&mut self, write: impl FnOnce() + Send + 'static) -> Result<()> {
        if self.0.is_none() {
            let (send, recv) = mpsc::sync_channel::<Write>(CAPACITY);
            std::thread::Builder::new()
                .name("queue persistence".into())
                .spawn(move || {
                    for task in recv {
                        task();
                    }
                })?;
            self.0 = Some(send);
        }
        self.0
            .as_ref()
            .unwrap()
            .try_send(Box::new(write))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => anyhow::anyhow!("Queue persistence backlog is full"),
                mpsc::TrySendError::Disconnected(_) => {
                    anyhow::anyhow!("Queue persistence worker stopped")
                }
            })
    }
}
impl ffi::ConnectionBrowser {
    pub(super) fn accepts_write(mut self: Pin<&mut Self>) -> bool {
        if !*self.queue_ready() {
            return false;
        }
        if self.rust().transfers.pending_writes >= USER_LIMIT {
            self.as_mut().set_transfer_error(QString::from(
                "Queue is still saving. Please retry after the current changes finish.",
            ));
            return false;
        }
        true
    }

    pub(super) fn write_jobs(
        self: Pin<&mut Self>,
        edit: impl FnOnce(&mut Vec<Job>) -> Result<()> + Send + 'static,
    ) {
        self.persist(
            move |store| store.edit(edit),
            |object, result| object.after_job_edit(result),
        );
    }
    pub(super) fn persist<T: Send + 'static>(
        mut self: Pin<&mut Self>,
        change: impl FnOnce(&Store) -> Result<T> + Send + 'static,
        acknowledged: impl FnOnce(Pin<&mut Self>, Result<T>) + Send + 'static,
    ) {
        if self.as_mut().accepts_write() {
            self.persist_reserved(change, acknowledged);
        }
    }

    pub(super) fn persist_reserved<T: Send + 'static>(
        mut self: Pin<&mut Self>,
        change: impl FnOnce(&Store) -> Result<T> + Send + 'static,
        acknowledged: impl FnOnce(Pin<&mut Self>, Result<T>) + Send + 'static,
    ) {
        let Ok(store) = self.rust().transfers.store().cloned() else {
            return;
        };
        let thread = self.qt_thread();
        let submitted = self.as_mut().rust_mut().transfers.writer.submit(move || {
            let result = change(&store);
            let _ = thread.queue(move |mut object| {
                object.as_mut().rust_mut().transfers.pending_writes -= 1;
                acknowledged(object.as_mut(), result);
                if object.rust().transfers.pending_writes == 0 {
                    object.as_mut().set_queue_saving(false);
                    if object.rust().transfers.completion_deferred {
                        object.check_queue_finished();
                    }
                }
            });
        });
        if let Err(error) = submitted {
            self.storage_error(error);
            return;
        }
        self.as_mut().rust_mut().transfers.pending_writes += 1;
        self.set_queue_saving(true);
    }
}
#[test]
fn slow_persistence_does_not_block_submit_and_preserves_order() {
    let mut writer = Writer::default();
    let (release, gate) = mpsc::channel();
    let (done, results) = mpsc::channel();
    let first = done.clone();
    writer
        .submit(move || {
            gate.recv().unwrap();
            first.send(1).unwrap();
        })
        .unwrap();
    writer.submit(move || done.send(2).unwrap()).unwrap();
    assert!(results.try_recv().is_err());
    release.send(()).unwrap();
    assert_eq!(results.recv().unwrap(), 1);
    assert_eq!(results.recv().unwrap(), 2);
}

#[test]
fn full_writer_rejects_immediately_and_recovers() {
    let mut writer = Writer::default();
    let (release, gate) = mpsc::channel();
    let (started, waiting) = mpsc::channel();
    writer
        .submit(move || {
            started.send(()).unwrap();
            gate.recv().unwrap();
        })
        .unwrap();
    waiting.recv().unwrap();
    let (done, drained) = mpsc::channel();
    for _ in 0..CAPACITY {
        let done = done.clone();
        writer.submit(move || done.send(()).unwrap()).unwrap();
    }
    assert!(writer.submit(|| {}).is_err());
    release.send(()).unwrap();
    for _ in 0..CAPACITY {
        drained.recv().unwrap();
    }
    writer.submit(|| {}).unwrap();
}
