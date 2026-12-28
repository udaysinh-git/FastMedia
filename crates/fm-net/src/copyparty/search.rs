//! The index that copyparty keeps with `e2d`. It knows files, and folders only by the files in
//! them.

use std::collections::HashSet;

use bytes::Bytes;
use fm_config::percent_decode;
use fm_core::{Cancel, VPath, VfsError, VfsErrorKind};
use reqwest::Method;
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde::Deserialize;

use super::{Copyparty, limit};
use crate::http::body;
use crate::runtime::run;

/// Files in one answer.
const MOST: usize = 1000;
const ANSWER: usize = 4 << 20;
/// Of a listing.
const LISTING: usize = 32 << 20;

#[derive(Deserialize)]
struct Folder {
    #[serde(default)]
    cfg: Config,
}

#[derive(Default, Deserialize)]
struct Config {
    #[serde(default)]
    idx: bool,
}

#[derive(Deserialize)]
struct Answer {
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    rp: String,
}

/// Names that hold every word, or paths that do. What `%` and `_` find too many is left out by
/// whoever asks.
fn query(words: &[String]) -> String {
    let all = |field: &str| {
        let words = words.iter().map(|word| {
            let word = word.trim_matches('*').replace('\\', "_");
            format!("{field} like \"*{}*\"", word.replace('"', "\\\""))
        });
        words.collect::<Vec<_>>().join(" and ")
    };
    format!("( {} ) or ( {} )", all("name"), all("path"))
}

impl Copyparty {
    /// Whether the server has an index of this folder. Without one its answer would be empty.
    fn has_index(&self, folder: &VPath, cancel: &Cancel) -> Result<bool, VfsError> {
        let mut at = self.on_server(folder);
        if !at.ends_with('/') {
            at.push('/');
        }
        at.push_str("?ls");
        let text = self.with(folder, cancel, |session| {
            run(cancel, limit(), async {
                let reply = self.send(session, Method::GET, &at, None).await?;
                body(reply, 0, LISTING).await
            })
        })?;
        Ok(serde_json::from_slice::<Folder>(&text).is_ok_and(|folder| folder.cfg.idx))
    }

    pub(super) fn find(
        &self,
        folder: &VPath,
        words: &[String],
        cancel: &Cancel,
    ) -> Result<Option<Vec<(VPath, bool)>>, VfsError> {
        if !self.has_index(folder, cancel)? {
            return Ok(None);
        }
        let wish = serde_json::json!({ "q": query(words), "n": MOST });
        let wish = Bytes::from(wish.to_string());
        let answer = self.with(folder, cancel, |session| {
            run(cancel, limit(), async {
                let request = session.http.request(Method::POST, "/?srch");
                let kind = HeaderValue::from_static("application/json");
                let request = request.header(CONTENT_TYPE, kind).body(wish.clone());
                let reply = self.answer(session, request).await?;
                body(reply, 0, ANSWER).await
            })
        });
        let answer = match answer {
            Ok(answer) => answer,
            // The owner has closed the search, or it takes the server too long.
            Err(error)
                if matches!(
                    error.kind,
                    VfsErrorKind::PermissionDenied
                        | VfsErrorKind::ServerError(_)
                        | VfsErrorKind::TimedOut
                        | VfsErrorKind::Busy
                ) =>
            {
                tracing::debug!(%error, "the server does not search");
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let answer: Answer = serde_json::from_slice(&answer).map_err(|_| VfsErrorKind::Protocol)?;
        let root = folder.as_bytes();
        let root = root.strip_suffix(b"/").unwrap_or(root);
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for hit in &answer.hits {
            // A key can stand behind it.
            let path = hit.rp.split('?').next().unwrap_or_default();
            let path = percent_decode(&format!("/{}", path.trim_start_matches('/')));
            if path.contains(&0) || !path.starts_with(root) || path.get(root.len()) != Some(&b'/') {
                continue;
            }
            // The folders on the way to it are not in the index by themselves.
            let ends = path.iter().enumerate().skip(root.len() + 1);
            for (end, _) in ends.filter(|(_, byte)| **byte == b'/') {
                if seen.insert(path[..end].to_vec()) {
                    found.push((VPath::remote(path[..end].to_vec()), true));
                }
            }
            found.push((VPath::remote(path), false));
        }
        Ok(Some(found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted() {
        let words = ["a\"b".to_owned(), "c".to_owned()];
        assert_eq!(
            query(&words),
            r#"( name like "*a\"b*" and name like "*c*" ) or ( path like "*a\"b*" and path like "*c*" )"#
        );
    }
}
