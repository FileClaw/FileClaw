// A server whose disk takes its time, on simulated time: nothing here really waits.
use super::*;
use russh_sftp::protocol::{Attrs, Data, Handle, Packet, SftpHandle, Status, Version};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::time::{Instant, sleep};

const SIZE: usize = 3 * 1024 * 1024;
const NEVER: Duration = Duration::from_secs(1_000_000);

#[derive(Clone, Copy, PartialEq)]
enum Request {
    Read,
    Sync,
}

/// An in-memory server that answers its requests one by one, as OpenSSH does.
#[derive(Clone)]
struct Server {
    files: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>>,
    /// The request that wakes the disk, and how long that takes.
    asleep: Arc<Mutex<Option<(Request, Duration)>>>,
}

impl Server {
    fn new(request: Request, takes: Duration) -> Self {
        Self {
            files: Arc::default(),
            asleep: Arc::new(Mutex::new(Some((request, takes)))),
        }
    }

    async fn session(&self) -> Result<SftpSession> {
        let (client, server) = tokio::io::duplex(128 * 1024);
        tokio::spawn(russh_sftp::server::run(server, self.clone()));
        let config = crate::transfer_config(Duration::from_millis(1));
        Ok(SftpSession::new_with_config(client, config).await?)
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path.as_bytes()).cloned()
    }

    fn names(&self) -> usize {
        self.files.lock().unwrap().len()
    }

    async fn disk(&self, request: Request) {
        let takes = {
            let mut asleep = self.asleep.lock().unwrap();
            asleep.take_if(|(wakes, _)| *wakes == request)
        };
        if let Some((_, takes)) = takes {
            sleep(takes).await;
        }
    }

    fn attrs(&self, id: u32, path: &[u8]) -> Result<Attrs, StatusCode> {
        let files = self.files.lock().unwrap();
        let file = files.get(path).ok_or(StatusCode::NoSuchFile)?;
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(0o100600);
        attrs.size = Some(file.len() as u64);
        attrs.mtime = Some(1);
        Ok(Attrs { id, attrs })
    }
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

impl russh_sftp::server::Handler for Server {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        let mut version = Version::new();
        let sync = ("fsync@openssh.com".to_owned(), "1".to_owned());
        version.extensions.extend([sync]);
        Ok(version)
    }

    async fn open(
        &mut self,
        id: u32,
        path: RemotePath,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        if flags.contains(OpenFlags::CREATE) {
            let mut files = self.files.lock().unwrap();
            files.insert(path.as_bytes().to_vec(), Vec::new());
        }
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        let mut files = self.files.lock().unwrap();
        let file = files.get_mut(handle.as_ref()).ok_or(StatusCode::Failure)?;
        assert_eq!(file.len(), offset as usize);
        file.extend(data);
        Ok(ok(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        self.disk(Request::Read).await;
        let files = self.files.lock().unwrap();
        let file = files.get(handle.as_ref()).ok_or(StatusCode::Failure)?;
        let start = file.len().min(offset as usize);
        let end = file.len().min(start + len as usize);
        if start == end {
            return Err(StatusCode::Eof);
        }
        Ok(Data {
            id,
            data: file[start..end].to_vec(),
        })
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        _: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        assert_eq!(request, "fsync@openssh.com");
        self.disk(Request::Sync).await;
        Ok(ok(id).into())
    }

    async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
        Ok(ok(id))
    }

    async fn lstat(&mut self, id: u32, path: RemotePath) -> Result<Attrs, StatusCode> {
        self.attrs(id, path.as_bytes())
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        self.attrs(id, handle.as_ref())
    }

    async fn rename(
        &mut self,
        id: u32,
        from: RemotePath,
        to: RemotePath,
    ) -> Result<Status, StatusCode> {
        let mut files = self.files.lock().unwrap();
        let file = files.remove(from.as_bytes()).ok_or(StatusCode::Failure)?;
        files.insert(to.as_bytes().to_vec(), file);
        Ok(ok(id))
    }

    async fn remove(&mut self, id: u32, path: RemotePath) -> Result<Status, StatusCode> {
        let mut files = self.files.lock().unwrap();
        files.remove(path.as_bytes()).ok_or(StatusCode::Failure)?;
        Ok(ok(id))
    }
}

fn content() -> Vec<u8> {
    (0..SIZE).map(|i| (i % 251) as u8).collect()
}

/// A local file with [`content`], and a control that counts what it records.
fn source() -> Result<(
    tempfile::TempDir,
    PathBuf,
    TransferControl,
    Arc<Mutex<usize>>,
)> {
    let work = tempfile::tempdir()?;
    let source = work.path().join("source");
    std::fs::write(&source, content())?;
    let events = Arc::<Mutex<usize>>::default();
    let count = events.clone();
    let control = TransferControl::with_journal(move |_| {
        *count.lock().unwrap() += 1;
        Ok(())
    });
    Ok((work, source, control, events))
}

#[tokio::test(start_paused = true)]
async fn transfers_wait_for_a_disk_to_wake() -> Result<()> {
    let nap = Duration::from_secs(90);
    let (work, source, control, _) = source()?;

    let server = Server::new(Request::Sync, nap);
    let sftp = server.session().await?;
    let started = Instant::now();
    let policy = DestinationPolicy::KeepExisting;
    upload_file(&sftp, &source, &"/file".into(), policy, &control).await?;
    assert!(started.elapsed() >= nap);
    assert!(server.file("/file") == Some(content()));
    assert_eq!(server.names(), 1);

    *server.asleep.lock().unwrap() = Some((Request::Read, nap));
    let started = Instant::now();
    let target = work.path().join("target");
    let control = TransferControl::with_journal(|_| Ok(()));
    download_file(&sftp, &"/file".into(), &target, policy, &control).await?;
    assert!(started.elapsed() >= nap);
    assert!(std::fs::read(&target)? == content());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_upload_tidies_up_once_the_disk_is_awake() -> Result<()> {
    let server = Server::new(Request::Sync, Duration::from_secs(90));
    let (_work, source, control, events) = source()?;
    let sftp = server.session().await?;
    let running = control.clone();
    let upload = tokio::spawn(async move {
        let policy = DestinationPolicy::KeepExisting;
        upload_file(&sftp, &source, &"/file".into(), policy, &running).await
    });
    sleep(Duration::from_secs(10)).await;
    assert_eq!(server.names(), 1, "the incomplete file");
    let recorded = *events.lock().unwrap();

    let started = Instant::now();
    assert!(control.cancel());
    control.cancel_overdue().await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!upload.is_finished());

    let error = upload.await?.unwrap_err();
    assert!(matches!(
        error.downcast_ref(),
        Some(TransferIssue::Cancelled)
    ));
    assert!(started.elapsed() >= Duration::from_secs(75));
    assert_eq!(server.names(), 0, "nothing is left on the server");
    // The job may be running again by now, with records of its own.
    assert_eq!(*events.lock().unwrap(), recorded);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_fails_the_upload_in_the_end() -> Result<()> {
    let server = Server::new(Request::Sync, NEVER);
    let (_work, source, control, _) = source()?;
    let sftp = server.session().await?;
    let started = Instant::now();
    let policy = DestinationPolicy::KeepExisting;
    let error = upload_file(&sftp, &source, &"/file".into(), policy, &control)
        .await
        .unwrap_err();
    let message = crate::error_message(&error);
    assert!(
        message.contains("The server stopped answering"),
        "{message}"
    );
    // Tidying up does not wait as long again for each reply.
    let late = started.elapsed() - crate::TRANSFER_REPLY_LIMIT;
    assert!(late < Duration::from_secs(30), "{late:?}");
    Ok(())
}
