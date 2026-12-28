//! The ways in which people reach a copyparty at home, against real ones. `.github/copyparty.sh`
//! starts them on all three systems and says what listens on which port.
#![cfg(feature = "copyparty")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use fm_config::{Connection, Paths, Protocol, RemoteUrl};
use fm_core::{Cause, Challenge, Trust, VPath, VfsError, VfsErrorKind};
use fm_net::{Net, Secret};
use fm_vfs::{ListOpts, NewShare, Storage};
use tempfile::TempDir;

use common::{check, limited, setting};

const ONLY_HTTPS: u16 = 3924;
const USERNAMES: u16 = 3926;
const ONLY_HTTP: u16 = 3927;
const STRICT: u16 = 3928;

fn net() -> (TempDir, Net) {
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    (folder, net)
}

fn server(protocol: Protocol, port: u16) -> Connection {
    let mut connection = Connection::new(protocol, "127.0.0.1");
    connection.port = port;
    connection
}

fn names(net: &Net, connection: &Connection, folder: &str) -> Result<Vec<String>, VfsError> {
    let mut names = Vec::new();
    net.open(connection)?.list(
        &VPath::remote(folder),
        ListOpts::default(),
        &limited(),
        &mut |page| {
            let page = page.entries.iter();
            names.extend(page.map(|entry| entry.name.display().into_owned()));
            Ok(())
        },
    )?;
    names.sort();
    Ok(names)
}

/// What a test of the connection says is wrong.
fn problem(connection: &Connection, password: Option<&str>) -> (VfsErrorKind, Option<Cause>) {
    let (_folder, net) = net();
    let secret = password.map(Secret::new);
    let error = net
        .test(connection, secret, &VPath::remote("/"), &limited())
        .unwrap_err();
    let cause = Cause::of(&error).cloned();
    (error.kind, cause)
}

#[test]
fn it_lists_and_reads() {
    let (Some(url), Some(password)) = (
        setting("FM_TEST_COPYPARTY"),
        setting("FM_TEST_COPYPARTY_PASSWORD"),
    ) else {
        return;
    };
    let (_folder, net) = net();
    let url = RemoteUrl::parse(&url).unwrap();
    net.set_password(&url.connection, Some(Secret::new(password)));
    check(&net.open(&url.connection).unwrap(), &url.path);

    net.set_password(&url.connection, Some(Secret::new("wrong")));
    let error = names(&net, &url.connection, "/corpus").unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AuthFailed);
    net.set_password(&url.connection, None);
    let error = names(&net, &url.connection, "/corpus").unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AuthNeeded);
}

#[test]
fn an_account_sees_the_folders_that_it_may_read() {
    let (Some(viewer), Some(guest)) = (
        setting("FM_TEST_COPYPARTY_PASSWORD"),
        setting("FM_TEST_COPYPARTY_GUEST"),
    ) else {
        return;
    };
    let (_folder, net) = net();
    let connection = server(Protocol::Copyparty, 3923);
    net.set_password(&connection, Some(Secret::new(viewer)));
    let root = names(&net, &connection, "/").unwrap();
    assert_eq!(root, ["corpus", "photos"]);

    net.set_password(&connection, Some(Secret::new(guest)));
    assert_eq!(names(&net, &connection, "/").unwrap(), ["family"]);
    assert_eq!(names(&net, &connection, "/family").unwrap(), ["holiday"]);
    let inside = names(&net, &connection, "/family/holiday").unwrap();
    assert_eq!(inside, ["Lisbon 2025", "cover.jpg"]);
    let error = names(&net, &connection, "/photos").unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::PermissionDenied);
    assert_eq!(Cause::of(&error), Some(&Cause::NothingToRead));
}

#[test]
fn a_user_name_works_with_and_without_the_option_for_it() {
    let Some(password) = setting("FM_TEST_COPYPARTY_PASSWORD") else {
        return;
    };
    let (_folder, net) = net();
    for port in [3923, USERNAMES] {
        let mut connection = server(Protocol::Copyparty, port);
        connection.user = "viewer".into();
        net.set_password(&connection, Some(Secret::new(password.as_str())));
        let root = names(&net, &connection, "/").unwrap();
        assert_eq!(root, ["corpus", "photos"], "port {port}");
    }
}

/// The runner for Linux has no key store.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_saved_password_lasts_when_the_address_changes() {
    let Some(password) = setting("FM_TEST_COPYPARTY_PASSWORD") else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let paths = Paths::resolve(Some(folder.path().to_owned()));
    let (done, waits) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let old = server(Protocol::Copyparty, 3923);
        let net = Net::new(paths.clone());
        net.save(&old, Some(&Secret::new(password))).unwrap();
        // The next start of the program.
        let net = Net::new(paths.clone());
        let root = names(&net, &old, "/").unwrap();
        assert_eq!(root, ["corpus", "photos"]);

        let mut new = server(Protocol::Copyparty, ONLY_HTTP);
        new.replaces(&old);
        net.test(&new, None, &VPath::remote("/"), &limited())
            .unwrap();
        net.save(&new, None).unwrap();
        let net = Net::new(paths);
        let saved = net.connections().unwrap().list;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id(), "copyparty://127.0.0.1:3927");
        let root = names(&net, &saved[0], "/").unwrap();
        assert_eq!(root, ["corpus", "photos"]);

        net.remove(&saved[0]).unwrap();
        assert!(net.connections().unwrap().list.is_empty());
        let error = names(&net, &saved[0], "/").unwrap_err();
        assert_eq!(error.kind, VfsErrorKind::AuthNeeded);
        done.send(()).unwrap();
    });
    // A key store that waits for somebody to unlock it must not hold the tests.
    waits
        .recv_timeout(std::time::Duration::from_secs(90))
        .expect("the key store does not keep a password");
}

#[test]
fn the_wrong_kind_of_server_is_named() {
    let Some(password) = setting("FM_TEST_COPYPARTY_PASSWORD") else {
        return;
    };
    let wrong = |protocol, port| problem(&server(protocol, port), Some(&password));
    let (_, cause) = wrong(Protocol::Copyparty, ONLY_HTTPS);
    assert_eq!(cause, Some(Cause::NeedsHttps { port: ONLY_HTTPS }));
    let (_, cause) = wrong(Protocol::Copypartys, ONLY_HTTP);
    assert_eq!(cause, Some(Cause::NoHttps));
}

#[test]
fn a_block_after_wrong_passwords_is_named() {
    let Some(password) = setting("FM_TEST_COPYPARTY_PASSWORD") else {
        return;
    };
    let connection = server(Protocol::Copyparty, STRICT);
    // A run of the test before this one may have used up the first one.
    for _ in 0..3 {
        problem(&connection, Some("wrong"));
    }
    let blocked = (VfsErrorKind::PermissionDenied, Some(Cause::Banned));
    assert_eq!(problem(&connection, Some(&password)), blocked);
}

/// Answers every question about a certificate, and keeps what it was asked.
fn answers(net: &Net, answer: Trust) -> Arc<Mutex<Vec<Challenge>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    net.set_trust_prompt(Arc::new(move |challenge| {
        seen.lock().unwrap().push(challenge.clone());
        answer
    }));
    asked
}

#[test]
fn a_certificate_is_approved_once_and_asked_about_when_it_changes() {
    let (Some(password), Some(certificate)) = (
        setting("FM_TEST_COPYPARTY_PASSWORD"),
        setting("FM_TEST_COPYPARTY_CERTIFICATE"),
    ) else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let paths = Paths::resolve(Some(folder.path().to_owned()));
    let net = Net::new(paths.clone());
    let connection = server(Protocol::Copypartys, ONLY_HTTPS);
    let secret = || Some(Secret::new(password.as_str()));
    net.set_password(&connection, secret());

    // Nobody can answer the question.
    let error = names(&net, &connection, "/").unwrap_err();
    let VfsErrorKind::TrustNeeded(challenge) = error.kind else {
        panic!("{error}");
    };
    assert_eq!(challenge.fingerprint, certificate);
    let about = challenge.certificate.unwrap();
    assert_eq!(about.subject, "nas.test (FastMedia test)");
    assert_eq!(about.hosts, ["nas.test"]);
    assert!(!about.is_outdated);

    // A yes for this session is gone with the session.
    let asked = answers(&net, Trust::Once);
    let root = VPath::remote("/");
    net.test(&connection, secret(), &root, &limited()).unwrap();
    net.save(&connection, None).unwrap();
    assert_eq!(names(&net, &connection, "/").unwrap(), ["corpus", "photos"]);
    assert_eq!(asked.lock().unwrap().len(), 1);
    let net = Net::new(paths.clone());
    let saved = net.connections().unwrap().list;
    assert_eq!(saved[0].certificate, None);

    // As in the dialog: a test before the connection is saved, then many readers at once.
    let asked = answers(&net, Trust::Remember);
    net.test(&connection, secret(), &root, &limited()).unwrap();
    net.save(&connection, None).unwrap();
    assert_eq!(asked.lock().unwrap().len(), 1);

    let net = Net::new(paths.clone());
    let asked = answers(&net, Trust::Refuse);
    let saved = net.connections().unwrap().list;
    assert_eq!(saved[0].certificate, Some(certificate.clone()));
    net.set_password(&saved[0], secret());
    check(&net.open(&saved[0]).unwrap(), b"/corpus");
    assert!(asked.lock().unwrap().is_empty());

    // The server has another certificate now than the approved one.
    let mut old = saved[0].clone();
    old.certificate = Some("AA:BB".into());
    net.save(&old, None).unwrap();
    let error = names(&net, &old, "/").unwrap_err();
    assert!(
        matches!(error.kind, VfsErrorKind::TrustChanged(_)),
        "{error}"
    );
    let asked = asked.lock().unwrap();
    assert_eq!(asked[0].previous.as_deref(), Some("AA:BB"));
    assert_eq!(asked[0].fingerprint, certificate);
}

#[test]
fn the_certificate_that_comes_with_copyparty_can_be_approved() {
    let Some(password) = setting("FM_TEST_COPYPARTY_PASSWORD") else {
        return;
    };
    let (_folder, net) = net();
    let connection = server(Protocol::Copypartys, 3923);
    net.set_password(&connection, Some(Secret::new(password)));
    let asked = answers(&net, Trust::Remember);
    let storage = Arc::new(net.open(&connection).unwrap());
    // Readers that start together ask once.
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let storage = Arc::clone(&storage);
            thread::spawn(move || check(&*storage, b"/corpus"))
        })
        .collect();
    for reader in readers {
        reader.join().unwrap();
    }
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    let about = asked[0].certificate.as_ref().unwrap();
    assert_eq!(about.subject, "copyparty-insecure");
    assert_eq!((&*about.from, &*about.until), ("2000-01-01", "2038-01-19"));
}

/// Answers every connection with the same bytes.
fn stranger(answer: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    port
}

#[test]
fn nobody_and_strangers_are_named() {
    let ask = |port| problem(&server(Protocol::Copyparty, port), Some("secret"));
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    assert_eq!(ask(port), (VfsErrorKind::Offline, Some(Cause::Refused)));

    let nowhere = Connection::new(Protocol::Copyparty, "no-such-server.invalid");
    let unknown = (VfsErrorKind::Offline, Some(Cause::NameNotFound));
    assert_eq!(problem(&nowhere, None), unknown);

    let page = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 5\r\n\
                Connection: close\r\n\r\nhello";
    assert_eq!(ask(stranger(page)).1, Some(Cause::NotCopyparty));
    assert_eq!(
        ask(stranger("SSH-2.0-OpenSSH_9.9\r\n")).1,
        Some(Cause::NotHttp)
    );
    let moved = "HTTP/1.1 301 Moved Permanently\r\nLocation: https://127.0.0.1/\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n";
    let https = Some(Cause::NeedsHttps { port: 443 });
    assert_eq!(ask(stranger(moved)).1, https);
    let away = "HTTP/1.1 302 Found\r\nLocation: https://login.example/?to=nas\r\n\
                Content-Length: 0\r\nConnection: close\r\n\r\n";
    let elsewhere = Some(Cause::Elsewhere("login.example".into()));
    assert_eq!(ask(stranger(away)).1, elsewhere);
}

/// What an address answers to somebody without an account: the status and the start of the body.
fn visit(url: &str) -> (u16, Vec<u8>) {
    use std::io::{Read as _, Write as _};

    let rest = url.strip_prefix("http://").unwrap();
    let (server, path) = rest.split_once('/').unwrap();
    let mut stream = std::net::TcpStream::connect(server).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(
        stream,
        "GET /{path} HTTP/1.1\r\nHost: {server}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let status = String::from_utf8_lossy(&answer[9..12]).parse().unwrap();
    let body = answer
        .windows(4)
        .position(|four| four == b"\r\n\r\n")
        .unwrap();
    (status, answer.split_off(body + 4))
}

#[test]
fn a_link_with_a_password_opens_and_ends() {
    let (Some(password), Some(desk)) = (
        setting("FM_TEST_COPYPARTY_PASSWORD"),
        setting("FM_TEST_DESK"),
    ) else {
        return;
    };
    let folder = std::path::Path::new(&desk).join("links");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a b.txt"), b"for a friend").unwrap();
    let (_folder, net) = net();
    let connection = server(Protocol::Copyparty, 3925);
    net.set_password(&connection, Some(Secret::new(password)));
    let storage = net.open(&connection).unwrap();
    let items = [(VPath::remote("/desk/links/a b.txt"), false)];
    let new = NewShare {
        items: &items,
        password: "only for the test",
        minutes: Some(1440),
        may_write: false,
    };
    let share = storage.share(&new, &limited()).unwrap();
    let url = share.url.unwrap();
    let listed = storage.shares(&limited()).unwrap();
    let listed = listed.iter().find(|one| one.key == share.key).unwrap();
    assert!(listed.has_password);
    assert_eq!(listed.what, "/desk/links/a b.txt");
    assert!((1430..=1440).contains(&listed.minutes.unwrap()));

    let (_, body) = visit(&url);
    assert_ne!(body, b"for a friend");
    let with = format!("{url}?pw=only%20for%20the%20test");
    let (status, body) = visit(&with);
    assert_eq!((status, &*body), (200, &b"for a friend"[..]), "{url}");

    storage.unshare(&share.key, &limited()).unwrap();
    let (_, body) = visit(&with);
    assert_ne!(body, b"for a friend");
    let listed = storage.shares(&limited()).unwrap();
    assert!(listed.iter().all(|one| one.key != share.key));
}
