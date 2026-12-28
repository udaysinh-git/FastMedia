//! Files that are not on a local disk, read for mpv.

use std::sync::Arc;

use fm_core::{ByteSource, Cancel};
use fm_mpv_sys::Stream;

use super::Shared;

/// A file that mpv reads through [`super::PROTOCOL`].
struct Reader {
    source: Arc<dyn ByteSource>,
    cancel: Cancel,
}

impl Stream for Reader {
    fn size(&self) -> Option<u64> {
        self.source.len()
    }

    fn read(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        let result = self.source.read_at(offset, buf, &self.cancel);
        result
            .inspect_err(|error| tracing::warn!(%error, "a film cannot be read"))
            .ok()
    }

    fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// For [`super::PROTOCOL`]. A file that was followed by another one is not opened any more.
pub(super) fn open_source(shared: &Shared, address: &str) -> Option<Box<dyn Stream>> {
    let source = shared.lock().source.clone();
    let (_, open) = source.filter(|(name, _)| name == address.as_bytes())?;
    let cancel = Cancel::new();
    match open(&cancel) {
        Ok(source) => Some(Box::new(Reader { source, cancel })),
        Err(error) => {
            tracing::warn!(%error, "a film cannot be opened");
            None
        }
    }
}
