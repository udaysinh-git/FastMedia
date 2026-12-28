//! Shares of a Samba that wants every message signed. `.github/servers.sh` starts it.
#![cfg(feature = "smb")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::time::{Duration, Instant};

use fm_config::{Connection, Paths, Protocol};
use fm_core::{Cause, VPath, VfsErrorKind};
use fm_net::{Net, Secret};
use tempfile::TempDir;

use common::{check, limited, setting};

fn net() -> (TempDir, Net) {
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    (folder, net)
}

fn samba(user: &str) -> Connection {
    let mut connection = Connection::new(Protocol::Smb, "127.0.0.1");
    connection.port = 4450;
    connection.user = user.into();
    connection
}

#[test]
fn a_guest_sees_the_shares_and_reads_the_open_one() {
    if setting("FM_TEST_SMB_PASSWORD").is_none() {
        return;
    }
    let (_folder, net) = net();
    let connection = samba("");
    let root = VPath::remote("/");
    let shares = net.test(&connection, None, &root, &limited()).unwrap();
    assert!(shares.contains(&"public".to_owned()), "{shares:?}");
    assert!(!shares.iter().any(|name| name.ends_with('$')), "{shares:?}");
    check(&net.open(&connection).unwrap(), b"/public/corpus");
    let closed = VPath::remote("/media");
    let error = net.test(&connection, None, &closed, &limited());
    assert_eq!(error.unwrap_err().kind, VfsErrorKind::AuthNeeded);
}

#[test]
fn an_account_reads_and_a_wrong_password_is_named() {
    let Some(password) = setting("FM_TEST_SMB_PASSWORD") else {
        return;
    };
    let (_folder, net) = net();
    let connection = samba("viewer");
    net.set_password(&connection, Some(Secret::new(password.clone())));
    let storage = net.open(&connection).unwrap();
    check(&storage, b"/public/corpus");

    let film = VPath::remote("/media/films/long.mkv");
    let start = Instant::now();
    let file = fm_vfs::Storage::open_ranged(&storage, &film, None, &limited()).unwrap();
    let mut end = [0; 7];
    let count = file.read_at(4 << 30, &mut end, &limited()).unwrap();
    assert_eq!(&end[..count], b"the end");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );

    let root = VPath::remote("/");
    let test = |password: &str, path: &VPath| {
        let secret = Some(Secret::new(password));
        net.test(&connection, secret, path, &limited())
    };
    let error = test("wrong", &root).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AuthFailed);
    for path in ["/no such share", "/media/no such folder"] {
        let error = test(&password, &VPath::remote(path)).unwrap_err();
        assert_eq!(error.kind, VfsErrorKind::NotFound, "{path}");
    }
}

#[test]
fn another_server_is_no_share() {
    if setting("FM_TEST_COPYPARTY_PASSWORD").is_none() {
        return;
    }
    let (_folder, net) = net();
    let mut connection = samba("");
    connection.port = 3927;
    let error = net.test(&connection, None, &VPath::remote("/"), &limited());
    let error = error.unwrap_err();
    assert!(
        matches!(Cause::of(&error), Some(Cause::NotSmb)),
        "{error:?}"
    );
}
