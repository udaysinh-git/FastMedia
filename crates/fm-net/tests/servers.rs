//! Lists a folder and reads a part of a picture over SFTP from a real server. `.github/servers.sh`
//! starts it on the Linux runner, with the corpus as its folder, and names it in the environment.
#![cfg(all(feature = "copyparty", feature = "sftp"))]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use fm_config::{Connection, Paths, Protocol, RemoteUrl};
use fm_core::{Challenge, Trust, VPath, VfsErrorKind, tune};
use fm_net::{Net, Secret};
use fm_testkit::SlowProxy;
use fm_vfs::Storage;

use common::{check, limited, setting};

#[test]
fn sftp_asks_about_the_host_then_lists_and_reads() {
    let (Some(url), Some(password), Some(key), Some(host_key)) = (
        setting("FM_TEST_SFTP"),
        setting("FM_TEST_SFTP_PASSWORD"),
        setting("FM_TEST_SFTP_KEY"),
        setting("FM_TEST_SFTP_HOST_KEY"),
    ) else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let paths = Paths::resolve(Some(folder.path().to_owned()));
    let net = Net::new(paths.clone());
    let RemoteUrl {
        mut connection,
        path,
        ..
    } = RemoteUrl::parse(&url).unwrap();
    connection.key_file = Some(key.into());

    // Nobody can answer the question.
    let refused = net.open(&connection).unwrap();
    let error = refused
        .stat(&VPath::remote(&path[..]), &limited())
        .unwrap_err();
    assert!(
        matches!(error.kind, VfsErrorKind::TrustNeeded(_)),
        "{error}"
    );

    let asked = Arc::new(Mutex::new(Vec::<Challenge>::new()));
    let seen = Arc::clone(&asked);
    net.set_trust_prompt(Arc::new(move |challenge| {
        seen.lock().unwrap().push(challenge.clone());
        Trust::Remember
    }));
    check(&net.open(&connection).unwrap(), &path);
    {
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].fingerprint, host_key);
        assert_eq!(asked[0].previous, None);
    }

    // Another session with a password. The host key is saved, so nobody is asked.
    let net = Net::new(paths);
    connection.key_file = None;
    net.set_password(&connection, Some(Secret::new(password)));
    check(&net.open(&connection).unwrap(), &path);
}

/// Nobody gives a password: the host is a name in `~/.ssh/config`, another server stands before
/// it, and only the agent has the key.
#[test]
fn a_name_of_the_ssh_configuration_leads_through_another_server() {
    let Some(corpus) = setting("FM_TEST_SFTP_CORPUS") else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    let asked = Arc::new(Mutex::new(Vec::<u16>::new()));
    let seen = Arc::clone(&asked);
    net.set_trust_prompt(Arc::new(move |challenge| {
        seen.lock().unwrap().push(challenge.port);
        Trust::Once
    }));
    let connection = Connection::new(Protocol::Sftp, "fm-behind");
    check(&net.open(&connection).unwrap(), corpus.as_bytes());
    assert_eq!(*asked.lock().unwrap(), [2223, 2222]);
}

#[test]
fn a_connection_ends_when_nobody_uses_it_and_comes_back() {
    let (Some(url), Some(password)) = (setting("FM_TEST_SFTP"), setting("FM_TEST_SFTP_PASSWORD"))
    else {
        return;
    };
    tune::IDLE.set(0.05);
    let RemoteUrl {
        mut connection,
        path,
        ..
    } = RemoteUrl::parse(&url).unwrap();
    let proxy = SlowProxy::new(connection.port, Duration::ZERO).unwrap();
    connection.port = proxy.port();
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    net.set_trust_prompt(Arc::new(|_| Trust::Once));
    net.set_password(&connection, Some(Secret::new(password)));
    let storage = net.open(&connection).unwrap();
    check(&storage, &path);
    assert_eq!(proxy.traffic().open_connections, 1);
    let start = Instant::now();
    while proxy.traffic().open_connections > 0 {
        assert!(start.elapsed() < Duration::from_secs(30), "it stays open");
        thread::sleep(Duration::from_millis(100));
    }
    check(&storage, &path);
}
