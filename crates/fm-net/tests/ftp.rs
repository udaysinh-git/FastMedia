//! FTP against copyparty, and FTPS against a vsftpd that wants one TLS session for everything.
//! `.github/servers.sh` starts them.
#![cfg(feature = "ftp")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fm_config::{Connection, Paths, Protocol, RemoteUrl};
use fm_core::{Cause, Trust, VPath, VfsErrorKind};
use fm_net::{Net, Secret};
use fm_vfs::Storage;
use tempfile::TempDir;

use common::{check, limited, setting};

fn net() -> (TempDir, Net) {
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    (folder, net)
}

#[test]
fn a_certificate_is_asked_about_once_and_files_are_read() {
    let (Some(url), Some(password)) = (setting("FM_TEST_FTPS"), setting("FM_TEST_SFTP_PASSWORD"))
    else {
        return;
    };
    let (_folder, net) = net();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    net.set_trust_prompt(Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        Trust::Once
    }));
    let url = RemoteUrl::parse(&url).unwrap();
    net.set_password(&url.connection, Some(Secret::new(password.clone())));
    let storage = net.open(&url.connection).unwrap();
    check(&storage, &url.path);
    assert_eq!(asked.load(Ordering::Relaxed), 1);

    // Pieces of one file, forwards and then back to its start.
    let path = VPath::remote([&*url.path, b"/a.jpg"].concat());
    let whole = storage.open(&path, 1 << 30, &limited()).unwrap();
    let whole = whole.whole().unwrap();
    let file = storage.open_ranged(&path, None, &limited()).unwrap();
    for at in [1_000, 3_000, 0] {
        let mut some = [0; 500];
        assert_eq!(file.read_at(at, &mut some, &limited()).unwrap(), 500);
        assert!(some == whole[at as usize..at as usize + 500]);
    }

    let root = VPath::remote("/");
    let test = |connection: &Connection, password: &str, path: &VPath| {
        let secret = Some(Secret::new(password));
        net.test(connection, secret, path, &limited())
    };
    let error = test(&url.connection, "wrong", &root).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AuthFailed);
    let missing = VPath::remote("/no such folder");
    let error = test(&url.connection, &password, &missing).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::NotFound);
    // The same server without TLS says that it wants it.
    let mut open = url.connection.clone();
    open.protocol = Protocol::Ftp;
    let error = test(&open, &password, &root).unwrap_err();
    assert!(
        matches!(Cause::of(&error), Some(Cause::Said(_))),
        "{error:?}"
    );
}

#[test]
fn another_server_is_no_ftp() {
    if setting("FM_TEST_FTPS").is_none() {
        return;
    }
    let (_folder, net) = net();
    let test = |protocol: Protocol, port: u16| {
        let mut connection = Connection::new(protocol, "127.0.0.1");
        connection.port = port;
        let error = net.test(&connection, None, &VPath::remote("/"), &limited());
        Cause::of(&error.unwrap_err()).cloned()
    };
    assert_eq!(test(Protocol::Ftp, 2222), Some(Cause::NotFtp));
    assert_eq!(test(Protocol::Ftps, 3921), Some(Cause::NoFtps));
}
