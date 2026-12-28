//! Changes over SFTP. A file goes up under a name of ours and gets its own when it is whole.

use std::sync::Arc;
use std::time::Duration;

use fm_core::{Cancel, Location, SourceKey, VPath, Version, VfsError, VfsErrorKind};
use fm_vfs::{RemoteWrite, Upload};
use russh_sftp::client::RawSftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio::task::JoinSet;

use super::{Open, PAGES, PIECE, Sftp, entries, lost_task, on_server, sftp_error};

/// Sent with one request, and the step in which an upload goes on after a break.
const STEP: u64 = 4 << 20;
const ABANDON: Duration = Duration::from_secs(5);
/// Writes on their way at the same time.
const WRITES: usize = 64;

/// Tells a name that is taken from other failures, for which SFTP has only one word.
async fn taken(raw: &RawSftpSession, path: &VPath, error: VfsError) -> VfsError {
    if error.kind == VfsErrorKind::Other && raw.lstat(on_server(path)).await.is_ok() {
        VfsErrorKind::AlreadyExists.into()
    } else {
        error
    }
}

fn next_to(path: &VPath, name: &str) -> VPath {
    let bytes = path.as_bytes();
    let end = bytes
        .iter()
        .rposition(|byte| *byte == b'/')
        .map_or(0, |at| at + 1);
    VPath::remote([&bytes[..end], name.as_bytes()].concat())
}

impl Sftp {
    /// The same name for the same file, so that a later upload finds it.
    fn part(&self, upload: &Upload<'_>) -> VPath {
        let to = Location {
            place: self.place,
            path: upload.to.clone(),
            member: None,
        };
        let version = Version {
            size: Some(upload.size),
            mtime_ns: upload.mtime_ns,
            etag: None,
        };
        let key = SourceKey::new(b"upload", &to, &version);
        let name: String = key.0[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        next_to(upload.to, &format!(".fastmedia-{name}.part"))
    }

    /// Bytes of an earlier try that can stay.
    fn there(&self, part: &VPath, size: u64, cancel: &Cancel) -> Result<u64, VfsError> {
        let result = self.with(part, cancel, async |raw| {
            let about = raw.lstat(on_server(part)).await.map_err(sftp_error)?;
            Ok(about.attrs.size.unwrap_or_default())
        });
        match result {
            Ok(there) if there <= size => Ok(there / STEP * STEP),
            Ok(_) => Ok(0),
            Err(error) if error.kind == VfsErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn write(
        &self,
        part: &VPath,
        offset: u64,
        bytes: &[u8],
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        self.with(part, cancel, async |raw| {
            let flags = OpenFlags::WRITE | OpenFlags::CREATE;
            let handle = raw.open(on_server(part), flags, FileAttributes::empty());
            let open = Open {
                raw: Arc::clone(&raw),
                handle: handle.await.map_err(sftp_error)?.handle,
            };
            let mut pieces = bytes.chunks(PIECE as usize).enumerate();
            let mut asked = JoinSet::new();
            loop {
                while asked.len() < WRITES
                    && let Some((index, piece)) = pieces.next()
                {
                    let (raw, handle) = (Arc::clone(&raw), open.handle.clone());
                    let at = offset + index as u64 * u64::from(PIECE);
                    let piece = piece.to_vec();
                    asked.spawn(async move { raw.write(handle, at, piece).await });
                }
                let Some(answer) = asked.join_next().await else {
                    return Ok(());
                };
                answer.map_err(lost_task)?.map_err(sftp_error)?;
            }
        })
    }

    /// Gives the part its name.
    fn settle(&self, part: &VPath, upload: &Upload<'_>, cancel: &Cancel) -> Result<(), VfsError> {
        self.with(upload.to, cancel, async |raw| {
            if let Some(mtime) = upload.mtime_ns {
                let mtime = u32::try_from(mtime.div_euclid(1_000_000_000)).ok();
                let about = FileAttributes {
                    atime: mtime,
                    mtime,
                    ..FileAttributes::empty()
                };
                if let Err(error) = raw.setstat(on_server(part), about).await {
                    tracing::debug!(%error, "a file on a server has the date of today");
                }
            }
            let (from, to) = (on_server(part), on_server(upload.to));
            if upload.replace {
                // In one step where the server knows how, and else in two.
                let mut data = Vec::new();
                for path in [&from, &to] {
                    data.extend((path.len() as u32).to_be_bytes());
                    data.extend(path);
                }
                let swapped = raw.extended("posix-rename@openssh.com", data).await;
                if let Ok(russh_sftp::protocol::Packet::Status(status)) = swapped
                    && status.status_code == russh_sftp::protocol::StatusCode::Ok
                {
                    return Ok(());
                }
                raw.remove(to.clone()).await.map_err(sftp_error)?;
            }
            match raw.rename(from, to).await {
                Ok(_) => Ok(()),
                Err(error) => Err(taken(&raw, upload.to, sftp_error(error)).await),
            }
        })
    }

    fn unlink(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.with(path, cancel, async |raw| {
            raw.remove(on_server(path)).await.map_err(sftp_error)?;
            Ok(())
        })
    }

    /// Never follows a link.
    fn is_folder(&self, path: &VPath, cancel: &Cancel) -> Result<bool, VfsError> {
        self.with(path, cancel, async |raw| {
            let about = raw.lstat(on_server(path)).await.map_err(sftp_error)?;
            Ok(about.attrs.is_dir())
        })
    }

    fn remove_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        let inside = self.with(path, cancel, async |raw| {
            entries(raw, on_server(path), PAGES).await
        })?;
        for entry in inside {
            let mut below = path.as_bytes().to_vec();
            if !below.ends_with(b"/") {
                below.push(b'/');
            }
            match &entry.name {
                fm_vfs::Name::Text(name) => below.extend(name.as_bytes()),
                fm_vfs::Name::Bytes(name) => below.extend(name),
                fm_vfs::Name::Native(_) => continue,
            }
            let below = VPath::remote(below);
            let is_link = entry.stat.flags.contains(fm_core::EntryFlags::SYMLINK);
            if entry.stat.kind == fm_core::MediaKind::Folder && !is_link {
                self.remove_folder(&below, cancel)?;
            } else {
                self.unlink(&below, cancel)?;
            }
        }
        self.with(path, cancel, async |raw| {
            raw.rmdir(on_server(path)).await.map_err(sftp_error)?;
            Ok(())
        })
    }
}

impl RemoteWrite for Sftp {
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.with(path, cancel, async |raw| {
            match raw.mkdir(on_server(path), FileAttributes::empty()).await {
                Ok(_) => Ok(()),
                Err(error) => Err(taken(&raw, path, sftp_error(error)).await),
            }
        })
    }

    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.with(from, cancel, async |raw| {
            // Some servers would replace it.
            if raw.lstat(on_server(to)).await.is_ok() {
                return Err(VfsErrorKind::AlreadyExists.into());
            }
            raw.rename(on_server(from), on_server(to))
                .await
                .map_err(sftp_error)?;
            Ok(())
        })
    }

    fn remove(&self, path: &VPath, _: bool, cancel: &Cancel) -> Result<(), VfsError> {
        if self.is_folder(path, cancel)? {
            self.remove_folder(path, cancel)
        } else {
            self.unlink(path, cancel)
        }
    }

    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        let part = self.part(upload);
        let mut offset = self.there(&part, upload.size, cancel)?;
        sent(offset);
        let mut bytes = vec![0; STEP.min(upload.size) as usize];
        // An empty file needs one step too.
        loop {
            let len = STEP.min(upload.size - offset) as usize;
            upload.read(offset, &mut bytes[..len], cancel)?;
            self.write(&part, offset, &bytes[..len], cancel)?;
            offset += len as u64;
            sent(offset);
            if offset >= upload.size {
                break;
            }
        }
        self.settle(&part, upload, cancel)?;
        Ok(upload.to.clone())
    }

    fn abandon(&self, upload: &Upload<'_>) {
        // The user waits for the end of the operation, so this may not take long.
        let cancel = Cancel::new();
        let part = self.part(upload);
        let gone = self.with(&part, &cancel, async |raw| {
            let gone = raw.remove(on_server(&part));
            let gone = tokio::time::timeout(ABANDON, gone).await;
            gone.map_err(|_| VfsErrorKind::TimedOut)?
                .map_err(sftp_error)?;
            Ok(())
        });
        if let Err(error) = gone {
            tracing::debug!(%error, "a part of an upload stays on the server");
        }
    }
}
