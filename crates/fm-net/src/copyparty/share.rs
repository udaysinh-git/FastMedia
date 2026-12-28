//! Links for people without an account, which copyparty calls shares. The owner of the server has
//! to allow them with `shr`.

use fm_core::{Cancel, VPath, VfsError, VfsErrorKind};
use fm_vfs::{NewShare, Share};
use reqwest::Method;
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde::Serialize;

use super::write::letters;
use super::{Copyparty, limit};
use crate::http::{body, failed};
use crate::runtime::run;

/// Of the page with the shares.
const PAGE: usize = 4 << 20;
/// Random bytes behind a key.
const KEY: usize = 15;

#[derive(Serialize)]
struct Wish<'a> {
    k: String,
    vp: Vec<String>,
    perms: Vec<&'a str>,
    pw: &'a str,
    /// Minutes. Nothing stands for a link without an end.
    exp: String,
}

/// Nobody may guess it.
fn new_key() -> Result<String, VfsError> {
    let mut bytes = [0; KEY];
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let filled = provider.secure_random.fill(&mut bytes);
    filled.map_err(|_| VfsErrorKind::Other)?;
    Ok(letters(&bytes))
}

impl Copyparty {
    pub(super) fn new_share(&self, new: &NewShare<'_>, cancel: &Cancel) -> Result<Share, VfsError> {
        let mut paths = Vec::new();
        for (path, is_folder) in new.items {
            let path = std::str::from_utf8(path.as_bytes());
            let path = path.map_err(|_| VfsErrorKind::NameNotAllowed)?;
            let path = path.trim_end_matches('/');
            paths.push(format!("{path}{}", if *is_folder { "/" } else { "" }));
        }
        let mut perms = vec!["read"];
        if new.may_write {
            perms.push("write");
        }
        let key = new_key()?;
        let wish = Wish {
            k: key.clone(),
            vp: paths,
            perms,
            pw: new.password,
            exp: new
                .minutes
                .map_or_else(String::new, |time| time.to_string()),
        };
        let text = serde_json::to_vec(&wish).map_err(|_| VfsErrorKind::Other)?;
        let reply = self.with(&VPath::remote("/"), cancel, |session| {
            run(cancel, limit(), async {
                let request = session.http.request(Method::POST, "/?share");
                let kind = HeaderValue::from_static("application/json");
                let request = request.header(CONTENT_TYPE, kind).body(text.clone());
                let reply = self.answer(session, request).await?;
                body(reply, 0, PAGE).await
            })
        })?;
        let reply = String::from_utf8_lossy(&reply);
        let url = reply.trim().strip_prefix("created share: ");
        let url = url.ok_or(VfsErrorKind::Protocol)?.to_owned();
        Ok(Share {
            key,
            url: Some(url),
            what: String::new(),
            minutes: new.minutes,
            has_password: !new.password.is_empty(),
        })
    }

    pub(super) fn all_shares(&self, cancel: &Cancel) -> Result<Vec<Share>, VfsError> {
        let page = self.with(&VPath::remote("/"), cancel, |session| {
            run(cancel, limit(), async {
                let request = session.http.request(Method::GET, "/?shares");
                let reply = self.answer(session, request).await?;
                body(reply, 0, PAGE).await
            })
        })?;
        Ok(read(&String::from_utf8_lossy(&page)))
    }

    pub(super) fn end_share(&self, key: &str, cancel: &Cancel) -> Result<(), VfsError> {
        let is_key = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if key.is_empty() || !key.chars().all(is_key) {
            return Err(VfsErrorKind::NameNotAllowed.into());
        }
        let at = format!("/?eshare=rm&skey={key}");
        self.with(&VPath::remote("/"), cancel, |session| {
            run(cancel, limit(), async {
                let request = session.http.request(Method::POST, &at);
                let reply = self.answer(session, request).await?;
                reply.bytes().await.map_err(failed).map(drop)
            })
        })
    }
}

/// The page is the only list there is. Each share is a row of a table: links, a link to end it with
/// the key, password, folder, rights, files, user, start, end, minutes and hours that are left.
fn read(page: &str) -> Vec<Share> {
    let rows = page.split("<tr>").skip(1);
    rows.filter_map(|row| {
        let cells: Vec<&str> = row
            .split("<td>")
            .skip(1)
            .map(|cell| cell.split("</td>").next().unwrap_or_default())
            .collect();
        let key = cells.get(1)?.split(" k=\"").nth(1)?.split('"').next()?;
        let folder = text(cells.get(3)?);
        let files: Vec<String> = cells.get(5)?.split("<br />").map(text).collect();
        let what = match &files[..] {
            [none] if none == "---" => folder,
            files => format!("{}/{}", folder.trim_end_matches('/'), files.join(", ")),
        };
        let left = text(cells.get(9)?);
        Some(Share {
            key: key.to_owned(),
            url: None,
            what,
            minutes: match &*left {
                "inf" => None,
                // One that has ended stays in the list for a while.
                left => Some(left.parse::<f64>().map_or(0, |left| left.ceil() as u64)),
            },
            has_password: text(cells.get(2)?) == "yes",
        })
    })
    .collect()
}

/// Without the tags and with the characters behind the usual entities.
fn text(html: &str) -> String {
    let mut text = String::new();
    let mut is_tag = false;
    for c in html.chars() {
        match c {
            '<' => is_tag = true,
            '>' if is_tag => is_tag = false,
            c if !is_tag => text.push(c),
            _ => {}
        }
    }
    for (from, to) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#34;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        text = text.replace(from, to);
    }
    text.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_of_the_server_is_a_list() {
        let page = r##"<table id="tab"><thead><tr>
            <th>sharekey</th></tr></thead><tbody>
        <tr>
            <td><a href="/share/ab_1/?qr">qr</a> <a href="/share/ab_1/">ab_1</a></td>
            <td><a href="#" k="ab_1">delete</a></td>
            <td>yes</td>
            <td><a href="/a &amp; b">/a &amp; b</a></td>
            <td>r</td>
            <td><div>1.jpg<br />2.jpg</div></td>
            <td>me</td><td>1700000000</td><td>1700086400</td><td>1439.2</td><td>24.0</td>
            <td></td>
        </tr>
        <tr>
            <td><a href="/share/cd/">cd</a></td><td><a href="#" k="cd">delete</a></td>
            <td>--</td><td><a href="/c">/c</a></td><td>rw</td><td><div>---</div></td>
            <td>me</td><td>1700000000</td><td>0</td><td>inf</td><td>inf</td><td></td>
        </tr></tbody></table>"##;
        let share = |key: &str, what: &str, minutes, has_password| Share {
            key: key.into(),
            url: None,
            what: what.into(),
            minutes,
            has_password,
        };
        assert_eq!(
            read(page),
            [
                share("ab_1", "/a & b/1.jpg, 2.jpg", Some(1440), true),
                share("cd", "/c", None, false)
            ]
        );
    }

    #[test]
    fn a_key_is_new_each_time() {
        let key = new_key().unwrap();
        assert_eq!(key.len(), 20);
        assert_ne!(key, new_key().unwrap());
    }
}
