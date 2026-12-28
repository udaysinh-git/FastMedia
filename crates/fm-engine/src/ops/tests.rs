//! With real files in a folder that the test makes, and the real trash.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use fm_core::{Location, Size, VfsErrorKind};
use tempfile::TempDir;

use super::rename::{at, is_valid_name};
use super::{Answer, Choice, Conflict, FileOp, FileReport, Transfer};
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
        self.ask(op, |conflict| panic!("asked about {conflict:?}"))
    }

    /// `reply` is asked for each name that exists. `None` stops the operation.
    fn ask(
        &self,
        op: FileOp,
        mut reply: impl FnMut(&Conflict) -> Option<Answer>,
    ) -> Arc<FileReport> {
        let id = self.engine.send(Command::File(op));
        let mut events = Vec::new();
        loop {
            self.engine.drain(&mut events);
            for event in events.drain(..) {
                match event {
                    Event::FilesDone { op, report } if op == id => return report,
                    Event::FileConflict { op, conflict } if op == id => {
                        self.engine.send(match reply(&conflict) {
                            Some(answer) => Command::AnswerConflict { op, answer },
                            None => Command::CancelOp(op),
                        });
                    }
                    _ => {}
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

/// All files below a folder with their text, sorted.
fn tree(folder: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut waiting = vec![folder.to_owned()];
    while let Some(next) = waiting.pop() {
        for entry in fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                waiting.push(path);
            } else {
                let name = path.strip_prefix(folder).unwrap().to_string_lossy();
                files.push((name.replace('\\', "/"), text(&path)));
            }
        }
    }
    files.sort();
    files
}

impl Desk {
    /// Files and folders by their names. The text of a file is `text`.
    fn fill(&self, names: &[&str], text: &str) {
        for name in names {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    fn to(&self, items: &[&str], to: &str, how: Transfer) -> FileOp {
        let items = items.iter().map(|name| self.at(name)).collect();
        let to = self.at(to);
        FileOp::Transfer { items, to, how }
    }

    fn all(&self) -> Vec<(String, String)> {
        tree(self.folder.path())
    }
}

fn pairs(files: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |(name, text): &(&str, &str)| (name.to_string(), text.to_string());
    files.iter().map(owned).collect()
}

fn once(choice: Choice) -> Option<Answer> {
    Some(Answer {
        choice,
        for_all: false,
    })
}

#[test]
fn nothing_is_replaced_without_an_answer() {
    let desk = Desk::new();
    let names = ["a.jpg", "b.jpg", "c.jpg", "d.jpg"];
    desk.fill(&names, "new");
    desk.fill(&["to/a.jpg", "to/b.jpg", "to/c.jpg"], "old");
    let before = desk.all();
    let report = desk.ask(desk.to(&names, "to", Transfer::Copy), |conflict| {
        let name = conflict.from.path.to_string_lossy();
        once(match name.chars().rev().nth(4) {
            Some('a') => Choice::KeepBoth,
            Some('b') => Choice::Skip,
            _ => Choice::Replace,
        })
    });
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(report.can_undo);
    let expected = [
        ("a (2).jpg", "new"),
        ("a.jpg", "old"),
        ("b.jpg", "old"),
        ("c.jpg", "new"),
        ("d.jpg", "new"),
    ];
    assert_eq!(tree(&desk.path("to")), pairs(&expected));
    // The copies go, and the file that was replaced is back.
    let report = desk.run(FileOp::Undo);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(desk.all(), before);
}

#[test]
fn one_answer_counts_for_all_that_follow() {
    let desk = Desk::new();
    desk.fill(&["x/a.jpg", "x/b/c.jpg", "x/d.jpg"], "new");
    desk.fill(&["to/x/a.jpg", "to/x/b/c.jpg", "to/x/e.jpg"], "old");
    let mut asked = 0;
    let report = desk.ask(desk.to(&["x"], "to", Transfer::Move), |_| {
        asked += 1;
        Some(Answer {
            choice: Choice::Skip,
            for_all: true,
        })
    });
    assert_eq!(asked, 1);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let expected = [
        ("to/x/a.jpg", "old"),
        ("to/x/b/c.jpg", "old"),
        ("to/x/d.jpg", "new"),
        ("to/x/e.jpg", "old"),
        ("x/a.jpg", "new"),
        ("x/b/c.jpg", "new"),
    ];
    assert_eq!(desk.all(), pairs(&expected));
}

#[test]
fn a_folder_moves_to_another_drive_and_back() {
    let desk = Desk::new();
    desk.fill(&["x/a.jpg", "x/b/c.jpg", "x/b/d.jpg", "e.jpg"], "text");
    fs::create_dir(desk.path("other drive")).unwrap();
    let old = desk.file("dated.jpg");
    let before = desk.all();
    let items = ["x", "e.jpg", "dated.jpg"];
    let report = desk.run(desk.to(&items, "other drive", Transfer::Move));
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.moved.len(), 3);
    assert_eq!(desk.names(), ["other drive"]);
    let moved = desk.path("other drive").join("dated.jpg");
    assert_eq!(fs::metadata(moved).unwrap().modified().unwrap(), old);
    assert_eq!(tree(&desk.path("other drive")), before);
    let report = desk.run(FileOp::Undo);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(desk.all(), before);
    assert_eq!(fs::read_dir(desk.path("other drive")).unwrap().count(), 0);
}

#[test]
fn a_move_that_is_stopped_leaves_each_file_whole_in_one_folder() {
    let desk = Desk::new();
    let names: Vec<_> = (0..500).map(|number| format!("{number:03}.jpg")).collect();
    for to in ["same", "other drive"] {
        for name in &names {
            desk.file(name);
        }
        // The question comes in the middle, and the answer is to stop.
        desk.fill(&[&format!("{to}/250.jpg")], "old");
        let items: Vec<_> = names.iter().map(String::as_str).collect();
        let mut asked = 0;
        let report = desk.ask(desk.to(&items, to, Transfer::Move), |_| {
            asked += 1;
            None
        });
        assert_eq!(asked, 1);
        assert!(report.cancelled && report.failed.is_empty());
        assert_eq!(report.moved.len(), 250);
        let there = tree(&desk.path(to));
        assert_eq!(there.len(), 251, "{to}");
        for (index, name) in names.iter().enumerate() {
            let (here, there) = (desk.path(name), desk.path(to).join(name));
            if index < 250 {
                assert!(!here.exists());
                assert_eq!(text(&there), *name);
            } else {
                assert_eq!(text(&here), *name);
                assert!(index == 250 || !there.exists());
            }
        }
        assert_eq!(text(&desk.path(to).join("250.jpg")), "old");
        // What was moved goes back.
        assert!(desk.run(FileOp::Undo).failed.is_empty());
        assert_eq!(tree(&desk.path(to)).len(), 1);
    }
}

#[test]
fn a_folder_does_not_go_into_itself_and_a_copy_gets_a_name() {
    let desk = Desk::new();
    desk.fill(&["x/y/a.jpg", "b.tar.gz"], "text");
    let before = desk.all();
    for how in [Transfer::Copy, Transfer::Move] {
        let report = desk.run(desk.to(&["x"], "x/y", how));
        assert_eq!(report.failed[0].1.kind, VfsErrorKind::NameNotAllowed);
    }
    let report = desk.run(desk.to(&["x", "b.tar.gz"], ".", Transfer::Move));
    assert!(report.moved.is_empty() && report.failed.is_empty());
    assert_eq!(desk.all(), before);
    let report = desk.run(desk.to(&["x", "b.tar.gz"], ".", Transfer::Copy));
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(desk.names(), ["b.tar (2).gz", "b.tar.gz", "x", "x (2)"]);
    assert_eq!(text(&desk.path("x (2)/y/a.jpg")), "text");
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

#[test]
fn the_end_of_the_program_stops_an_operation() {
    let desk = Desk::new();
    desk.file("a.jpg");
    fs::create_dir(desk.path("to")).unwrap();
    fs::write(desk.path("to/a.jpg"), "old").unwrap();
    let id = desk.engine.send(Command::File(FileOp::Transfer {
        items: vec![desk.at("a.jpg")],
        to: desk.at("to"),
        how: Transfer::Copy,
    }));
    let mut events = Vec::new();
    let asks = |event: &Event| matches!(event, Event::FileConflict { op, .. } if *op == id);
    while !events.iter().any(asks) {
        let woken = desk.woken.recv_timeout(Duration::from_secs(60));
        woken.expect("nobody asks");
        desk.engine.drain(&mut events);
    }
    let begun = Instant::now();
    desk.engine.shutdown(Duration::from_secs(60));
    assert!(begun.elapsed() < Duration::from_secs(30));
    assert_eq!(text(&desk.path("to/a.jpg")), "old");
}
