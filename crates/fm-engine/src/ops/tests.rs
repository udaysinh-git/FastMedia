//! With real files in a folder that the test makes, and the real trash.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, SystemTime};

use fm_core::{Location, Size, VfsErrorKind};
use tempfile::TempDir;

use super::rename::{at, is_valid_name};
use super::{FileOp, FileReport};
use crate::{Command, Engine, EngineConfig, Event};

struct Desk {
    engine: Engine,
    woken: Receiver<()>,
    folder: TempDir,
}

impl Desk {
    fn new() -> Self {
        let (wake, woken) = channel();
        let config = EngineConfig {
            canvas: Size::new(9, 9),
            cache_bytes: Some(1 << 20),
        };
        let wake = Arc::new(move || {
            // The test may have ended.
            let _ = wake.send(());
        });
        Self {
            engine: Engine::start(config, wake),
            woken,
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn at(&self, name: &str) -> Location {
        at(&self.path(name))
    }

    /// A file whose text is its name.
    fn file(&self, name: &str) -> SystemTime {
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let path = self.path(name);
        fs::write(&path, name).unwrap();
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(old).unwrap();
        old
    }

    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(self.folder.path()).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn run(&self, op: FileOp) -> Arc<FileReport> {
        let id = self.engine.send(Command::File(op));
        let mut events = Vec::new();
        loop {
            self.engine.drain(&mut events);
            for event in events.drain(..) {
                if let Event::FilesDone { op, report } = event
                    && op == id
                {
                    return report;
                }
            }
            let woken = self.woken.recv_timeout(Duration::from_secs(60));
            woken.expect("the operation does not end");
        }
    }
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn deleted_files_come_back_with_their_dates() {
    let desk = Desk::new();
    let names = ["a.jpg", "b c.png", "\u{fc}.txt"];
    let dates = names.map(|name| desk.file(name));
    desk.file("stays.jpg");
    let items = names.map(|name| desk.at(name)).to_vec();
    let report = desk.run(FileOp::Trash {
        items: items.clone(),
    });
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(report.can_undo);
    assert_eq!(report.gone, items);
    assert_eq!(report.folders, [at(desk.folder.path())]);
    assert_eq!(desk.names(), ["stays.jpg"]);

    let report = desk.run(FileOp::Undo);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.created.len(), 3);
    for (name, date) in names.iter().zip(dates) {
        assert_eq!(text(&desk.path(name)), *name);
        let about = fs::metadata(desk.path(name)).unwrap();
        assert_eq!(about.modified().unwrap(), date, "{name}");
    }
    assert!(desk.run(FileOp::Undo).created.is_empty());
}

#[test]
fn undo_replaces_nothing_and_can_be_tried_again() {
    let desk = Desk::new();
    desk.file("a.jpg");
    let items = vec![desk.at("a.jpg")];
    assert!(desk.run(FileOp::Trash { items }).can_undo);
    fs::write(desk.path("a.jpg"), "new").unwrap();
    let report = desk.run(FileOp::Undo);
    assert_eq!(report.failed[0].1.kind, VfsErrorKind::AlreadyExists);
    assert_eq!(text(&desk.path("a.jpg")), "new");
    fs::rename(desk.path("a.jpg"), desk.path("b.jpg")).unwrap();
    let report = desk.run(FileOp::Undo);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(text(&desk.path("a.jpg")), "a.jpg");
}

#[test]
fn a_name_that_exists_is_refused() {
    let desk = Desk::new();
    desk.file("a.jpg");
    desk.file("b.jpg");
    let rename = |from: &str, to: &str| {
        desk.run(FileOp::Rename {
            item: desk.at(from),
            name: to.into(),
        })
    };
    let report = rename("a.jpg", "b.jpg");
    assert_eq!(report.failed[0].1.kind, VfsErrorKind::AlreadyExists);
    assert!(!report.can_undo && report.moved.is_empty());
    assert_eq!(desk.names(), ["a.jpg", "b.jpg"]);
    assert_eq!(text(&desk.path("a.jpg")), "a.jpg");
    assert_eq!(text(&desk.path("b.jpg")), "b.jpg");
    let report = rename("a.jpg", "../c.jpg");
    assert_eq!(report.failed[0].1.kind, VfsErrorKind::NameNotAllowed);

    // Only other letters, which is the same file on some systems.
    assert!(rename("a.jpg", "A.jpg").can_undo);
    assert_eq!(desk.names(), ["A.jpg", "b.jpg"]);
    assert!(rename("A.jpg", "c.jpg").can_undo);
    desk.run(FileOp::Undo);
    desk.run(FileOp::Undo);
    assert_eq!(desk.names(), ["a.jpg", "b.jpg"]);
}

#[test]
fn a_new_folder_takes_files_in_and_gives_them_back() {
    let desk = Desk::new();
    desk.file("a.jpg");
    fs::create_dir(desk.path("New")).unwrap();
    let report = desk.run(FileOp::NewFolder {
        parent: at(desk.folder.path()),
        name: "New".into(),
        items: vec![desk.at("a.jpg")],
    });
    assert_eq!(report.created, [desk.at("New (2)")]);
    assert_eq!(text(&desk.path("New (2)").join("a.jpg")), "a.jpg");
    desk.run(FileOp::Undo);
    assert_eq!(desk.names(), ["New", "a.jpg"]);
}

#[test]
fn for_good_takes_folders_and_leaves_what_a_link_shows() {
    let desk = Desk::new();
    let folder = desk.path("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("a.jpg"), "a").unwrap();
    fs::create_dir(desk.path("kept")).unwrap();
    fs::write(desk.path("kept").join("b.jpg"), "b").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(desk.path("kept"), folder.join("link")).unwrap();
    // The file inside goes along with its folder.
    let items = vec![desk.at("folder"), at(&folder.join("a.jpg"))];
    let report = desk.run(FileOp::Delete { items });
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(!report.can_undo);
    assert_eq!(desk.names(), ["kept"]);
    assert_eq!(text(&desk.path("kept").join("b.jpg")), "b");
}

#[test]
fn names_that_no_system_takes_are_known() {
    for name in ["a.jpg", ".hidden", "\u{65e5}\u{672c} 1.png", "COM10"] {
        assert!(is_valid_name(name), "{name}");
    }
    for name in ["", ".", "..", "a/b", "a\0"] {
        assert!(!is_valid_name(name), "{name}");
    }
    assert!(!is_valid_name(&"a".repeat(256)));
    if cfg!(windows) {
        for name in ["a:b", "a.", "a ", "nul.txt", "Com1", "a?", "a\\b"] {
            assert!(!is_valid_name(name), "{name}");
        }
    }
}
