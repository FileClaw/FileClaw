// An independent in-memory SFTP server, sharing a backing file between
// connections. Faults affect only the additional handle.
use super::*;
use russh_sftp::protocol::{Attrs, Data, Handle, Status};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fault {
    None,
    Exclusive,
    Append,
    WrongView,
    NoRead,
    Quota,
    Delayed,
    Close,
}

#[derive(Clone)]
struct Server {
    fault: Fault,
    file: Arc<Mutex<Vec<u8>>>,
    answered: Arc<AtomicUsize>,
}
fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}
impl Server {
    fn new(fault: Fault) -> Self {
        Self {
            fault,
            file: Arc::default(),
            answered: Arc::default(),
        }
    }
    fn client(&self) -> tokio::io::DuplexStream {
        let (client, server) = tokio::io::duplex(128 * 1024);
        tokio::spawn(russh_sftp::server::run(server, self.clone()));
        client
    }
    async fn transport(&self) -> Result<Transport> {
        let raw = Arc::new(RawSftpSession::new(self.client()));
        raw.init().await?;
        Ok((raw, None))
    }
    fn attrs(&self, id: u32) -> Attrs {
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(0o100600);
        attrs.size = Some(self.file.lock().unwrap().len() as u64);
        Attrs { id, attrs }
    }
}
impl russh_sftp::server::Handler for Server {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }
    async fn open(
        &mut self,
        id: u32,
        path: RemotePath,
        _: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        if self.fault == Fault::Exclusive {
            return Err(StatusCode::Failure);
        }
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }
    async fn fstat(&mut self, id: u32, _: SftpHandle) -> Result<Attrs, StatusCode> {
        Ok(self.attrs(id))
    }
    async fn lstat(&mut self, id: u32, _: RemotePath) -> Result<Attrs, StatusCode> {
        Ok(self.attrs(id))
    }
    async fn write(
        &mut self,
        id: u32,
        _: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        if self.fault == Fault::Delayed && offset == 32768 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.answered.fetch_add(1, Ordering::Relaxed);
        if self.fault == Fault::Quota || (self.fault == Fault::Delayed && offset == 32768) {
            return Err(StatusCode::Failure);
        }
        let mut file = self.file.lock().unwrap();
        let pos = if self.fault == Fault::Append {
            file.len()
        } else {
            offset as usize
        };
        let end = pos + data.len();
        if end > file.len() {
            file.resize(end, 0);
        }
        file[pos..end].copy_from_slice(&data);
        Ok(ok(id))
    }
    async fn read(
        &mut self,
        id: u32,
        _: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        if self.fault == Fault::NoRead {
            return Err(StatusCode::PermissionDenied);
        }
        let file = self.file.lock().unwrap();
        let mut data = file
            .iter()
            .skip(offset as usize)
            .take(len as usize)
            .copied()
            .collect::<Vec<_>>();
        if self.fault == Fault::WrongView {
            data.fill(0)
        }
        Ok(Data { id, data })
    }
    async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
        if self.fault == Fault::Close {
            return Err(StatusCode::Failure);
        }
        Ok(ok(id))
    }
}

#[tokio::test]
async fn probe_requires_shared_random_access_and_clean_closes() -> Result<()> {
    for fault in [
        Fault::None,
        Fault::Exclusive,
        Fault::Append,
        Fault::WrongView,
        Fault::NoRead,
        Fault::Close,
    ] {
        let primary = Server::new(Fault::None);
        let helper = Server {
            fault,
            ..primary.clone()
        };
        let session = SftpSession::new(primary.client()).await?;
        let path = RemotePath::from("probe");
        let mut owner = session.create(&path).await?;
        let result = probe(
            vec![primary.transport().await?, helper.transport().await?],
            &path,
            &mut owner,
        )
        .await;
        owner.shutdown().await?;
        assert_eq!(
            result.is_ok(),
            fault == Fault::None,
            "{fault:?}: {:?}",
            result.err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn failed_pipeline_drains_all_issued_requests() -> Result<()> {
    for fault in [Fault::Quota, Fault::Delayed, Fault::Close] {
        let server = Server::new(fault);
        let marker = Uuid::new_v4();
        server.file.lock().unwrap().extend(marker.as_bytes());
        let pool = open_writers(
            vec![server.transport().await?],
            &"partial".into(),
            marker.as_bytes(),
            false,
        )
        .await?;
        let file = Arc::new(tempfile::tempfile()?);
        file.set_len(MIB)?;
        let identity = local_metadata(&file.metadata()?);
        let control = TransferControl::with_journal(|_| Ok(()));
        let mut checks = Checkpoints::prepare(
            &mut std::io::Cursor::new(Vec::new()),
            Some(identity),
            vec![],
            &control,
        )
        .await?
        .unwrap();
        let map = RangeMap {
            version: 1,
            length: MIB,
            device: 0,
            inode: 0,
            completed: Default::default(),
        };
        let work = ranges(&map, MIB, false);
        checks.record.ranges = Some(Box::new(map));
        assert!(
            process(None, pool, work, file, &control, identity, &mut checks)
                .await
                .is_err()
        );
        assert_eq!(server.answered.load(Ordering::Relaxed), 32);
        assert!(!control.is_publishing());
        if fault != Fault::Close {
            assert_eq!(checks.offset(), 0)
        }
    }
    Ok(())
}

#[tokio::test]
async fn lost_rename_reply_is_never_retried() -> Result<()> {
    // Terminate the transport after receiving SSH_FXP_RENAME, before
    // sending status. A successful rename is indistinguishable from failure.
    let (client, mut server) = tokio::io::duplex(1024);
    let peer = tokio::spawn(async move {
        let mut frame = [0; 1024];
        let len = server.read_u32().await? as usize;
        server.read_exact(&mut frame[..len]).await?;
        assert_eq!(frame[0], 1); // SSH_FXP_INIT
        server.write_all(&[0, 0, 0, 5, 2, 0, 0, 0, 3]).await?; // SSH_FXP_VERSION v3
        let len = server.read_u32().await? as usize;
        server.read_exact(&mut frame[..len]).await?;
        assert_eq!(frame[0], 18); // SSH_FXP_RENAME
        Ok::<(), std::io::Error>(())
    });
    let session = SftpSession::new(client).await?;
    session.set_timeout(1);
    let error = publish_remote(
        &session,
        &"part".into(),
        &"final".into(),
        DestinationPolicy::KeepExisting,
    )
    .await
    .unwrap_err();
    peer.await??;
    assert!(matches!(
        error.downcast_ref(),
        Some(TransferIssue::PublicationUncertain { .. })
    ));
    Ok(())
}
