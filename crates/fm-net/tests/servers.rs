//! Lists a folder and reads a part of a picture from real servers. `.github/servers.sh` starts
//! them on the Linux runner, with the corpus as their folder, and names them in the environment.
#![cfg(all(feature = "copyparty", feature = "sftp"))]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use fm_config::{Paths, RemoteUrl};
use fm_core::{Cancel, Challenge, Trust, VPath, VfsErrorKind};
use fm_net::{Net, Secret};
use fm_vfs::{ListOpts, Storage};

const PICTURE: &str = "a.jpg";
const TIMEOUT: Duration = Duration::from_secs(60);

/// `None` where nobody has started the servers.
fn setting(name: &str) -> Option<String> {
    let value = env::var(name).ok();
    if value.is_none() {
        eprintln!("skipped: {name} is not set, see .github/servers.sh");
    }
    value
}

/// A server that does not answer fails the test instead of holding it.
fn limited() -> Cancel {
    let cancel = Cancel::new();
    let late = cancel.clone();
    thread::spawn(move || {
        thread::sleep(TIMEOUT);
        late.cancel();
    });
    cancel
}

fn check(storage: &dyn Storage, folder: &[u8]) {
    let cancel = limited();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    let there: BTreeSet<String> = fs::read_dir(&corpus)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with('.'))
        .collect();
    let mut found = BTreeSet::new();
    let mut size = None;
    storage
        .list(
            &VPath::remote(folder),
            ListOpts::default(),
            &cancel,
            &mut |page| {
                for entry in page.entries {
                    let name = entry.name.display().into_owned();
                    if name == PICTURE {
                        assert!(entry.stat.mtime_ns.is_some());
                        size = entry.stat.size;
                    }
                    found.insert(name);
                }
                Ok(())
            },
        )
        .unwrap();
    // copyparty leaves hidden files out unless the account may see them.
    found.retain(|name| !name.starts_with('.'));
    assert_eq!(found, there);

    let bytes = fs::read(corpus.join(PICTURE)).unwrap();
    assert_eq!(size, Some(bytes.len() as u64));
    let mut path = folder.to_vec();
    path.extend_from_slice(format!("/{PICTURE}").as_bytes());
    let path = VPath::remote(path);
    let file = storage.open_ranged(&path, None, &cancel).unwrap();
    let mut slice = [0; 1_000];
    let count = file.read_at(500, &mut slice, &cancel).unwrap();
    assert_eq!(count, slice.len());
    assert!(slice == bytes[500..1_500]);
    let whole = storage.open(&path, 1 << 30, &cancel).unwrap();
    assert!(whole.whole().unwrap() == bytes);
    // The date of a single request is the same as in the listing.
    let stat = storage.stat(&path, &cancel).unwrap();
    assert_eq!(stat.size, size);
    assert_eq!(stat.mtime_ns, whole.version().mtime_ns);
}

#[test]
fn copyparty_lists_and_reads() {
    let (Some(url), Some(password)) = (
        setting("FM_TEST_COPYPARTY"),
        setting("FM_TEST_COPYPARTY_PASSWORD"),
    ) else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    let RemoteUrl {
        connection, path, ..
    } = RemoteUrl::parse(&url).unwrap();
    net.set_password(&connection, Some(Secret::new(password)));
    check(&net.open(&connection).unwrap(), &path);

    net.set_password(&connection, Some(Secret::new("wrong")));
    let storage = net.open(&connection).unwrap();
    let path = VPath::remote(path);
    let mut page = |_| Ok(());
    let error = storage
        .list(&path, ListOpts::default(), &limited(), &mut page)
        .unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::AuthFailed);
}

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
