//! S3 against a SeaweedFS, which `.github/servers.sh` starts, and the refusals of other services
//! from a small server in here.
#![cfg(feature = "copyparty")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use fm_config::{Connection, Paths, Protocol};
use fm_core::{Cause, MemorySource, VPath, VfsError, VfsErrorKind};
use fm_net::{Net, Secret};
use fm_vfs::{ListOpts, ListPage, RemoteStorage, Storage, Upload};
use tempfile::TempDir;

use common::{check, limited, setting};

fn net() -> (TempDir, Net) {
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    (folder, net)
}

fn weed() -> Connection {
    let mut connection = Connection::new(Protocol::S3, "127.0.0.1");
    connection.port = 8333;
    connection.user = "viewer".into();
    connection
}

fn at(path: &str) -> VPath {
    VPath::remote(path)
}

fn names(storage: &RemoteStorage, folder: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut add = |page: ListPage| {
        let entries = page.entries.iter();
        names.extend(entries.map(|entry| entry.name.display().into_owned()));
        Ok(())
    };
    let opts = ListOpts::default();
    let listed = storage.list(&at(folder), opts, &limited(), &mut add);
    listed.unwrap();
    names.sort();
    names
}

#[test]
fn a_large_folder_is_listed_and_files_are_read() {
    let Some(password) = setting("FM_TEST_S3_PASSWORD") else {
        return;
    };
    let (_folder, net) = net();
    net.set_password(&weed(), Some(Secret::new(password)));
    let storage = net.open(&weed()).unwrap();
    assert!(names(&storage, "/").contains(&"media".to_owned()));
    assert_eq!(names(&storage, "/media"), ["corpus", "many"]);
    let many = names(&storage, "/media/many");
    assert_eq!(many.len(), 2_500);
    assert_eq!((&*many[0], &*many[2_499]), ("0001.txt", "2500.txt"));
    check(&storage, b"/media/corpus");
}

#[test]
fn each_refusal_has_a_reason_of_its_own() {
    let Some(password) = setting("FM_TEST_S3_PASSWORD") else {
        return;
    };
    let (_folder, net) = net();
    let test = |user: &str, password: &str, path: &str| {
        let mut connection = weed();
        connection.user = user.into();
        let secret = Some(Secret::new(password));
        net.test(&connection, secret, &at(path), &limited())
    };
    let cause = |result: Result<Vec<String>, VfsError>| {
        let error = result.unwrap_err();
        Cause::of(&error)
            .unwrap_or_else(|| panic!("{error:?}"))
            .clone()
    };
    test("viewer", &password, "/media/many").unwrap();
    let wrong = cause(test("viewer", "wrong", "/media"));
    assert_eq!(wrong, Cause::WrongSecretKey);
    assert_eq!(
        cause(test("nobody", &password, "/media")),
        Cause::WrongAccessKey
    );
    let missing = cause(test("viewer", &password, "/no-such-bucket"));
    assert_eq!(missing, Cause::NoBucket);
    let error = test("viewer", &password, "/media/no such folder").unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::NotFound);
}

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|at| (at * 7 + at / 1_000) as u8).collect()
}

fn send(
    storage: &RemoteStorage,
    file: &[u8],
    to: &str,
    replace: bool,
    stop: Option<u64>,
) -> Result<(), VfsError> {
    let cancel = limited();
    let to = at(to);
    let upload = Upload {
        to: &to,
        file: &MemorySource::new(file.to_vec()),
        size: file.len() as u64,
        mtime_ns: Some(1_000_000_000_000_000_000),
        replace,
    };
    let mut sent = |count: u64| {
        if stop.is_some_and(|stop| count >= stop) {
            cancel.cancel();
        }
    };
    storage.upload(&upload, &cancel, &mut sent).map(drop)
}

#[test]
fn files_and_folders_in_a_bucket_can_be_changed() {
    let Some(password) = setting("FM_TEST_S3_PASSWORD") else {
        return;
    };
    let (_folder, net) = net();
    net.set_password(&weed(), Some(Secret::new(password)));
    let storage = net.open(&weed()).unwrap();
    let cancel = limited();
    storage.make_folder(&at("/desk/one"), &cancel).unwrap();
    let error = storage.make_folder(&at("/desk/one"), &cancel).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AlreadyExists);
    assert!(names(&storage, "/desk/one").is_empty());

    let small = bytes(5_000);
    send(&storage, &small, "/desk/one/a b+c&d.bin", false, None).unwrap();
    let error = send(&storage, &small, "/desk/one/a b+c&d.bin", false, None).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AlreadyExists);
    let other = bytes(3_000);
    send(&storage, &other, "/desk/one/a b+c&d.bin", true, None).unwrap();

    // In parts, with a break after the second one.
    let large = bytes((20 << 20) + 17);
    let error = send(
        &storage,
        &large,
        "/desk/one/large.bin",
        false,
        Some(16 << 20),
    );
    assert_eq!(error.unwrap_err().kind, VfsErrorKind::Cancelled);
    assert_eq!(names(&storage, "/desk/one"), ["a b+c&d.bin"]);
    send(&storage, &large, "/desk/one/large.bin", false, None).unwrap();

    let (from, to) = (at("/desk/one/large.bin"), at("/desk/one/copy.bin"));
    storage.copy(&from, &to, &cancel).unwrap();
    storage
        .rename(&at("/desk/one"), &at("/desk/two"), &cancel)
        .unwrap();
    assert_eq!(names(&storage, "/desk"), ["two"]);
    let there = names(&storage, "/desk/two");
    assert_eq!(there, ["a b+c&d.bin", "copy.bin", "large.bin"]);
    let read = |name: &str| {
        let path = at(&format!("/desk/two/{name}"));
        let file = storage.open(&path, 1 << 30, &limited()).unwrap();
        file.whole().unwrap()
    };
    assert!(read("copy.bin")[..] == large[..]);
    assert!(read("a b+c&d.bin")[..] == other[..]);
    storage.remove(&at("/desk/two"), true, &cancel).unwrap();
    assert!(names(&storage, "/desk").is_empty());
    let error = storage.remove(&at("/desk"), true, &cancel).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::PermissionDenied);
}

/// Refuses every request with this code. Returns the port.
fn refuses(code: &'static str, status: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut request = [0; 4_096];
            let _ = stream.read(&mut request);
            let page = format!("<Error><Code>{code}</Code></Error>");
            let len = page.len();
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close");
            let _ = write!(stream, "{head}\r\n\r\n{page}");
        }
    });
    port
}

#[test]
fn a_wrong_region_and_a_wrong_clock_are_named() {
    let (_folder, net) = net();
    for (code, status, cause) in [
        (
            "AuthorizationHeaderMalformed",
            "400 Bad Request",
            Cause::WrongRegion,
        ),
        ("RequestTimeTooSkewed", "403 Forbidden", Cause::WrongClock),
        ("AccessDenied", "403 Forbidden", Cause::BucketNeeded),
    ] {
        let mut connection = weed();
        connection.port = refuses(code, status);
        let secret = Some(Secret::new("made up"));
        let error = net.test(&connection, secret, &at("/"), &limited());
        let error = error.unwrap_err();
        assert_eq!(Cause::of(&error), Some(&cause), "{error:?}");
    }
}
