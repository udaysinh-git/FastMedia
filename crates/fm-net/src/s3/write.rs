//! Changes in the buckets.

use bytes::Bytes;
use fm_core::{Cancel, Cause, MediaKind, VPath, VfsError, VfsErrorKind};
use fm_vfs::{RemoteWrite, Upload};
use reqwest::Method;
use reqwest::header::ETAG;

use super::{Ask, S3, Session, limit, prefix, sign, split};
use crate::runtime::about;
use crate::xml::Node;

/// Larger files go up in parts, which are at least 5 MB on most services.
const PART: u64 = 8 << 20;
/// No upload has more than ten thousand.
const MOST_PARTS: u64 = 9_000;
/// The server copies at most 5 GB at once.
const COPY: u64 = 1 << 30;
const COPY_WHOLE: u64 = 4 << 30;

fn escape(text: &str) -> String {
    let text = text.replace('&', "&amp;");
    text.replace('<', "&lt;").replace('>', "&gt;")
}

/// The parts of an upload in the order of their numbers, which begin at 1.
fn list_of_parts(tags: &[String]) -> Bytes {
    let mut text = String::from("<CompleteMultipartUpload>");
    for (index, tag) in tags.iter().enumerate() {
        let (number, tag) = (index + 1, escape(tag));
        text.push_str(&format!(
            "<Part><PartNumber>{number}</PartNumber><ETag>{tag}</ETag></Part>"
        ));
    }
    text.push_str("</CompleteMultipartUpload>");
    text.into()
}

fn part_size(size: u64) -> u64 {
    PART.max(size.div_ceil(MOST_PARTS).next_multiple_of(1 << 20))
}

impl S3 {
    fn begun(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<(String, String), String>> {
        let uploads = self.uploads.lock();
        uploads.unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Files and folders lie in buckets, and nothing here makes or removes one of those.
    fn inside<'a>(&self, path: &'a VPath) -> Result<(&'a str, &'a str), VfsError> {
        match split(path)? {
            (_, "") => Err(about(
                self.place,
                path,
                VfsErrorKind::PermissionDenied.into(),
            )),
            at => Ok(at),
        }
    }

    async fn is_free(&self, session: &Session, bucket: &str, key: &str) -> Result<(), VfsError> {
        match self.look(session, bucket, key).await {
            Ok(_) => Err(VfsErrorKind::AlreadyExists.into()),
            Err(error) if error.kind == VfsErrorKind::NotFound && Cause::of(&error).is_none() => {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// All keys below a folder, with their sizes.
    async fn below(
        &self,
        session: &Session,
        bucket: &str,
        key: &str,
    ) -> Result<Vec<(String, u64)>, VfsError> {
        let mut keys = Vec::new();
        let prefix = prefix(key);
        self.pages(session, (bucket, &prefix), true, 1_000, |page| {
            for part in page.all("Contents") {
                // Never touch what does not lie in the folder.
                let own = part.child("Key").map(|key| key.text.clone());
                let Some(own) = own.filter(|own| own.starts_with(&*prefix)) else {
                    continue;
                };
                let size = part.text_of("Size").and_then(|size| size.parse().ok());
                keys.push((own, size.unwrap_or(0)));
            }
            true
        })
        .await?;
        Ok(keys)
    }

    async fn delete(
        &self,
        session: &Session,
        bucket: &str,
        keys: &[(String, u64)],
    ) -> Result<(), VfsError> {
        let query = [("delete", String::new())];
        for some in keys.chunks(1_000) {
            let mut text = String::from("<Delete><Quiet>true</Quiet>");
            for (key, _) in some {
                text.push_str(&format!("<Object><Key>{}</Key></Object>", escape(key)));
            }
            text.push_str("</Delete>");
            let sum = sign::base64(&md5::compute(&text).0);
            let headers = [("content-md5", sum)];
            let ask = Ask {
                query: &query,
                headers: &headers,
                body: text.into(),
                ..Ask::new(Method::POST, bucket, "")
            };
            let answer = self.ask(session, &ask).await?;
            if let Some(error) = answer.child("Error") {
                let code = error.text_of("Code").unwrap_or_default();
                tracing::debug!(code, "a file in a bucket stays");
                return Err(VfsErrorKind::PermissionDenied.into());
            }
        }
        Ok(())
    }

    async fn begin(
        &self,
        session: &Session,
        (bucket, key): (&str, &str),
        headers: &[(&str, String)],
    ) -> Result<String, VfsError> {
        let query = [("uploads", String::new())];
        let ask = Ask {
            query: &query,
            headers,
            ..Ask::new(Method::POST, bucket, key)
        };
        let answer = self.ask(session, &ask).await?;
        let id = answer.text_of("UploadId").filter(|id| !id.is_empty());
        let id = id.ok_or(VfsErrorKind::Protocol)?.to_owned();
        let at = (bucket.to_owned(), key.to_owned());
        self.begun().insert(at, id.clone());
        Ok(id)
    }

    async fn end(
        &self,
        session: &Session,
        (bucket, key): (&str, &str),
        id: &str,
        tags: &[String],
    ) -> Result<(), VfsError> {
        let query = [("uploadId", id.to_owned())];
        let ask = Ask {
            query: &query,
            body: list_of_parts(tags),
            // The server puts the parts together.
            limit: 10 * limit(),
            ..Ask::new(Method::POST, bucket, key)
        };
        self.ask(session, &ask).await?;
        self.begun().remove(&(bucket.to_owned(), key.to_owned()));
        Ok(())
    }

    async fn give_up(&self, session: &Session, bucket: &str, key: &str, id: &str) {
        let query = [("uploadId", id.to_owned())];
        let ask = Ask {
            query: &query,
            ..Ask::new(Method::DELETE, bucket, key)
        };
        if let Err(error) = self.send(session, &ask).await {
            tracing::debug!(%error, "the parts of an upload stay on the server");
        }
        self.begun().remove(&(bucket.to_owned(), key.to_owned()));
    }

    /// An upload of this file that was not finished, and the tags of its parts.
    async fn earlier(
        &self,
        session: &Session,
        bucket: &str,
        key: &str,
    ) -> Result<Option<(String, Vec<String>)>, VfsError> {
        let query = [("prefix", key.to_owned()), ("uploads", String::new())];
        let ask = Ask {
            query: &query,
            ..Ask::new(Method::GET, bucket, "")
        };
        let answer = self.ask(session, &ask).await?;
        let date = |node: &&Node| node.text_of("Initiated").unwrap_or_default().to_owned();
        let own = |node: &&Node| node.text_of("Key") == Some(key);
        let last = answer.all("Upload").filter(own).max_by_key(date);
        let Some(id) = last.and_then(|node| node.text_of("UploadId")) else {
            return Ok(None);
        };
        let mut tags = Vec::new();
        loop {
            let query = [
                ("part-number-marker", tags.len().to_string()),
                ("uploadId", id.to_owned()),
            ];
            let ask = Ask {
                query: &query,
                ..Ask::new(Method::GET, bucket, key)
            };
            let page = self.ask(session, &ask).await?;
            let before = tags.len();
            for part in page.all("Part") {
                let number = part.text_of("PartNumber");
                // One that is missing comes again, and all after it.
                if number != Some(&(tags.len() + 1).to_string()) {
                    return Ok(Some((id.to_owned(), tags)));
                }
                tags.push(part.text_of("ETag").unwrap_or_default().to_owned());
            }
            if page.text_of("IsTruncated") != Some("true") || tags.len() == before {
                return Ok(Some((id.to_owned(), tags)));
            }
        }
    }

    async fn copy_one(
        &self,
        session: &Session,
        bucket: &str,
        (from, size): (&str, u64),
        to: (&str, &str),
    ) -> Result<(), VfsError> {
        // The mark of a folder. SeaweedFS refuses to copy one.
        if size == 0 && to.1.ends_with('/') {
            let ask = Ask::new(Method::PUT, to.0, to.1);
            return self.ask(session, &ask).await.map(drop);
        }
        let source = format!(
            "/{}/{}",
            sign::encode(bucket, false),
            sign::encode(from, true)
        );
        if size <= COPY_WHOLE {
            let headers = [("x-amz-copy-source", source)];
            let ask = Ask {
                headers: &headers,
                limit: 10 * limit(),
                ..Ask::new(Method::PUT, to.0, to.1)
            };
            return self.ask(session, &ask).await.map(drop);
        }
        let id = self.begin(session, to, &[]).await?;
        let mut tags = Vec::new();
        let mut offset = 0;
        while offset < size {
            let end = size.min(offset + COPY);
            let headers = [
                ("x-amz-copy-source", source.clone()),
                (
                    "x-amz-copy-source-range",
                    format!("bytes={offset}-{}", end - 1),
                ),
            ];
            let query = [
                ("partNumber", (tags.len() + 1).to_string()),
                ("uploadId", id.clone()),
            ];
            let ask = Ask {
                query: &query,
                headers: &headers,
                limit: 10 * limit(),
                ..Ask::new(Method::PUT, to.0, to.1)
            };
            let tag = match self.ask(session, &ask).await {
                Ok(answer) => answer.text_of("ETag").unwrap_or_default().to_owned(),
                Err(error) => {
                    self.give_up(session, to.0, to.1, &id).await;
                    return Err(error);
                }
            };
            tags.push(tag);
            offset = end;
        }
        self.end(session, to, &id, &tags).await
    }

    fn put(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        headers: &[(&str, String)],
    ) -> Result<(), VfsError> {
        let (bucket, key) = split(upload.to)?;
        let mut bytes = vec![0; upload.size as usize];
        upload.read(0, &mut bytes, cancel)?;
        let bytes = Bytes::from(bytes);
        self.with(upload.to, cancel, 10 * limit(), async |session| {
            let ask = Ask {
                headers,
                body: bytes.clone(),
                limit: 10 * limit(),
                ..Ask::new(Method::PUT, bucket, key)
            };
            self.send(session, &ask).await.map(drop)
        })
    }

    fn put_parts(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        headers: &[(&str, String)],
        sent: &mut dyn FnMut(u64),
    ) -> Result<(), VfsError> {
        let at = split(upload.to)?;
        let size = part_size(upload.size);
        // Not every service knows this question.
        let earlier = self.with(upload.to, cancel, 2 * limit(), async |session| {
            self.earlier(session, at.0, at.1).await
        });
        let (id, known) = match earlier {
            Ok(Some(earlier)) => earlier,
            Ok(None) => self.with(upload.to, cancel, limit(), async |session| {
                Ok((self.begin(session, at, headers).await?, Vec::new()))
            })?,
            Err(error) if matches!(error.kind, VfsErrorKind::Cancelled | VfsErrorKind::Offline) => {
                return Err(error);
            }
            Err(error) => {
                tracing::debug!(%error, "the server does not tell about earlier uploads");
                self.with(upload.to, cancel, limit(), async |session| {
                    Ok((self.begin(session, at, headers).await?, Vec::new()))
                })?
            }
        };
        let own = (at.0.to_owned(), at.1.to_owned());
        self.begun().insert(own, id.clone());
        let mut tags: Vec<String> = Vec::new();
        let mut offset = 0;
        while offset < upload.size {
            let len = size.min(upload.size - offset);
            let mut bytes = vec![0; len as usize];
            upload.read(offset, &mut bytes, cancel)?;
            // The tag of a part is its sum, so the same bytes need not go again. Anything else at
            // this place is replaced.
            let sum = sign::hex(&md5::compute(&bytes).0);
            let old = known.get(tags.len());
            let tag = match old.filter(|tag| tag.trim_matches('"').eq_ignore_ascii_case(&sum)) {
                Some(tag) => tag.clone(),
                None => {
                    let query = [
                        ("partNumber", (tags.len() + 1).to_string()),
                        ("uploadId", id.clone()),
                    ];
                    let bytes = Bytes::from(bytes);
                    self.with(upload.to, cancel, 10 * limit(), async |session| {
                        let ask = Ask {
                            query: &query,
                            body: bytes.clone(),
                            limit: 10 * limit(),
                            ..Ask::new(Method::PUT, at.0, at.1)
                        };
                        let reply = self.send(session, &ask).await?;
                        let tag = reply.headers().get(ETAG).and_then(|tag| tag.to_str().ok());
                        Ok(tag.ok_or(VfsErrorKind::Protocol)?.to_owned())
                    })?
                }
            };
            tags.push(tag);
            offset += len;
            sent(offset);
        }
        self.with(upload.to, cancel, 10 * limit(), async |session| {
            if !upload.replace {
                self.is_free(session, at.0, at.1).await?;
            }
            self.end(session, at, &id, &tags).await
        })
    }
}

impl RemoteWrite for S3 {
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        let (bucket, key) = self.inside(path)?;
        self.with(path, cancel, 3 * limit(), async |session| {
            self.is_free(session, bucket, key).await?;
            let key = prefix(key);
            let ask = Ask::new(Method::PUT, bucket, &key);
            self.send(session, &ask).await.map(drop)
        })
    }

    /// The server copies, and then the old one goes. A folder needs this for each file in it.
    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        let (bucket, key) = self.inside(from)?;
        let (other, new) = self.inside(to)?;
        self.with(from, cancel, 600 * limit(), async |session| {
            let stat = self.look(session, bucket, key).await?;
            self.is_free(session, other, new).await?;
            if stat.kind != MediaKind::Folder {
                let old = (key, stat.size.unwrap_or(0));
                self.copy_one(session, bucket, old, (other, new)).await?;
                let ask = Ask::new(Method::DELETE, bucket, key);
                return self.send(session, &ask).await.map(drop);
            }
            let keys = self.below(session, bucket, key).await?;
            for (old, size) in &keys {
                let new = format!("{new}{}", &old[key.len()..]);
                let old = (&**old, *size);
                self.copy_one(session, bucket, old, (other, &new)).await?;
            }
            self.delete(session, bucket, &keys).await
        })
    }

    fn remove(&self, path: &VPath, is_folder: bool, cancel: &Cancel) -> Result<(), VfsError> {
        let (bucket, key) = self.inside(path)?;
        self.with(path, cancel, 60 * limit(), async |session| {
            if is_folder {
                let keys = self.below(session, bucket, key).await?;
                return self.delete(session, bucket, &keys).await;
            }
            // The server does not say whether there was anything.
            self.look(session, bucket, key).await?;
            let ask = Ask::new(Method::DELETE, bucket, key);
            self.send(session, &ask).await.map(drop)
        })
    }

    fn copy(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        let (bucket, key) = self.inside(from)?;
        let at = self.inside(to)?;
        self.with(from, cancel, 60 * limit(), async |session| {
            let stat = self.look(session, bucket, key).await?;
            if stat.kind == MediaKind::Folder {
                return Err(VfsErrorKind::Unsupported.into());
            }
            self.is_free(session, at.0, at.1).await?;
            let old = (key, stat.size.unwrap_or(0));
            self.copy_one(session, bucket, old, at).await
        })
    }

    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        let (bucket, key) = self.inside(upload.to)?;
        sent(0);
        if !upload.replace {
            self.with(upload.to, cancel, 2 * limit(), async |session| {
                self.is_free(session, bucket, key).await
            })?;
        }
        // rclone keeps the date of a file in the same way.
        let mtime = upload.mtime_ns.map(|time| {
            let (seconds, rest) = (
                time.div_euclid(1_000_000_000),
                time.rem_euclid(1_000_000_000),
            );
            ("x-amz-meta-mtime", format!("{seconds}.{rest:09}"))
        });
        let headers: Vec<_> = mtime.into_iter().collect();
        if upload.size <= PART {
            self.put(upload, cancel, &headers)?;
            sent(upload.size);
        } else {
            self.put_parts(upload, cancel, &headers, sent)?;
        }
        Ok(upload.to.clone())
    }

    fn abandon(&self, upload: &Upload<'_>) {
        let Ok((bucket, key)) = split(upload.to) else {
            return;
        };
        let at = (bucket.to_owned(), key.to_owned());
        let Some(id) = self.begun().get(&at).cloned() else {
            return;
        };
        let gone = self.with(upload.to, &Cancel::new(), limit(), async |session| {
            self.give_up(session, bucket, key, &id).await;
            Ok(())
        });
        if let Err(error) = gone {
            tracing::debug!(%error, "the parts of an upload stay on the server");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_never_has_too_many_parts() {
        assert_eq!(part_size(PART + 1), PART);
        let largest = 5 << 40;
        assert!(largest / part_size(largest) < 10_000);
    }
}
