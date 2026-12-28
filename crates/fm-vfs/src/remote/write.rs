//! Changes to the files of a server.

use fm_core::{ByteSource, Cancel, VPath, VfsError, VfsErrorKind};

/// What a protocol can change on its server. All calls block and end soon after their `cancel`
/// fires. Nothing that exists is replaced unless the caller says so: then the error is
/// `AlreadyExists`. A refusal in the words of the server is a `Cause::Said`.
pub trait RemoteWrite: Send + Sync {
    /// The folder around it has to be there.
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError>;

    /// Another name, or another place on the same server.
    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError>;

    /// For good. A folder goes with everything in it.
    fn remove(&self, path: &VPath, is_folder: bool, cancel: &Cancel) -> Result<(), VfsError>;

    /// A copy that the server makes itself. `Unsupported` when it cannot.
    fn copy(&self, _from: &VPath, _to: &VPath, _cancel: &Cancel) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    /// Sends a file. It has its name on the server only when it is whole. After a failure the same
    /// call goes on where the last one has stopped, also after the program was started again.
    /// `sent` gets the number of bytes that the server has. Returns where the file is, which can
    /// be another name than the wanted one.
    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError>;

    /// Nobody goes on with an upload that has stopped, so what it left on the server can go.
    fn abandon(&self, _upload: &Upload<'_>) {}
}

pub struct Upload<'a> {
    pub to: &'a VPath,
    pub file: &'a dyn ByteSource,
    pub size: u64,
    pub mtime_ns: Option<i64>,
    /// The user has agreed that a file with this name goes.
    pub replace: bool,
}

impl Upload<'_> {
    /// Fills `buffer` from `offset` on. `Changed` when the file has become shorter.
    pub fn read(&self, offset: u64, buffer: &mut [u8], cancel: &Cancel) -> Result<(), VfsError> {
        let mut there = 0;
        while there < buffer.len() {
            if cancel.is_cancelled() {
                return Err(VfsErrorKind::Cancelled.into());
            }
            let at = offset + there as u64;
            let count = self.file.read_at(at, &mut buffer[there..], cancel)?;
            if count == 0 {
                return Err(VfsErrorKind::Changed.into());
            }
            there += count;
        }
        Ok(())
    }
}
