//! Lists a folder and reads a part of a picture over SFTP from a real server. `.github/servers.sh`
//! starts it on the Linux runner, with the corpus as its folder, and names it in the environment.
#![cfg(all(feature = "copyparty", feature = "sftp"))]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::sync::{Arc, Mutex};

use fm_config::{Paths, RemoteUrl};
use fm_core::{Challenge, Trust, VPath, VfsErrorKind};
use fm_net::{Net, Secret};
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
