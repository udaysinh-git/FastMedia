//! Transfers and changes on real servers, which `.github/copyparty.sh` and `.github/servers.sh`
//! start. Each test works in a folder of its own that it has made there.
#![cfg(all(feature = "ftp", feature = "sftp", feature = "smb"))]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::env;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use fm_config::{Connection, Protocol};
use fm_core::{Cancel, GridSource, Location, PlaceId, Size, Trust, VPath, VfsErrorKind};
use fm_engine::{
    Answer, Choice, Command, Engine, EngineConfig, Event, FileOp, FileReport, FolderView, OpId,
    Search, SearchHit, SearchNews, Transfer,
};
use fm_testkit::SlowProxy;

const LIMIT: Duration = Duration::from_secs(300);
const DESK: u16 = 3925;

fn setting(name: &str) -> Option<String> {
    let value = env::var(name).ok();
    if value.is_none() {
        eprintln!("skipped: {name} is not set, see .github/copyparty.sh");
    }
    value
}

/// An engine that has opened a folder on a server.
struct Desk {
    engine: Engine,
    woken: Receiver<()>,
    /// The folder of this test on the server.
    there: Location,
    /// The same folder on the disk of the server.
    disk: PathBuf,
    here: PathBuf,
}

struct Server {
    connection: Connection,
    password: String,
    /// The path of the folder for all tests in the address.
    base: String,
    disk: PathBuf,
}

impl Server {
    fn copyparty(port: u16) -> Option<Self> {
        let mut connection = Connection::new(Protocol::Copyparty, "127.0.0.1");
        connection.port = port;
        Some(Self {
            connection,
            password: setting("FM_TEST_COPYPARTY_PASSWORD")?,
            base: "/desk".into(),
            disk: setting("FM_TEST_DESK")?.into(),
        })
    }

    /// The same copyparty as a WebDAV server.
    fn copyparty_as_webdav() -> Option<Self> {
        let mut server = Self::copyparty(DESK)?;
        server.connection = Connection::new(Protocol::Webdav, "127.0.0.1");
        server.connection.port = DESK;
        server.connection.user = "viewer".into();
        Some(server)
    }

    fn rclone() -> Option<Self> {
        let mut connection = Connection::new(Protocol::Webdav, "127.0.0.1");
        connection.port = 3940;
        connection.user = "viewer".into();
        Some(Self {
            connection,
            password: setting("FM_TEST_DAV_PASSWORD")?,
            base: "/desk".into(),
            disk: setting("FM_TEST_DAV_DESK")?.into(),
        })
    }

    /// The program that the settings name, with the remotes of its own configuration.
    fn own_rclone() -> Option<Self> {
        setting("FM_TEST_RCLONE")?;
        Some(Self {
            connection: Connection::new(Protocol::Rclone, "rclone"),
            password: String::new(),
            base: "/plain/desk".into(),
            disk: setting("FM_TEST_RCLONE_DESK")?.into(),
        })
    }

    fn samba() -> Option<Self> {
        let mut connection = Connection::new(Protocol::Smb, "127.0.0.1");
        connection.port = 4450;
        connection.user = "viewer".into();
        Some(Self {
            connection,
            password: setting("FM_TEST_SMB_PASSWORD")?,
            base: "/media/desk".into(),
            disk: setting("FM_TEST_SMB_DESK")?.into(),
        })
    }

    /// The same copyparty as an FTP server.
    fn copyparty_as_ftp() -> Option<Self> {
        let mut server = Self::copyparty(DESK)?;
        server.connection = Connection::new(Protocol::Ftp, "127.0.0.1");
        server.connection.port = 3921;
        server.connection.user = "viewer".into();
        Some(server)
    }

    fn vsftpd() -> Option<Self> {
        let disk = setting("FM_TEST_FTPS_DESK")?;
        let mut connection = Connection::new(Protocol::Ftps, "127.0.0.1");
        connection.port = 2121;
        connection.user = "viewer".into();
        Some(Self {
            connection,
            password: setting("FM_TEST_SFTP_PASSWORD")?,
            base: disk.clone(),
            disk: disk.into(),
        })
    }

    fn sftp() -> Option<Self> {
        let disk = setting("FM_TEST_SFTP_DESK")?;
        let mut connection = Connection::new(Protocol::Sftp, "127.0.0.1");
        connection.port = 2222;
        connection.user = "viewer".into();
        Some(Self {
            connection,
            password: setting("FM_TEST_SFTP_PASSWORD")?,
            base: disk.clone(),
            disk: disk.into(),
        })
    }
}

impl Desk {
    /// `name` is the folder of the test. It stays when an earlier desk has made it.
    fn new(server: &Server, name: &str, data: &Path) -> Self {
        let (wake, woken) = channel();
        let config = EngineConfig {
            canvas: Size::new(64, 64),
            cache_bytes: Some(1 << 20),
        };
        let wake = move || {
            // The test may have ended.
            let _ = wake.send(());
        };
        if let Ok(program) = env::var("FM_TEST_RCLONE") {
            let folder = data.join("data/config");
            fs::create_dir_all(&folder).unwrap();
            let text = format!("[remote]\nrclone_path = '{program}'\n");
            fs::write(folder.join("settings.toml"), text).unwrap();
        }
        let engine = Engine::start(config, Arc::new(wake));
        engine.set_data_dir(Some(data.join("data")));
        let servers = engine.servers();
        servers.set_trust_prompt(Arc::new(|_| Trust::Once));
        servers.set_password(&server.connection, server.password.clone());
        let here = data.join("here");
        fs::create_dir_all(&here).unwrap();
        let mut desk = Self {
            engine,
            woken,
            there: at(&here),
            disk: server.disk.join(name),
            here,
        };
        let base = server.connection.url(server.base.as_bytes());
        desk.engine.send(Command::OpenUrl {
            url: format!("{base}/"),
            view: FolderView::default(),
            first: None,
        });
        let end = Instant::now() + LIMIT;
        let mut events = Vec::new();
        'open: loop {
            desk.engine.drain(&mut events);
            for event in events.drain(..) {
                match event {
                    Event::SetOpened { .. } => break 'open,
                    Event::OpenFailed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
            desk.sleep(end);
        }
        let base = desk.engine.servers().at(&base).unwrap();
        if !desk.disk.exists() {
            let parent = base.clone();
            let (name, items) = (name.to_owned(), Vec::new());
            let made = desk.run(FileOp::NewFolder {
                parent,
                name,
                items,
            });
            assert!(made.failed.is_empty(), "{:?}", made.failed);
        }
        desk.there = below(&base, name);
        desk
    }

    fn sleep(&self, end: Instant) {
        let left = end.saturating_duration_since(Instant::now());
        self.woken.recv_timeout(left).expect("too late");
    }

    fn start(&self, op: FileOp) -> OpId {
        self.engine.send(Command::File(op))
    }

    /// Waits for the end of an operation. `each` gets the other events.
    fn finish(&self, op: OpId, mut each: impl FnMut(&Event)) -> FileReport {
        let end = Instant::now() + LIMIT;
        let mut events = Vec::new();
        loop {
            self.engine.drain(&mut events);
            for event in events.drain(..) {
                if let Event::FilesDone { op: done, report } = &event
                    && *done == op
                {
                    return (**report).clone();
                }
                each(&event);
            }
            self.sleep(end);
        }
    }

    fn run(&self, op: FileOp) -> FileReport {
        let op = self.start(op);
        self.finish(op, |event| {
            assert!(!matches!(event, Event::FileConflict { .. }), "{event:?}");
        })
    }

    fn file(&self, name: &str, bytes: &[u8]) -> Location {
        let path = self.here.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = File::create(&path).unwrap();
        file.write_all(bytes).unwrap();
        file.set_modified(old()).unwrap();
        at(&path)
    }

    fn there(&self, name: &str) -> Location {
        below(&self.there, name)
    }

    fn close(self) {
        self.engine.shutdown(Duration::from_secs(20));
    }
}

fn old() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)
}

fn at(path: &Path) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

fn below(folder: &Location, name: &str) -> Location {
    let folder_path = String::from_utf8(folder.path.as_bytes().to_vec()).unwrap();
    Location {
        path: VPath::remote(format!("{folder_path}/{name}")),
        ..folder.clone()
    }
}

/// Bytes that are nowhere the same.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut bytes = Vec::with_capacity(len + 8);
    while bytes.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend(state.to_le_bytes());
    }
    bytes.truncate(len);
    bytes
}

fn copy(items: &[&Location], to: &Location) -> FileOp {
    transfer(items, to, Transfer::Copy)
}

fn transfer(items: &[&Location], to: &Location, how: Transfer) -> FileOp {
    FileOp::Transfer {
        items: items.iter().map(|item| (*item).clone()).collect(),
        to: to.clone(),
        how,
    }
}

fn good(report: &FileReport) {
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(!report.cancelled);
}

/// What a user does with the files of a server.
fn works(server: &Server) {
    let data = tempfile::tempdir().unwrap();
    // Two protocols can lead to the same folder.
    let name = format!("works-{}", server.connection.protocol.scheme());
    let desk = Desk::new(server, &name, data.path());
    let picture = noise(3_000_000, 5);
    let a = desk.file("album/a b+c&d.jpg", &picture);
    desk.file("album/inside/\u{fc}.txt", b"second");
    desk.file("album/empty.txt", b"");
    let album = at(&desk.here.join("album"));

    // Up, with the dates.
    good(&desk.run(copy(&[&album], &desk.there)));
    let up = desk.disk.join("album");
    assert_eq!(fs::read(up.join("a b+c&d.jpg")).unwrap(), picture);
    assert_eq!(fs::read(up.join("inside/\u{fc}.txt")).unwrap(), b"second");
    assert_eq!(fs::read(up.join("empty.txt")).unwrap(), b"");
    let changed = fs::metadata(up.join("a b+c&d.jpg")).unwrap().modified();
    // rclone takes no date with a file.
    let keeps_dates = server.connection.protocol != Protocol::Rclone;
    if keeps_dates {
        assert_eq!(changed.unwrap(), old());
    }
    let names = fs::read_dir(&up).unwrap().count();
    assert_eq!(names, 3, "a part stays");

    // A conflict asks once, and the answer counts for the others.
    let b = desk.file("album/empty.txt", b"not empty");
    let mut asked = 0;
    let op = desk.start(copy(&[&a, &b], &desk.there("album")));
    let report = desk.finish(op, |event| {
        if let Event::FileConflict { op, .. } = event {
            asked += 1;
            let (choice, for_all) = (Choice::KeepBoth, true);
            let answer = Answer { choice, for_all };
            let op = *op;
            desk.engine.send(Command::AnswerConflict { op, answer });
        }
    });
    good(&report);
    assert_eq!((asked, report.created.len()), (1, 2));
    assert_eq!(fs::read(up.join("empty (2).txt")).unwrap(), b"not empty");
    let op = desk.start(copy(&[&b], &desk.there("album")));
    good(&desk.finish(op, |event| {
        if let Event::FileConflict { op, .. } = event {
            let (choice, for_all) = (Choice::Replace, false);
            let answer = Answer { choice, for_all };
            let op = *op;
            desk.engine.send(Command::AnswerConflict { op, answer });
        }
    }));
    assert_eq!(fs::read(up.join("empty.txt")).unwrap(), b"not empty");

    // Another name, and one that is taken.
    let item = desk.there("album/a b+c&d.jpg");
    let name = "a#1 100%.jpg".to_owned();
    good(&desk.run(FileOp::Rename { item, name }));
    assert!(up.join("a#1 100%.jpg").is_file());
    let (item, name) = (desk.there("album/a#1 100%.jpg"), "empty.txt".to_owned());
    let report = desk.run(FileOp::Rename { item, name });
    let kind = &report.failed[0].1.kind;
    assert!(matches!(kind, VfsErrorKind::AlreadyExists), "{kind:?}");
    assert_eq!(fs::read(up.join("empty.txt")).unwrap(), b"not empty");

    // From one folder of the server to another one.
    let picture_there = desk.there("album/a#1 100%.jpg");
    good(&desk.run(copy(&[&picture_there], &desk.there)));
    assert_eq!(fs::read(desk.disk.join("a#1 100%.jpg")).unwrap(), picture);
    let to = desk.there("album/inside");
    let top = desk.there("a#1 100%.jpg");
    good(&desk.run(transfer(&[&top], &to, Transfer::Move)));
    assert!(!desk.disk.join("a#1 100%.jpg").exists());
    assert_eq!(fs::read(up.join("inside/a#1 100%.jpg")).unwrap(), picture);

    // Down, with the folder.
    let down = desk.here.join("down");
    fs::create_dir(&down).unwrap();
    good(&desk.run(copy(&[&desk.there("album")], &at(&down))));
    let copied = down.join("album/inside/a#1 100%.jpg");
    assert_eq!(fs::read(&copied).unwrap(), picture);
    if keeps_dates {
        assert_eq!(fs::metadata(&copied).unwrap().modified().unwrap(), old());
    }
    good(&desk.run(transfer(&[&picture_there], &at(&down), Transfer::Move)));
    assert_eq!(fs::read(down.join("a#1 100%.jpg")).unwrap(), picture);
    assert!(!up.join("a#1 100%.jpg").exists());

    // For good.
    let items = vec![desk.there("album")];
    let report = desk.run(FileOp::Delete { items });
    good(&report);
    assert_eq!(report.gone.len(), 1);
    assert!(!up.exists());
    let items = vec![desk.there("album")];
    let report = desk.run(FileOp::Trash { items });
    let kind = &report.failed[0].1.kind;
    assert!(matches!(kind, VfsErrorKind::Unsupported), "{kind:?}");
    desk.close();
}

#[test]
fn files_of_a_copyparty_can_be_changed() {
    if let Some(server) = Server::copyparty(DESK) {
        works(&server);
    }
}

#[test]
fn files_of_a_copyparty_can_be_changed_over_webdav() {
    if let Some(server) = Server::copyparty_as_webdav() {
        works(&server);
    }
}

#[test]
fn files_of_an_rclone_can_be_changed_over_webdav() {
    if let Some(server) = Server::rclone() {
        works(&server);
    }
}

#[test]
fn files_of_an_sftp_server_can_be_changed() {
    if let Some(server) = Server::sftp() {
        works(&server);
    }
}

#[test]
fn files_of_a_windows_share_can_be_changed() {
    if let Some(server) = Server::samba() {
        works(&server);
    }
}

#[test]
fn files_of_a_copyparty_can_be_changed_over_ftp() {
    if let Some(server) = Server::copyparty_as_ftp() {
        works(&server);
    }
}

#[test]
fn files_of_an_ftps_server_can_be_changed() {
    if let Some(server) = Server::vsftpd() {
        works(&server);
    }
}

#[test]
fn files_behind_rclone_can_be_changed() {
    if let Some(server) = Server::own_rclone() {
        works(&server);
    }
}

#[test]
fn a_place_for_reading_only_gets_no_request_for_a_change() {
    let Some(mut server) = Server::copyparty(DESK) else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    // The folder has to be there.
    Desk::new(&server, "only", data.path()).close();
    let proxy = SlowProxy::new(DESK, Duration::ZERO).unwrap();
    server.connection.port = proxy.port();
    server.connection.read_only = true;
    // As the dialog does. No password is stored.
    let paths = fm_config::Paths::resolve(Some(data.path().join("data")));
    let mut saved = fm_config::Connections::default();
    saved.set(server.connection.clone());
    saved.save(&paths).unwrap();
    let desk = Desk::new(&server, "only", data.path());
    let file = desk.file("a.txt", b"a");
    fs::write(desk.disk.join("b.txt"), b"b").unwrap();
    let b = desk.there("b.txt");
    assert!(desk.engine.servers().is_read_only(&b));
    let before = proxy.traffic().requests.len();
    let ops = [
        copy(&[&file], &desk.there),
        transfer(&[&b], &at(&desk.here), Transfer::Move),
        FileOp::Delete {
            items: vec![b.clone()],
        },
        FileOp::Rename {
            item: b.clone(),
            name: "c.txt".into(),
        },
        FileOp::NewFolder {
            parent: desk.there.clone(),
            name: "new".into(),
            items: Vec::new(),
        },
    ];
    for op in ops {
        let report = desk.run(op);
        let kind = &report.failed[0].1.kind;
        assert!(matches!(kind, VfsErrorKind::ReadOnly), "{kind:?}");
    }
    let after = proxy.traffic().requests;
    assert_eq!(after.len(), before, "{after:?}");
    assert_eq!(fs::read(desk.disk.join("b.txt")).unwrap(), b"b");
    desk.close();
}

#[test]
fn a_refusal_of_the_server_is_told() {
    let Some(mut server) = Server::copyparty(DESK) else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    Desk::new(&server, "guest", data.path()).close();
    server.password = setting("FM_TEST_COPYPARTY_GUEST").unwrap();
    let desk = Desk::new(&server, "guest", data.path());
    fs::write(desk.disk.join("b.txt"), b"b").unwrap();
    let file = desk.file("a.txt", b"a");
    for op in [
        copy(&[&file], &desk.there),
        FileOp::Delete {
            items: vec![desk.there("b.txt")],
        },
        FileOp::Rename {
            item: desk.there("b.txt"),
            name: "c.txt".into(),
        },
    ] {
        let report = desk.run(op);
        assert_eq!(report.failed.len(), 1, "{:?}", report.op);
        eprintln!("{:?}", report.failed[0].1);
    }
    assert_eq!(fs::read(desk.disk.join("b.txt")).unwrap(), b"b");
    assert!(!desk.disk.join("a.txt").exists());
    desk.close();
}

/// Waits until less than `left` bytes have to be sent or read.
fn until(desk: &Desk, op: OpId, left: u64) {
    let end = Instant::now() + LIMIT;
    let mut events = Vec::new();
    loop {
        desk.engine.drain(&mut events);
        for event in events.drain(..) {
            match event {
                Event::FileProgress { op: now, progress }
                    if now == op && progress.bytes_left < left =>
                {
                    return;
                }
                Event::FilesDone { report, .. } => panic!("over too early: {report:?}"),
                _ => {}
            }
        }
        desk.sleep(end);
    }
}

/// Saves a large file while the server and the program are started again, and compares it.
#[test]
fn a_large_copy_survives_the_server_and_the_program() {
    let Some(mut server) = Server::copyparty(DESK) else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    Desk::new(&server, "large", data.path()).close();
    // The other systems have less room and slower disks.
    let blocks: u64 = if cfg!(target_os = "linux") { 512 } else { 100 };
    let size = blocks * (4 << 20);
    let original = server.disk.join("large/film.bin");
    let mut file = File::create(&original).unwrap();
    let mut block = noise(4 << 20, 11);
    for index in 0..blocks {
        block[..8].copy_from_slice(&index.to_le_bytes());
        file.write_all(&block).unwrap();
    }
    drop(file);

    let proxy = SlowProxy::new(DESK, Duration::from_millis(20)).unwrap();
    server.connection.port = proxy.port();
    let desk = Desk::new(&server, "large", data.path());
    let film = desk.there("film.bin");
    let op = desk.start(copy(&[&film], &at(&desk.here)));
    until(&desk, op, size / 4 * 3);
    proxy.cut(true);
    thread::sleep(Duration::from_secs(8));
    proxy.cut(false);
    until(&desk, op, size / 2);
    // The program ends in the middle.
    desk.close();

    let part = fs::read_dir(data.path().join("here")).unwrap();
    let part = part.map(|file| file.unwrap()).next().unwrap();
    let there = part.metadata().unwrap().len();
    assert!(there >= size / 2, "{there} bytes are kept");
    let before = proxy.traffic().bytes;
    let desk = Desk::new(&server, "large", data.path());
    let mut left = desk.engine.servers().unfinished();
    assert_eq!(left.len(), 1);
    good(&desk.run(left.remove(0)));
    let read = proxy.traffic().bytes - before;
    assert!(
        read < size - there + (64 << 20),
        "{read} bytes are read again"
    );
    assert_eq!(desk.engine.servers().unfinished().len(), 0);
    let mut copied = File::open(desk.here.join("film.bin")).unwrap();
    let mut found = vec![0; 4 << 20];
    for index in 0..blocks {
        block[..8].copy_from_slice(&index.to_le_bytes());
        copied.read_exact(&mut found).unwrap();
        assert!(found == block, "block {index} is wrong");
    }
    assert_eq!(copied.read(&mut found).unwrap(), 0);
    assert_eq!(fs::read_dir(&desk.here).unwrap().count(), 1);
    desk.close();
    fs::remove_file(original).unwrap();
}

/// Into which both this test and the user of the server can write.
fn open_folder(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o777)).unwrap();
    }
}

/// The files come here once, and what another program has made of them stays.
#[test]
fn files_go_to_other_programs() {
    let Some(server) = Server::sftp() else {
        return;
    };
    open_folder(&server.disk.join("handed"));
    let data = tempfile::tempdir().unwrap();
    let desk = Desk::new(&server, "handed", data.path());
    let names = ["a.jpg", "b c.jpg", "album/d.jpg"];
    for (index, name) in names.iter().enumerate() {
        let path = desk.disk.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, noise(2 << 20, index as u64 + 9)).unwrap();
    }
    let items = ["a.jpg", "b c.jpg", "album"].map(|name| desk.there(name));
    let ask = |most| {
        desk.run(FileOp::HandOver {
            items: items.to_vec(),
            most,
        })
    };
    let refused = ask(Some((6 << 20) - 1));
    assert_eq!(refused.failed[0].1.kind, VfsErrorKind::TooLarge);
    let first = ask(Some(6 << 20));
    good(&first);
    let made: Vec<_> = first.created.iter().map(|at| at.path.as_local()).collect();
    let made: Vec<_> = made
        .into_iter()
        .map(|path| path.unwrap().to_owned())
        .collect();
    assert_eq!(made.len(), 3);
    for (made, name) in made.iter().zip(["a.jpg", "b c.jpg", "album"]) {
        assert_eq!(made.file_name().unwrap(), name);
    }
    let here = fs::read(made[2].join("d.jpg")).unwrap();
    assert!(here == fs::read(desk.disk.join("album/d.jpg")).unwrap());
    // Nothing is read again, and a changed file is not lost.
    assert_eq!(ask(None).created, first.created);
    fs::write(&made[0], "edited").unwrap();
    let second = ask(None);
    assert_ne!(second.created[0], first.created[0]);
    assert_eq!(second.created[1..], first.created[1..]);
    assert_eq!(fs::read(&made[0]).unwrap(), b"edited");

    let (wake, woken) = channel();
    let measure = desk.engine.servers().measure(&desk.there, move || {
        let _ = wake.send(());
    });
    let measure = measure.unwrap();
    woken.recv_timeout(LIMIT).unwrap();
    let size = measure.result().unwrap().unwrap();
    assert_eq!((size.folders, size.files), (1, 3));
    assert_eq!((size.bytes, size.closed), (6 << 20, 0));
    desk.close();
}

/// An archive of 5 GB, of which nearly all is one empty film without room on the disk.
fn large_zip(path: &Path, pictures: &[(&str, Vec<u8>)]) {
    let film = 5 << 30;
    let mut file = File::create(path).unwrap();
    let mut directory = Vec::new();
    let mut add = |name: &str, bytes: Option<&[u8]>| {
        let offset = file.stream_position().unwrap();
        let size = bytes.map_or(film, |bytes| bytes.len() as u64);
        let mut long = vec![1, 0, 24, 0];
        for number in [size, size, offset] {
            long.extend(number.to_le_bytes());
        }
        let mut about = vec![45, 0, 0, 8, 0, 0, 0, 0, 0x22, 0x58, 0, 0, 0, 0];
        about.extend([0xff; 8]);
        about.extend((name.len() as u16).to_le_bytes());
        about.extend((long.len() as u16).to_le_bytes());
        file.write_all(b"PK\x03\x04").unwrap();
        file.write_all(&about).unwrap();
        file.write_all(name.as_bytes()).unwrap();
        file.write_all(&long).unwrap();
        match bytes {
            Some(bytes) => file.write_all(bytes).unwrap(),
            None => {
                let end = file.stream_position().unwrap() + film;
                file.set_len(end).unwrap();
                file.seek(SeekFrom::Start(end)).unwrap();
            }
        }
        directory.extend(b"PK\x01\x02\x2d\0");
        directory.extend(&about);
        directory.extend([0; 10]);
        directory.extend([0xff; 4]);
        directory.extend(name.as_bytes());
        directory.extend(&long);
    };
    add("film.mkv", None);
    for (name, bytes) in pictures {
        add(name, Some(bytes));
    }
    let start = file.stream_position().unwrap();
    let (count, size) = (pictures.len() as u64 + 1, directory.len() as u64);
    let mut end = directory;
    end.extend(b"PK\x06\x06");
    end.extend(44u64.to_le_bytes());
    end.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for number in [count, count, size, start] {
        end.extend(number.to_le_bytes());
    }
    end.extend(b"PK\x06\x07\0\0\0\0");
    end.extend((start + size).to_le_bytes());
    end.extend([1, 0, 0, 0]);
    end.extend(b"PK\x05\x06\0\0\0\0");
    end.extend([0xff; 12]);
    end.extend([0, 0]);
    file.write_all(&end).unwrap();
}

/// Only what is needed of a large archive comes over the network.
#[test]
fn a_picture_in_a_large_archive_opens() {
    let Some(mut server) = Server::sftp() else {
        return;
    };
    open_folder(&server.disk.join("packed"));
    let data = tempfile::tempdir().unwrap();
    Desk::new(&server, "packed", data.path()).close();
    let names = ["trip/1.jpg", "trip/2.jpg", "trip/3.jpg"];
    let pictures = names.map(|name| (name, noise(3 << 20, name.len() as u64 + 40)));
    let zip = server.disk.join("packed/large.zip");
    large_zip(&zip, &pictures);
    let proxy = SlowProxy::new(server.connection.port, Duration::from_millis(5)).unwrap();
    server.connection.port = proxy.port();
    let desk = Desk::new(&server, "packed", data.path());
    let (archive, cancel) = (desk.there("large.zip"), Cancel::new());
    let trip = below(&archive, "trip");

    // The folder in the archive is a list of three, between which the viewer goes on.
    let set = desk.engine.send(Command::OpenFolder {
        at: trip.clone(),
        view: FolderView::default(),
        first: None,
    });
    let end = Instant::now() + LIMIT;
    let mut events = Vec::new();
    let mut opened = None;
    let shown = loop {
        desk.engine.drain(&mut events);
        for event in events.drain(..) {
            match event {
                Event::SetOpened { op, set: new, .. } if op == set => opened = Some(new),
                Event::OpenFailed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        let found = opened.and_then(|set| desk.engine.snapshot(set));
        if let Some(found) = found.filter(|found| found.len() == 3) {
            break found;
        }
        desk.sleep(end);
    };
    for (index, (_, bytes)) in pictures.iter().enumerate() {
        let item = shown.item_at(index).unwrap();
        let at = shown.store.location(item.slot).unwrap();
        let before = proxy.traffic().bytes;
        let servers = desk.engine.servers();
        assert!(servers.read_whole(&at, 1 << 30, &cancel).unwrap() == *bytes);
        assert!(proxy.traffic().bytes - before < bytes.len() as u64 + (2 << 20));
    }
    // All three, and each with less than 5 MB beside it.
    let read = proxy.traffic().bytes;
    assert!(read < (9 + 5) << 20, "{read} bytes");

    let second = below(&trip, "2.jpg");
    good(&desk.run(copy(&[&second], &at(&desk.here))));
    assert!(fs::read(desk.here.join("2.jpg")).unwrap() == pictures[1].1);
    // To another folder of the server.
    good(&desk.run(copy(&[&second], &desk.there)));
    assert!(fs::read(desk.disk.join("2.jpg")).unwrap() == pictures[1].1);
    // Nothing in it can be changed.
    let before = fs::metadata(&zip).unwrap().modified().unwrap();
    let items = vec![second.clone()];
    let report = desk.run(FileOp::Delete { items });
    assert_eq!(report.failed[0].1.kind, VfsErrorKind::ReadOnly);
    let report = desk.run(transfer(&[&second], &at(&desk.here), Transfer::Move));
    assert!(report.moved.is_empty());
    let file = desk.file("new.jpg", b"new");
    assert!(desk.run(copy(&[&file], &trip)).created.is_empty());
    assert_eq!(fs::metadata(&zip).unwrap().modified().unwrap(), before);
    desk.close();
    fs::remove_file(zip).unwrap();
}

/// The server goes away in the middle of an upload, which then sends only what is missing.
#[test]
fn an_upload_goes_on_where_it_was_cut() {
    let Some(mut server) = Server::copyparty(DESK) else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    Desk::new(&server, "cut", data.path()).close();
    let proxy = SlowProxy::new(DESK, Duration::from_millis(20)).unwrap();
    server.connection.port = proxy.port();
    let desk = Desk::new(&server, "cut", data.path());
    let bytes = noise(60 << 20, 3);
    let file = desk.file("film.bin", &bytes);
    let op = desk.start(copy(&[&file], &desk.there));
    until(&desk, op, 30 << 20);
    proxy.cut(true);
    thread::sleep(Duration::from_secs(8));
    proxy.cut(false);
    good(&desk.finish(op, |_| {}));
    assert!(fs::read(desk.disk.join("film.bin")).unwrap() == bytes);
    let sent = proxy.traffic().requests;
    let sent = sent.iter().filter(|one| one.starts_with("POST")).count();
    // Sixty pieces, the offers before and after them, and what was on its way.
    assert!((60..75).contains(&sent), "{sent} requests");
    desk.close();
}

/// Bytes of all files below a folder.
fn on_disk(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten();
    let sizes = entries.map(|entry| {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            on_disk(&entry.path())
        } else {
            entry.metadata().unwrap().len()
        }
    });
    sizes.sum()
}

/// A folder that stays opens without its server, also after other files have filled the space for
/// kept files. The numbers on the storage page are those of the disk.
#[test]
fn a_folder_kept_offline_opens_without_its_server() {
    let (Some(mut server), Some(other)) = (Server::copyparty(DESK), Server::copyparty_as_webdav())
    else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    Desk::new(&server, "keep", data.path()).close();
    let folder = server.disk.join("keep");
    fs::create_dir_all(folder.join("below")).unwrap();
    let files: Vec<_> = (0..14).map(|at| noise(900 << 10, at + 40)).collect();
    fs::write(folder.join("a.jpg"), &files[0]).unwrap();
    fs::write(folder.join("below/b.jpg"), &files[1]).unwrap();
    fs::create_dir_all(server.disk.join("fill")).unwrap();
    for (at, bytes) in files.iter().enumerate() {
        fs::write(server.disk.join(format!("fill/{at}.jpg")), bytes).unwrap();
    }

    let proxy = SlowProxy::new(DESK, Duration::from_millis(1)).unwrap();
    server.connection.port = proxy.port();
    let desk = Desk::new(&server, "fill", data.path());
    let base = desk
        .engine
        .servers()
        .at(&server.connection.url(b"/desk"))
        .unwrap();
    let keep = below(&base, "keep");
    let report = desk.run(FileOp::KeepOffline {
        folder: keep.clone(),
    });
    good(&report);
    assert_eq!(report.created.len(), 2);
    fm_core::tune::ORIGINALS_MB.set(8.0);
    let servers = desk.engine.servers();
    let cancel = fm_core::Cancel::new();
    for (at, bytes) in files.iter().enumerate() {
        let file = desk.there(&format!("{at}.jpg"));
        assert!(servers.read_whole(&file, 1 << 30, &cancel).unwrap() == *bytes);
    }
    desk.close();
    // The same files over another protocol are another place.
    let desk = Desk::new(&other, "fill", data.path());
    for at in 0..2 {
        let file = desk.there(&format!("{at}.jpg"));
        desk.engine
            .servers()
            .read_whole(&file, 1 << 30, &cancel)
            .unwrap();
    }
    let servers = desk.engine.servers();
    let connections = [&server.connection, &other.connection];
    let sizes = |of: &dyn Fn(&Connection) -> u64| connections.map(of);
    let kept = sizes(&|connection| servers.kept(connection));
    let offline = sizes(&|connection| servers.kept_offline(connection));
    let cache = data.path().join("data/cache");
    let near = |told: u64, name: &[&str]| {
        let there: u64 = name.iter().map(|name| on_disk(&cache.join(name))).sum();
        assert!(told.abs_diff(there) <= there / 100, "{told} of {there}");
    };
    near(kept.iter().sum(), &["originals", "listings"]);
    near(offline.iter().sum(), &["offline"]);
    assert!(kept.iter().all(|size| *size > 0), "{kept:?}");
    assert!(offline[0] > 2 * (900 << 10) && offline[1] == 0);
    servers.forget_files(&server.connection).unwrap();
    assert_eq!(servers.kept(&server.connection), 0);
    assert_eq!(servers.kept(&other.connection), kept[1]);
    assert_eq!(servers.kept_offline(&server.connection), offline[0]);
    desk.close();

    proxy.cut(true);
    server.base = "/desk/keep".into();
    server.disk = folder;
    let desk = Desk::new(&server, "below", data.path());
    let servers = desk.engine.servers();
    let read = |file: &Location| servers.read_whole(file, 1 << 30, &cancel).unwrap();
    assert!(read(&desk.there("b.jpg")) == files[1]);
    assert!(servers.is_here(&desk.there("b.jpg")) || servers.is_offline_folder(&desk.there));
    servers.drop_offline(&keep).unwrap();
    assert_eq!(servers.kept_offline(&server.connection), 0);
    assert!(!servers.is_offline_folder(&desk.there));
    desk.close();
}

/// What a search has found when `is_enough`, or at its end.
fn found(
    desk: &Desk,
    text: &str,
    is_enough: impl Fn(&[SearchHit]) -> bool,
) -> (Search, Vec<SearchHit>) {
    let (wake, woken) = channel();
    let wake = std::sync::Mutex::new(wake);
    let wake = move || {
        let _ = wake.lock().unwrap().send(());
    };
    let search = desk.engine.servers().search(text, Arc::new(wake)).unwrap();
    let mut hits = Vec::new();
    loop {
        let is_over = search.is_over();
        for news in search.news() {
            match news {
                SearchNews::Found(new) => hits.extend(new),
                SearchNews::Failed { place, error, .. } => panic!("{place}: {error}"),
            }
        }
        if is_over || is_enough(&hits) {
            return (search, hits);
        }
        woken.recv_timeout(LIMIT).unwrap();
    }
}

/// Saves a place without its password, which stays in the memory.
fn save(desk: &Desk, server: &Server) {
    let servers = desk.engine.servers();
    servers.save(&server.connection, None).unwrap();
    servers.set_password(&server.connection, server.password.clone());
}

#[test]
fn one_search_finds_names_on_two_servers() {
    let (Some(party), Some(ssh)) = (Server::copyparty(DESK), Server::sftp()) else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    let desk = Desk::new(&party, "search", data.path());
    for server in [&party, &ssh] {
        let deep = server.disk.join("search/one/two");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("Needle 7 in hay.jpg"), "x").unwrap();
    }
    // One with an index, which is asked for a file of the corpus.
    let mut indexed = Server::copyparty(3932).unwrap();
    indexed.connection.folder = "/corpus".into();
    for server in [&party, &ssh, &indexed] {
        let mut server = Server {
            connection: server.connection.clone(),
            password: server.password.clone(),
            base: server.base.clone(),
            disk: server.disk.clone(),
        };
        if server.connection.folder.is_empty() {
            server.connection.folder.clone_from(&server.base);
        }
        save(&desk, &server);
    }
    let (_, hits) = found(&desk, "hay needle", |_| false);
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert!(hits.iter().all(|hit| hit.name == "Needle 7 in hay.jpg"));
    assert_ne!(hits[0].place, hits[1].place);

    let begun = Instant::now();
    loop {
        let (_, hits) = found(&desk, "a.jpg", |_| false);
        if hits.iter().any(|hit| hit.open.contains(":3932/corpus/")) {
            break;
        }
        // The server has read its files a moment after its start.
        assert!(begun.elapsed() < Duration::from_secs(60), "{hits:?}");
        thread::sleep(Duration::from_secs(2));
    }
    desk.close();
}

#[test]
fn a_closed_search_asks_no_more() {
    let Some(mut server) = Server::copyparty(DESK) else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    Desk::new(&server, "deep", data.path()).close();
    for index in 0..400 {
        let folder = format!("deep/{index}/needle/{index}");
        fs::create_dir_all(server.disk.join(folder)).unwrap();
    }
    let proxy = SlowProxy::new(DESK, Duration::from_millis(20)).unwrap();
    server.connection.port = proxy.port();
    server.connection.folder = "/desk/deep".into();
    let desk = Desk::new(&server, "deep", data.path());
    save(&desk, &server);
    let (search, _) = found(&desk, "needle", |hits| hits.len() > 10);
    drop(search);
    thread::sleep(Duration::from_secs(1));
    let before = proxy.traffic().bytes;
    thread::sleep(Duration::from_secs(1));
    assert_eq!(proxy.traffic().bytes, before);
    desk.close();
    fs::remove_dir_all(server.disk.join("deep")).unwrap();
}
