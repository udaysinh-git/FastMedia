//! Uploads and other changes. Files go up with up2k, the way of copyparty's own pages: the server
//! gets the hashes of all pieces and says which ones it does not have, so an upload that was cut
//! goes on with the missing pieces.

use std::time::Duration;

use bytes::Bytes;
use fm_core::{Cancel, VPath, VfsError, VfsErrorKind};
use fm_vfs::{NewShare, RemoteWrite, Share, Upload};
use reqwest::Method;
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha512};

use super::{Copyparty, limit};
use crate::http::failed;
use crate::runtime::run;

/// Times that the server is asked which pieces it lacks. Each time all of them are sent.
const ROUNDS: usize = 5;
/// The slowest line that an upload waits for, in bytes per second.
const SLOWEST: u64 = 16 << 10;
/// Bytes of a hash that count.
const HASH: usize = 33;

/// The hashes of the last file, since it takes long to read a large one again after a break.
pub(super) struct Hashed {
    to: VPath,
    size: u64,
    mtime_ns: Option<i64>,
    pieces: Vec<String>,
}

#[derive(Serialize)]
struct Offer<'a> {
    name: &'a str,
    size: u64,
    lmod: i64,
    hash: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    replace: Option<bool>,
}

#[derive(Deserialize)]
struct Wanted {
    /// The address of the folder.
    purl: String,
    name: String,
    wark: String,
    /// The pieces that the server does not have.
    hash: Vec<String>,
}

/// The size of the pieces, which both sides have to know. As in `up2k_chunksize`.
fn piece_size(size: u64) -> u64 {
    let mut piece = 1 << 20;
    let mut step = 512 << 10;
    loop {
        for factor in [1, 2] {
            let count = size.div_ceil(piece);
            if count <= 256 || piece >= 32 << 20 && count <= 4096 {
                return piece;
            }
            piece += step;
            step *= factor;
        }
    }
}

/// In the letters of base64 for addresses. The number of bytes is a multiple of three.
pub(super) fn letters(bytes: &[u8]) -> String {
    const ALL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::with_capacity(bytes.len() / 3 * 4);
    for three in bytes.chunks_exact(3) {
        let number = u32::from_be_bytes([0, three[0], three[1], three[2]]);
        for shift in [18, 12, 6, 0] {
            text.push(ALL[(number >> shift & 63) as usize].into());
        }
    }
    text
}

/// Folder and name. The name has to be text, since the server gets it in JSON.
fn split(path: &VPath) -> Result<(VPath, String), VfsError> {
    let bytes = path.as_bytes();
    let at = bytes.iter().rposition(|byte| *byte == b'/');
    let (folder, name) = match at {
        Some(at) => (&bytes[..at.max(1)], &bytes[at + 1..]),
        None => (&b"/"[..], bytes),
    };
    let name = std::str::from_utf8(name).map_err(|_| VfsErrorKind::NameNotAllowed)?;
    if name.is_empty() {
        return Err(VfsErrorKind::NameNotAllowed.into());
    }
    Ok((VPath::remote(folder), name.to_owned()))
}

impl Copyparty {
    fn folder_on_server(&self, folder: &VPath) -> String {
        let mut path = self.on_server(folder);
        if !path.ends_with('/') {
            path.push('/');
        }
        path
    }

    /// A request without a body that names a second place.
    fn order(
        &self,
        path: &VPath,
        order: &str,
        to: Option<&VPath>,
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        let mut at = format!("{}?{order}", self.on_server(path));
        if let Some(to) = to {
            at.push('=');
            // It stands in a query, where a few more characters mean something.
            let to = self.on_server(to);
            at.push_str(
                &to.replace('&', "%26")
                    .replace('+', "%2B")
                    .replace('=', "%3D"),
            );
        }
        self.with(path, cancel, |session| {
            // The server may have many files to go through.
            run(cancel, 10 * limit(), async {
                let request = session.http.patient(Method::POST, &at);
                self.answer(session, request).await.map(drop)
            })
        })
    }

    fn hashes(
        &self,
        upload: &Upload<'_>,
        piece: u64,
        cancel: &Cancel,
    ) -> Result<Vec<String>, VfsError> {
        let mut last = super::lock(&self.hashed);
        if let Some(last) = &*last
            && last.to == *upload.to
            && last.size == upload.size
            && last.mtime_ns == upload.mtime_ns
        {
            return Ok(last.pieces.clone());
        }
        let mut pieces = Vec::new();
        let mut buffer = vec![0; 1 << 20];
        let mut offset = 0;
        while offset < upload.size {
            let end = (offset + piece).min(upload.size);
            let mut hash = Sha512::new();
            while offset < end {
                let len = (end - offset).min(buffer.len() as u64) as usize;
                upload.read(offset, &mut buffer[..len], cancel)?;
                hash.update(&buffer[..len]);
                offset += len as u64;
            }
            pieces.push(letters(&hash.finalize()[..HASH]));
        }
        *last = Some(Hashed {
            to: upload.to.clone(),
            size: upload.size,
            mtime_ns: upload.mtime_ns,
            pieces: pieces.clone(),
        });
        Ok(pieces)
    }

    /// Tells the server about the file and hears what it lacks.
    fn offer(&self, at: &str, offer: &Offer<'_>, cancel: &Cancel) -> Result<Wanted, VfsError> {
        let text = serde_json::to_vec(offer).map_err(|_| VfsErrorKind::Other)?;
        self.with(&VPath::remote(at), cancel, |session| {
            run(cancel, 10 * limit(), async {
                let request = session.http.patient(Method::POST, at);
                let kind = HeaderValue::from_static("application/json");
                let request = request.header(CONTENT_TYPE, kind).body(text.clone());
                let reply = self.answer(session, request).await?;
                let text = reply.bytes().await.map_err(failed)?;
                serde_json::from_slice(&text).map_err(|error| {
                    tracing::debug!(%error, "the answer to an upload cannot be read");
                    VfsErrorKind::Protocol.into()
                })
            })
        })
    }

    fn piece(
        &self,
        wanted: &Wanted,
        hash: &str,
        bytes: &Bytes,
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        let time = limit() + Duration::from_secs(bytes.len() as u64 / SLOWEST);
        self.with(&VPath::remote(&*wanted.purl), cancel, |session| {
            run(cancel, time, async {
                let request = session.http.patient(Method::POST, &wanted.purl);
                let request = request
                    .header("X-Up2k-Hash", hash)
                    .header("X-Up2k-Wark", &wanted.wark)
                    .header(CONTENT_TYPE, "application/octet-stream")
                    .body(bytes.clone());
                self.answer(session, request).await.map(drop)
            })
        })
    }
}

impl RemoteWrite for Copyparty {
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        const EDGE: &str = "fastmedia-e5b1f7";
        let (folder, name) = split(path)?;
        let at = self.folder_on_server(&folder);
        let field = |field: &str, value: &str| {
            format!(
                "--{EDGE}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n"
            )
        };
        let form = format!(
            "{}{}--{EDGE}--\r\n",
            field("act", "mkdir"),
            field("name", &name)
        );
        self.with(path, cancel, |session| {
            run(cancel, limit(), async {
                let request = session.http.request(Method::POST, &at);
                let kind = format!("multipart/form-data; boundary={EDGE}");
                let request = request.header(CONTENT_TYPE, kind).body(form.clone());
                self.answer(session, request).await.map(drop)
            })
        })
    }

    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.order(from, "move", Some(to), cancel)
    }

    fn remove(&self, path: &VPath, _: bool, cancel: &Cancel) -> Result<(), VfsError> {
        self.order(path, "delete", None, cancel)
    }

    fn copy(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.order(from, "copy", Some(to), cancel)
    }

    fn share(&self, new: &NewShare<'_>, cancel: &Cancel) -> Result<Share, VfsError> {
        self.new_share(new, cancel)
    }

    fn shares(&self, cancel: &Cancel) -> Result<Vec<Share>, VfsError> {
        self.all_shares(cancel)
    }

    fn unshare(&self, key: &str, cancel: &Cancel) -> Result<(), VfsError> {
        self.end_share(key, cancel)
    }

    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        let (folder, name) = split(upload.to)?;
        let at = self.folder_on_server(&folder);
        let size = piece_size(upload.size);
        let pieces = self.hashes(upload, size, cancel)?;
        let offer = Offer {
            name: &name,
            size: upload.size,
            lmod: upload
                .mtime_ns
                .unwrap_or_default()
                .div_euclid(1_000_000_000),
            hash: &pieces,
            replace: upload.replace.then_some(true),
        };
        for _ in 0..ROUNDS {
            let mut wanted = self.offer(&at, &offer, cancel)?;
            if upload.replace && wanted.name != name && !wanted.hash.is_empty() {
                // This account may add files and not replace them.
                return Err(VfsErrorKind::PermissionDenied.into());
            }
            if wanted.hash.is_empty() {
                sent(upload.size);
                *super::lock(&self.hashed) = None;
                return Ok(fm_vfs::child(&folder, &wanted.name));
            }
            // It comes without the percent signs.
            wanted.purl = self.folder_on_server(&VPath::remote(&*wanted.purl));
            let lacks = std::mem::take(&mut wanted.hash);
            let lacks: std::collections::HashSet<&str> = lacks.iter().map(String::as_str).collect();
            let len = |index: usize| size.min(upload.size - index as u64 * size);
            let missing = pieces
                .iter()
                .enumerate()
                .filter(|(_, hash)| lacks.contains(hash.as_str()));
            let left: u64 = missing.clone().map(|(index, _)| len(index)).sum();
            let mut there = upload.size - left;
            sent(there);
            // Two pieces with the same contents are sent once.
            let mut gone = std::collections::HashSet::new();
            for (index, hash) in missing {
                if gone.insert(hash) {
                    let mut bytes = vec![0; len(index) as usize];
                    upload.read(index as u64 * size, &mut bytes, cancel)?;
                    self.piece(&wanted, hash, &bytes.into(), cancel)?;
                }
                there += len(index);
                sent(there);
            }
        }
        // The file has changed while it was sent.
        *super::lock(&self.hashed) = None;
        Err(VfsErrorKind::Changed.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_are_as_large_as_the_server_expects() {
        assert_eq!(piece_size(1), 1 << 20);
        assert_eq!(piece_size(256 << 20), 1 << 20);
        assert_eq!(piece_size((256 << 20) + 1), 3 << 19);
        assert_eq!(piece_size(1 << 30), 4 << 20);
        assert_eq!(piece_size(100 << 30), 32 << 20);
    }

    #[test]
    fn a_hash_is_written_in_letters() {
        assert_eq!(letters(&[0, 0, 0, 255, 255, 255]), "AAAA____");
        assert_eq!(letters(&[1; HASH]).len(), 44);
    }

    #[test]
    fn a_path_is_a_folder_and_a_name() {
        let parts = |path: &str| split(&VPath::remote(path)).unwrap();
        assert_eq!(parts("/a/b.jpg"), (VPath::remote("/a"), "b.jpg".into()));
        assert_eq!(parts("/b.jpg"), (VPath::remote("/"), "b.jpg".into()));
    }
}
