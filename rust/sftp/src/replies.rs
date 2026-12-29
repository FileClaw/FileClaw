//! Tells whether the server still owes replies on an SFTP channel, and for how long.
//!
//! A server whose disk is asleep answers nothing until the disk is up, while SSH below it
//! goes on answering keepalives. Such a server is waited for, and the wait is shown.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Instant;

/// The requests under way on one channel. Every SFTP request gets exactly one reply.
pub(crate) struct Replies(Mutex<Owed>);

struct Owed {
    count: i64,
    /// The last reply, or the first request since nothing was owed.
    since: Instant,
}

impl Default for Replies {
    fn default() -> Self {
        Self(Mutex::new(Owed {
            count: 0,
            since: Instant::now(),
        }))
    }
}

impl Replies {
    /// How long nothing has arrived, while a reply is owed.
    pub(crate) fn silence(&self) -> Option<Duration> {
        let owed = self.0.lock().unwrap();
        (owed.count > 0).then(|| owed.since.elapsed())
    }

    fn sent(&self, packets: i64) {
        let mut owed = self.0.lock().unwrap();
        if owed.count <= 0 {
            owed.since = Instant::now();
        }
        owed.count += packets;
    }

    fn received(&self, packets: i64) {
        let mut owed = self.0.lock().unwrap();
        // Part of a long reply also shows that the server is at work.
        owed.since = Instant::now();
        owed.count -= packets;
    }
}

/// Finds the ends of SFTP packets, each led by its length, in data split anywhere.
#[derive(Default)]
struct Packets {
    length: [u8; 4],
    read: usize,
    left: usize,
}

impl Packets {
    /// How many packets `data` completes.
    fn completed(&mut self, mut data: &[u8]) -> i64 {
        let mut completed = 0;
        while !data.is_empty() {
            if self.read < self.length.len() {
                let (length, rest) = data.split_at(data.len().min(self.length.len() - self.read));
                self.length[self.read..][..length.len()].copy_from_slice(length);
                self.read += length.len();
                data = rest;
                if self.read < self.length.len() {
                    break;
                }
                self.left = u32::from_be_bytes(self.length) as usize;
            }
            let skipped = self.left.min(data.len());
            self.left -= skipped;
            data = &data[skipped..];
            if self.left == 0 {
                self.read = 0;
                completed += 1;
            }
        }
        completed
    }
}

/// A channel's stream that keeps its [`Replies`] up to date.
pub(crate) struct Watched<S> {
    stream: S,
    replies: Arc<Replies>,
    requests: Packets,
    answers: Packets,
}

impl<S> Watched<S> {
    pub(crate) fn new(stream: S, replies: Arc<Replies>) -> Self {
        Self {
            stream,
            replies,
            requests: Packets::default(),
            answers: Packets::default(),
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        ready!(Pin::new(&mut this.stream).poll_read(cx, buf))?;
        let data = &buf.filled()[before..];
        if !data.is_empty() {
            this.replies.received(this.answers.completed(data));
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let written = ready!(Pin::new(&mut this.stream).poll_write(cx, buf))?;
        let packets = this.requests.completed(&buf[..written]);
        if packets > 0 {
            this.replies.sent(packets);
        }
        Poll::Ready(Ok(written))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn packets_are_counted_wherever_the_data_is_split() {
        // Bodies of 5, 0 and 300 bytes.
        let mut data = Vec::new();
        for length in [5_usize, 0, 300] {
            data.extend((length as u32).to_be_bytes());
            data.extend(vec![0xff; length]);
        }
        for size in 1..=data.len() {
            let mut packets = Packets::default();
            let counted: i64 = data.chunks(size).map(|part| packets.completed(part)).sum();
            assert_eq!(counted, 3, "in parts of {size}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_an_unanswered_request_counts_as_silence() -> io::Result<()> {
        let pause = |seconds| tokio::time::sleep(Duration::from_secs(seconds));
        let packet = [0, 0, 0, 1, 7];
        let (client, mut server) = tokio::io::duplex(1024);
        let replies = Arc::<Replies>::default();
        let mut client = Watched::new(client, replies.clone());
        pause(60).await;
        assert_eq!(replies.silence(), None, "nothing was asked");

        client.write_all(&packet).await?;
        client.write_all(&packet).await?;
        pause(7).await;
        assert_eq!(replies.silence(), Some(Duration::from_secs(7)));

        let mut buffer = [0; 5];
        server.write_all(&packet).await?;
        client.read_exact(&mut buffer).await?;
        pause(3).await;
        assert_eq!(replies.silence(), Some(Duration::from_secs(3)));

        server.write_all(&packet).await?;
        client.read_exact(&mut buffer).await?;
        pause(3).await;
        assert_eq!(replies.silence(), None, "everything was answered");
        Ok(())
    }
}
