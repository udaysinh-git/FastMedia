//! What `~/.ssh/config` says about a host: its address, the user, the keys and the hosts on the way
//! to it. Everything else in the file is left alone.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use fm_core::tune;

/// Files that include each other end here.
const DEPTH: usize = 8;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Host {
    pub name: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub keys: Vec<PathBuf>,
    /// `user@host:port` in the order of the way.
    pub jumps: Vec<String>,
}

/// What the files of the user and of the system say. The first value of a kind counts.
pub(super) fn find(host: &str) -> Host {
    let mut found = Found::default();
    if !tune::SSH_CONFIG.is_on() {
        return found.host;
    }
    if let Some(folder) = env::home_dir().map(|home| home.join(".ssh")) {
        found.read(&folder.join("config"), &folder, host, 0);
    }
    if cfg!(unix) {
        let folder = Path::new("/etc/ssh");
        found.read(&folder.join("ssh_config"), folder, host, 0);
    }
    found.host
}

/// The user name that the file has for this host, so that the dialog does not ask for one.
pub fn user_of(host: &str) -> Option<String> {
    find(host).user
}

#[derive(Default)]
struct Found {
    host: Host,
    has_jumps: bool,
}

impl Found {
    fn read(&mut self, file: &Path, folder: &Path, host: &str, depth: usize) {
        match fs::read_to_string(file) {
            Ok(text) => self.take(&text, folder, host, depth),
            Err(error) => tracing::debug!(%error, "no SSH configuration"),
        }
    }

    fn take(&mut self, text: &str, folder: &Path, host: &str, depth: usize) {
        // Lines before the first `Host` count for all of them.
        let mut counts = true;
        for line in text.lines() {
            let Some((key, value)) = split(line) else {
                continue;
            };
            let words = words(value);
            match &*key.to_ascii_lowercase() {
                "host" => counts = is_meant(&words, host),
                // The conditions can start programs, so only the plain one counts.
                "match" => {
                    counts = matches!(&words[..], [word] if word.eq_ignore_ascii_case("all"));
                }
                _ if !counts => {}
                "include" if depth < DEPTH => {
                    for file in words.iter().flat_map(|word| files(word, folder)) {
                        self.read(&file, folder, host, depth + 1);
                    }
                }
                key => self.set(key, &words, host),
            }
        }
    }

    fn set(&mut self, key: &str, words: &[String], alias: &str) {
        let Some(first) = words.first() else {
            return;
        };
        let host = &mut self.host;
        match key {
            "hostname" if host.name.is_none() => {
                host.name = Some(first.replace("%h", alias).replace("%%", "%"));
            }
            "port" if host.port.is_none() => host.port = first.parse().ok(),
            "user" if host.user.is_none() => host.user = Some(first.clone()),
            // All of them are tried.
            "identityfile" if first != "none" => host.keys.push(from_home(first)),
            "proxyjump" if !self.has_jumps => {
                self.has_jumps = true;
                if first != "none" {
                    host.jumps = first.split(',').map(str::to_owned).collect();
                }
            }
            _ => {}
        }
    }
}

/// `Key value` or `Key=value`, without comments.
fn split(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once([' ', '\t', '='])?;
    let value = value.trim_start();
    Some((key, value.strip_prefix('=').unwrap_or(value).trim()))
}

/// Between spaces. Quotes keep some together.
fn words(value: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in value.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                if !word.is_empty() {
                    all.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        all.push(word);
    }
    all
}

/// One pattern has to fit, and none of those with `!`.
fn is_meant(patterns: &[String], host: &str) -> bool {
    let mut fits_one = false;
    for pattern in patterns {
        match pattern.strip_prefix('!') {
            Some(pattern) if fits(pattern.as_bytes(), host.as_bytes()) => return false,
            Some(_) => {}
            None => fits_one |= fits(pattern.as_bytes(), host.as_bytes()),
        }
    }
    fits_one
}

/// With `*` for any characters and `?` for one.
fn fits(pattern: &[u8], text: &[u8]) -> bool {
    match (pattern.split_first(), text.split_first()) {
        (None, None) => true,
        (Some((b'*', rest)), _) => (0..=text.len()).any(|at| fits(rest, &text[at..])),
        (Some((b'?', pattern)), Some((_, text))) => fits(pattern, text),
        (Some((a, pattern)), Some((b, text))) => a.eq_ignore_ascii_case(b) && fits(pattern, text),
        _ => false,
    }
}

/// The files of an `Include`, whose last part can be a pattern.
fn files(name: &str, folder: &Path) -> Vec<PathBuf> {
    let path = folder.join(from_home(name));
    let Some(pattern) = path.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    if !pattern.contains(['*', '?']) {
        return vec![path];
    }
    let entries = path.parent().and_then(|parent| fs::read_dir(parent).ok());
    let entries = entries.into_iter().flatten().flatten();
    let mut files: Vec<PathBuf> = entries
        .filter(|entry| {
            let name = entry.file_name();
            name.to_str()
                .is_some_and(|name| fits(pattern.as_bytes(), name.as_bytes()))
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

fn from_home(file: &str) -> PathBuf {
    let rest = ["~/", "~\\", "%d/"]
        .iter()
        .find_map(|home| file.strip_prefix(home));
    match rest.zip(env::home_dir()) {
        Some((rest, home)) => home.join(rest),
        None => file.into(),
    }
}

/// `user@host:port` of a jump. An IPv6 address stands in brackets.
pub(super) fn jump(text: &str) -> (Option<String>, String, Option<u16>) {
    let text = text.strip_prefix("ssh://").unwrap_or(text);
    let (user, server) = match text.rsplit_once('@') {
        Some((user, server)) => (Some(user.to_owned()), server),
        None => (None, text),
    };
    if let Some((host, rest)) = server
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
    {
        let port = rest.strip_prefix(':').and_then(|port| port.parse().ok());
        return (user, host.to_owned(), port);
    }
    match server.split_once(':') {
        Some((host, port)) if !port.contains(':') => (user, host.to_owned(), port.parse().ok()),
        _ => (user, server.to_owned(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_value_for_a_host_counts() {
        let text = "\
            Port 2200\n\
            # comment\n\
            Host nas !nas.old *.home\n\
              HostName=10.0.0.%h\n  User \"me too\"\n  ProxyJump gate,you@far:2222\n\
              IdentityFile /keys/a\n\
            Match exec \"rm -r /\"\n  User wrong\n\
            Host *\n  User other\n  IdentityFile /keys/b\n  ProxyJump none\n";
        let find = |host: &str| {
            let mut found = Found::default();
            found.take(text, Path::new("/nowhere"), host, 0);
            found.host
        };
        let nas = find("nas");
        assert_eq!(nas.name.as_deref(), Some("10.0.0.nas"));
        assert_eq!(
            (nas.port, nas.user.as_deref()),
            (Some(2200), Some("me too"))
        );
        assert_eq!(nas.keys, [PathBuf::from("/keys/a"), "/keys/b".into()]);
        assert_eq!(nas.jumps, ["gate", "you@far:2222"]);
        let other = find("nas.old");
        assert_eq!((other.name, other.jumps.len()), (None, 0));
        assert_eq!(other.user.as_deref(), Some("other"));
    }

    #[test]
    fn a_jump_is_an_address() {
        assert_eq!(jump("gate"), (None, "gate".into(), None));
        let far = (Some("you".into()), "far".into(), Some(22));
        assert_eq!(jump("ssh://you@far:22"), far);
        assert_eq!(jump("[::1]:22"), (None, "::1".into(), Some(22)));
        assert_eq!(jump("::1"), (None, "::1".into(), None));
    }
}
