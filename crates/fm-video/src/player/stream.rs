//! Files that are not on a local disk, read for mpv.

use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{ByteSource, Cancel, Retry, VfsError, VfsErrorKind, tune};
use fm_mpv_sys::Stream;

use super::Shared;

/// Between two tries to reach a server that has gone.
const AGAIN: Duration = Duration::from_secs(2);
/// Between two looks at the cancel token.
const LOOK: Duration = Duration::from_millis(50);

/// A file that mpv reads through [`super::PROTOCOL`].
struct Reader {
    source: Arc<dyn ByteSource>,
    cancel: Cancel,
    /// Of the film. `None` for a file beside it, which does without.
    film: Option<(Weak<Shared>, u64)>,
}

impl Reader {
    /// mpv would end the film at the first failure. So this one waits for a server that comes back,
    /// while mpv plays what it has.
    fn patiently(&self, offset: u64, buf: &mut [u8]) -> Result<usize, VfsError> {
        let start = Instant::now();
        loop {
            let error = match self.source.read_at(offset, buf, &self.cancel) {
                Err(error) => error,
                result => return result,
            };
            let may_come_back = matches!(error.kind.retry(), Retry::Soon | Retry::AfterReconnect);
            let limit = tune::VIDEO_RETRY.seconds() * 60;
            if !may_come_back || self.film.is_none() || start.elapsed() >= limit {
                return Err(error);
            }
            tracing::debug!(%error, "a film waits for its server");
            let next = Instant::now() + AGAIN;
            while Instant::now() < next {
                if self.cancel.is_cancelled() {
                    return Err(VfsErrorKind::Cancelled.into());
                }
                thread::sleep(LOOK);
            }
        }
    }
}

impl Stream for Reader {
    fn size(&self) -> Option<u64> {
        self.source.len()
    }

    fn read(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        match self.patiently(offset, buf) {
            Ok(count) => Some(count),
            Err(error) if error.kind == VfsErrorKind::Cancelled => None,
            Err(error) => {
                tracing::warn!(%error, "a film cannot be read");
                if let Some((shared, serial)) = &self.film
                    && let Some(shared) = shared.upgrade()
                {
                    // mpv takes a failure for the end of the film.
                    shared.update(*serial, |playback| playback.lost = true);
                }
                None
            }
        }
    }

    fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// For [`super::PROTOCOL`]. A file that was followed by another one is not opened any more.
pub(super) fn open_source(shared: &Weak<Shared>, address: &str) -> Option<Box<dyn Stream>> {
    let all = shared.upgrade()?;
    let state = all.lock();
    let mut sources = state.sources.iter();
    let (_, open) = sources.find(|(name, _)| name == address.as_bytes())?;
    let open = Arc::clone(open);
    let is_film = address.matches('/').count() == 2;
    let film = is_film.then(|| (Weak::clone(shared), state.serial));
    drop(state);
    drop(all);
    let cancel = Cancel::new();
    match open(&cancel) {
        Ok(source) => Some(Box::new(Reader {
            source,
            cancel,
            film,
        })),
        Err(error) => {
            tracing::warn!(%error, "a film cannot be opened");
            None
        }
    }
}
