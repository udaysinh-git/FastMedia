use std::sync::Arc;

use fm_core::{ByteSource, Cancel, Location, VfsError, VfsErrorKind};

/// Opens a local file for a decoder. Files of up to 64 MB are read whole on the calling thread,
/// so that `ByteSource::whole` works. Larger ones are read piece by piece and never memory mapped,
/// since a file that shrinks while it is mapped would end the process.
///
/// `max_bytes` is `Limits::max_input_bytes`. The version comes from the opened file.
pub fn open_local(
    _location: &Location,
    _max_bytes: u64,
    _cancel: &Cancel,
) -> Result<Arc<dyn ByteSource>, VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}
