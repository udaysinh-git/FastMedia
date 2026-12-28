//! The body of a request that sends a file. The file is read on the thread that waits, and the
//! network takes the pieces at its own speed.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use fm_core::{Cancel, VfsError, VfsErrorKind, tune};
use fm_vfs::Upload;
use http_body::{Frame, SizeHint};
use tokio::sync::mpsc::{Receiver, channel};

use crate::runtime::run;

const PIECE: usize = 256 << 10;
/// Pieces that wait for the network.
const AHEAD: usize = 4;
const LOOK: Duration = Duration::from_millis(500);
/// Something else ends every upload before.
const LONGEST: Duration = Duration::from_secs(7 * 24 * 3600);

struct Pieces {
    head: Bytes,
    tail: Bytes,
    inbox: Receiver<Bytes>,
    left: Arc<AtomicU64>,
}

impl Pieces {
    fn left(&self) -> u64 {
        self.left.load(Ordering::Relaxed)
    }
}

impl http_body::Body for Pieces {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if !self.head.is_empty() {
            return Poll::Ready(Some(Ok(Frame::data(std::mem::take(&mut self.head)))));
        }
        if self.left() == 0 {
            let tail = std::mem::take(&mut self.tail);
            return Poll::Ready((!tail.is_empty()).then(|| Ok(Frame::data(tail))));
        }
        match self.inbox.poll_recv(cx) {
            Poll::Ready(Some(piece)) => {
                self.left.fetch_sub(piece.len() as u64, Ordering::Relaxed);
                Poll::Ready(Some(Ok(Frame::data(piece))))
            }
            // The file has ended too early, or nobody wants it any more.
            Poll::Ready(None) => Poll::Ready(Some(Err(std::io::ErrorKind::UnexpectedEof.into()))),
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.left() == 0 && self.head.is_empty() && self.tail.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left() + (self.head.len() + self.tail.len()) as u64)
    }
}

/// Runs `request` with the file as its body, and tells how much of it has gone out. A line that
/// takes nothing for a while ends it. The request has a thread of its own, because the file can
/// come from another server.
pub(crate) fn send<F>(
    upload: &Upload<'_>,
    cancel: &Cancel,
    sent: &mut dyn FnMut(u64),
    request: impl FnOnce(reqwest::Body) -> F + Send,
) -> Result<(), VfsError>
where
    F: Future<Output = Result<(), VfsError>>,
{
    send_between(upload, (Bytes::new(), Bytes::new()), cancel, sent, request)
}

/// The same with something before the file and after it, for a server that wants a form.
pub(crate) fn send_between<F>(
    upload: &Upload<'_>,
    (head, tail): (Bytes, Bytes),
    cancel: &Cancel,
    sent: &mut dyn FnMut(u64),
    request: impl FnOnce(reqwest::Body) -> F + Send,
) -> Result<(), VfsError>
where
    F: Future<Output = Result<(), VfsError>>,
{
    let (outbox, inbox) = channel(AHEAD);
    let left = Arc::new(AtomicU64::new(upload.size));
    let body = Pieces {
        head,
        tail,
        inbox,
        left: Arc::clone(&left),
    };
    thread::scope(|scope| {
        let work = scope.spawn(move || {
            run(cancel, LONGEST, async {
                tokio::select! {
                    result = request(reqwest::Body::wrap(body)) => result,
                    () = stuck(&left) => Err(VfsErrorKind::TimedOut.into()),
                }
            })
        });
        let mut offset = 0;
        let mut failure = None;
        while offset < upload.size {
            let len = (upload.size - offset).min(PIECE as u64) as usize;
            let mut piece = vec![0; len];
            if let Err(error) = upload.read(offset, &mut piece, cancel) {
                failure = Some(error);
                break;
            }
            // The request is over, and its answer says why.
            if outbox.blocking_send(piece.into()).is_err() {
                break;
            }
            offset += len as u64;
            sent(offset);
        }
        drop(outbox);
        let result = work
            .join()
            .unwrap_or_else(|_| Err(VfsErrorKind::Other.into()));
        failure.map_or(result, Err)
    })
}

/// Ends when nothing moves any more.
async fn stuck(left: &AtomicU64) {
    let patience = 3 * tune::ANSWER_SECONDS.seconds();
    let (mut last, mut moved) = (u64::MAX, Instant::now());
    loop {
        let now = left.load(Ordering::Relaxed);
        if now != last {
            (last, moved) = (now, Instant::now());
        }
        // The server may need time to store what it has got.
        let patience = if now == 0 { 10 * patience } else { patience };
        if moved.elapsed() > patience {
            return;
        }
        tokio::time::sleep(LOOK).await;
    }
}
