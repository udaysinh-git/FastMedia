//! WebDAV against rclone and copyparty, which `.github/servers.sh` starts, and the Digest login
//! against a small server in here.
#![cfg(feature = "copyparty")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use fm_config::{Connection, Paths, Protocol, RemoteUrl};
use fm_core::{Cause, Trust, VPath, VfsErrorKind};
use fm_net::{Net, Secret};
use tempfile::TempDir;

use common::{check, limited, setting};

fn net() -> (TempDir, Net) {
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    (folder, net)
}

#[test]
fn an_rclone_lists_and_reads() {
    let (Some(url), Some(password)) = (setting("FM_TEST_DAV"), setting("FM_TEST_DAV_PASSWORD"))
    else {
        return;
    };
    let (_folder, net) = net();
    let url = RemoteUrl::parse(&url).unwrap();
    net.set_password(&url.connection, Some(Secret::new(password)));
    check(&net.open(&url.connection).unwrap(), &url.path);

    let root = VPath::remote("/");
    let test = |password: Option<&str>| {
        let secret = password.map(Secret::new);
        net.test(&url.connection, secret, &root, &limited())
    };
    assert!(test(None).unwrap().contains(&"corpus".to_owned()));
    let error = test(Some("wrong")).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AuthFailed);
}

#[test]
fn a_copyparty_speaks_webdav_too() {
    let Some(password) = setting("FM_TEST_COPYPARTY_PASSWORD") else {
        return;
    };
    let (_folder, net) = net();
    net.set_trust_prompt(Arc::new(|_| Trust::Once));
    for (protocol, port) in [(Protocol::Webdav, 3923), (Protocol::Webdavs, 3924)] {
        let mut connection = Connection::new(protocol, "127.0.0.1");
        connection.port = port;
        connection.user = "viewer".into();
        net.set_password(&connection, Some(Secret::new(password.clone())));
        check(&net.open(&connection).unwrap(), b"/corpus");
    }
}

const USER: &str = "me";
const PASSWORD: &str = "open sesame";

fn md5(text: &str) -> String {
    format!("{:x}", md5::compute(text))
}

/// The value of a field in the header, with or without quotes.
fn value<'a>(header: &'a str, name: &str) -> &'a str {
    let at = header.find(&format!(" {name}=")).unwrap() + name.len() + 2;
    let rest = header[at..].trim_start_matches('"');
    &rest[..rest.find(['"', ',', '\r']).unwrap()]
}

/// Answers one request. Every second login finds that its nonce is too old.
fn answer(mut stream: TcpStream, count: &AtomicUsize) {
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut request = Vec::new();
    let mut piece = [0; 4096];
    let text = loop {
        let len = stream.read(&mut piece).unwrap();
        if len == 0 {
            return;
        }
        request.extend_from_slice(&piece[..len]);
        let text = String::from_utf8_lossy(&request).into_owned();
        if text.contains("</propfind>") {
            break text;
        }
    };
    assert!(!text.to_ascii_lowercase().contains("basic "), "{text}");
    assert!(!text.contains(PASSWORD));
    let nonce = format!("n{}", count.load(Ordering::Relaxed) / 2);
    let line = text.lines().next().unwrap();
    let path = line.split(' ').nth(1).unwrap();
    let is_right = text.contains("Digest ") && value(&text, "nonce") == nonce && {
        let login = md5(&format!("{USER}:files:{PASSWORD}"));
        let request = md5(&format!("PROPFIND:{path}"));
        let (nc, own) = (value(&text, "nc"), value(&text, "cnonce"));
        value(&text, "response") == md5(&format!("{login}:{nonce}:{nc}:{own}:auth:{request}"))
    };
    let (status, header, body) = if is_right {
        count.fetch_add(1, Ordering::Relaxed);
        let part = |path: &str, kind: &str| {
            format!(
                "<D:response><D:href>{path}</D:href><D:propstat><D:prop>\
                 <D:resourcetype>{kind}</D:resourcetype></D:prop>\
                 <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
            )
        };
        let folder = "<D:collection/>";
        let body = format!(
            "<D:multistatus xmlns:D=\"DAV:\">{}{}{}</D:multistatus>",
            part("/", folder),
            part("/my%20films/", folder),
            part("/a.jpg", "")
        );
        ("207 Multi-Status", String::new(), body)
    } else {
        let ask = format!(
            "WWW-Authenticate: Basic realm=\"files\"\r\n\
             WWW-Authenticate: Digest realm=\"files\", qop=\"auth\", nonce=\"{nonce}\"\r\n"
        );
        ("401 Unauthorized", ask, String::new())
    };
    let answer = format!(
        "HTTP/1.1 {status}\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(answer.as_bytes());
}

#[test]
fn a_digest_login_keeps_the_password_to_itself() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut connection = Connection::new(Protocol::Webdav, "127.0.0.1");
    connection.port = listener.local_addr().unwrap().port();
    connection.user = USER.into();
    thread::spawn(move || {
        let count = AtomicUsize::new(0);
        for stream in listener.incoming() {
            answer(stream.unwrap(), &count);
        }
    });
    let (_folder, net) = net();
    net.set_password(&connection, Some(Secret::new(PASSWORD)));
    let storage = net.open(&connection).unwrap();
    for _ in 0..5 {
        let mut names = Vec::new();
        let list = fm_vfs::ListOpts::default();
        fm_vfs::Storage::list(
            &storage,
            &VPath::remote("/"),
            list,
            &limited(),
            &mut |page| {
                let page = page.entries.iter();
                names.extend(page.map(|entry| entry.name.display().into_owned()));
                Ok(())
            },
        )
        .unwrap();
        names.sort();
        assert_eq!(names, ["a.jpg", "my films"]);
    }
    let wrong = Some(Secret::new("wrong"));
    let error = net.test(&connection, wrong, &VPath::remote("/"), &limited());
    assert_eq!(error.unwrap_err().kind, VfsErrorKind::AuthFailed);
}

#[test]
fn another_web_server_is_no_webdav() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut connection = Connection::new(Protocol::Webdav, "127.0.0.1");
    connection.port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            );
        }
    });
    let (_folder, net) = net();
    let error = net.test(&connection, None, &VPath::remote("/"), &limited());
    let error = error.unwrap_err();
    assert_eq!(Cause::of(&error), Some(&Cause::NotWebdav));
}
