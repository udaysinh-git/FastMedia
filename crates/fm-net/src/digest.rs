//! The Digest login of HTTP (RFC 7616), in which the password never goes over the line.

use sha2::{Digest as _, Sha256};

/// What a server has asked for in `WWW-Authenticate`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Digest {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    is_sha: bool,
    /// The hash of the login goes through another round.
    is_session: bool,
    has_quality: bool,
    /// Requests with this nonce.
    count: u32,
}

fn md5(text: &str) -> String {
    format!("{:x}", md5::compute(text))
}

fn sha(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Digest {
    /// `None` when the header is about another kind of login or one that is not known here.
    pub fn read(header: &str) -> Option<Self> {
        let (kind, rest) = header.trim().split_once(' ')?;
        if !kind.eq_ignore_ascii_case("digest") {
            return None;
        }
        let mut one = Self::default();
        for (name, value) in pairs(rest) {
            match &*name.to_ascii_lowercase() {
                "realm" => one.realm = value,
                "nonce" => one.nonce = value,
                "opaque" => one.opaque = Some(value),
                "qop" => {
                    // `auth-int` alone wants the hash of what is sent.
                    if !value.split(',').any(|kind| kind.trim() == "auth") {
                        return None;
                    }
                    one.has_quality = true;
                }
                "algorithm" => {
                    let value = value.to_ascii_uppercase();
                    let (name, is_session) = match value.strip_suffix("-SESS") {
                        Some(name) => (name, true),
                        None => (&*value, false),
                    };
                    one.is_session = is_session;
                    one.is_sha = match name {
                        "MD5" => false,
                        "SHA-256" => true,
                        _ => return None,
                    };
                }
                _ => {}
            }
        }
        (!one.nonce.is_empty()).then_some(one)
    }

    /// The header for one request. `own` is new for each and random.
    pub fn answer(
        &mut self,
        user: &str,
        password: &str,
        method: &str,
        path: &str,
        own: &str,
    ) -> String {
        self.count += 1;
        let hash = if self.is_sha { sha } else { md5 };
        let mut login = hash(&format!("{user}:{}:{password}", self.realm));
        if self.is_session {
            login = hash(&format!("{login}:{}:{own}", self.nonce));
        }
        let request = hash(&format!("{method}:{path}"));
        let count = format!("{:08x}", self.count);
        let answer = if self.has_quality {
            format!("{login}:{}:{count}:{own}:auth:{request}", self.nonce)
        } else {
            format!("{login}:{}:{request}", self.nonce)
        };
        let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
        let mut header = format!(
            "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{path}\", \
             algorithm={}{}, response=\"{}\"",
            quoted(user),
            quoted(&self.realm),
            quoted(&self.nonce),
            if self.is_sha { "SHA-256" } else { "MD5" },
            if self.is_session { "-sess" } else { "" },
            hash(&answer)
        );
        if self.has_quality {
            header.push_str(&format!(", qop=auth, nc={count}, cnonce=\"{own}\""));
        } else if self.is_session {
            header.push_str(&format!(", cnonce=\"{own}\""));
        }
        if let Some(opaque) = &self.opaque {
            header.push_str(&format!(", opaque=\"{}\"", quoted(opaque)));
        }
        header
    }
}

/// `name=value` and `name="value"` between commas.
fn pairs(text: &str) -> Vec<(String, String)> {
    let mut all = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
        let mut name = String::new();
        while let Some(c) = chars.next_if(|c| *c != '=' && *c != ',') {
            name.push(c);
        }
        if chars.next() != Some('=') {
            return all;
        }
        let mut value = String::new();
        if chars.next_if_eq(&'"').is_some() {
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => value.extend(chars.next()),
                    c => value.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != ',') {
                value.push(c);
            }
        }
        all.push((name.trim().to_owned(), value.trim().to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of RFC 7616, 3.9.1.
    #[test]
    fn the_answer_is_that_of_the_standard() {
        let ask = |algorithm: &str| {
            format!(
                "Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", \
                 algorithm={algorithm}, nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", \
                 opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\""
            )
        };
        let own = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
        for (algorithm, answer) in [
            ("MD5", "8ca523f5e9506fed4657c9700eebdbec"),
            (
                "SHA-256",
                "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1",
            ),
        ] {
            let mut digest = Digest::read(&ask(algorithm)).unwrap();
            let header = digest.answer("Mufasa", "Circle of Life", "GET", "/dir/index.html", own);
            assert!(
                header.contains(&format!("response=\"{answer}\"")),
                "{header}"
            );
            assert!(header.contains("nc=00000001"));
        }
    }

    #[test]
    fn other_logins_are_left_alone() {
        assert_eq!(Digest::read("Basic realm=\"a\""), None);
        assert_eq!(Digest::read("Digest realm=\"a\""), None);
        assert_eq!(
            Digest::read("Digest nonce=\"a\", algorithm=SHA-512-256"),
            None
        );
    }
}
