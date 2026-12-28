//! Real files and folders. What only one system has is tested on that system.

#![allow(clippy::unwrap_used)] // Clippy allows it only inside functions marked as tests.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use fm_core::{
    Cancel, EntryFlags, GridSource, ListState, Location, MediaKind, PlaceId, SetId, SetSnapshot,
    VPath, VfsErrorKind,
};
use fm_vfs::{
    FolderView, ListRequest, ListSource, Lister, LocalLister, OnScreen, known_files, open_local,
};

const SET: SetId = SetId(1);

fn at(path: impl Into<PathBuf>) -> Location {
    Location {
        place: PlaceId::LOCAL,
        path: VPath::local(path),
        member: None,
    }
}

fn list_with(folder: &Path, known: Option<SetSnapshot>, view: FolderView) -> SetSnapshot {
    let request = ListRequest {
        set: SET,
        source: ListSource::Folder(at(folder)),
        view,
        known,
        visible: OnScreen::default(),
    };
    let mut last = None;
    let publish = &mut |snapshot| last = Some(snapshot);
    LocalLister.list(&request, &Cancel::new(), publish).unwrap();
    let last: SetSnapshot = last.unwrap();
    assert!(matches!(last.state, ListState::Complete));
    last
}

fn list(folder: &Path) -> SetSnapshot {
    list_with(folder, None, FolderView::default())
}

fn names(set: &SetSnapshot) -> Vec<String> {
    let rows = set.order.iter().map(|slot| set.store.row(*slot).unwrap());
    rows.map(|row| row.name.to_owned()).collect()
}

fn slot(set: &SetSnapshot, name: &str) -> u32 {
    let at = names(set).iter().position(|n| n == name).unwrap();
    set.order[at]
}

#[test]
fn names_of_all_kinds_are_listed_and_opened() {
    let folder = tempfile::tempdir().unwrap();
    let files = [
        "10.jpg",
        "2.jpg",
        "Ünï côdé.jpg",
        "日本語 写真.png",
        "🙂.gif",
    ];
    for name in files {
        fs::write(folder.path().join(name), name).unwrap();
    }
    fs::create_dir(folder.path().join("sub.jpg")).unwrap();
    let set = list(folder.path());
    assert_eq!(set.len(), 6);
    assert_eq!(names(&set)[..3], ["sub.jpg", "2.jpg", "10.jpg"]);
    let sub = set.store.row(slot(&set, "sub.jpg")).unwrap();
    assert_eq!((sub.kind, sub.size), (MediaKind::Folder, None));
    for slot in set.order[1..].iter().copied() {
        let row = set.store.row(slot).unwrap();
        assert_eq!(row.kind, MediaKind::Image);
        let location = set.store.location(slot).unwrap();
        let source = open_local(&location, 1000, &Cancel::new()).unwrap();
        let bytes = source.whole().unwrap();
        assert_eq!(bytes.len() as u64, row.size.unwrap());
        assert_eq!(source.len(), row.size);
        assert_eq!(source.local_path(), location.path.as_local());
        // Else the engine would take every listed file for a changed one.
        assert_eq!(Some(source.version()), set.store.version(slot).as_ref());
    }
}

#[test]
fn an_opened_file_finds_its_neighbours() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["a.jpg", "b.jpg", "notes.txt"] {
        fs::write(folder.path().join(name), "x").unwrap();
    }
    let media = FolderView {
        media_only: true,
        ..FolderView::default()
    };
    let known = known_files(SET, &[at(folder.path().join("b.jpg"))]);
    let set = list_with(folder.path(), Some(known), media.clone());
    assert_eq!(names(&set), ["a.jpg", "b.jpg"]);
    assert_eq!(slot(&set, "b.jpg"), 0);

    // On Linux this is another file, which does not exist.
    let known = known_files(SET, &[at(folder.path().join("B.JPG"))]);
    let set = list_with(folder.path(), Some(known), media.clone());
    assert_eq!(names(&set), ["a.jpg", "b.jpg"]);
    let same_file = cfg!(any(windows, target_os = "macos"));
    assert_eq!(slot(&set, "b.jpg") == 0, same_file);

    fs::remove_file(folder.path().join("a.jpg")).unwrap();
    let set = list_with(folder.path(), Some(set), media);
    assert_eq!(names(&set), ["b.jpg"]);
}

/// A short name on Windows and another Unicode form on macOS lead to the same file.
#[test]
fn a_file_opened_by_another_name_is_there_once() {
    let folder = tempfile::tempdir().unwrap();
    let (name, other) = if cfg!(windows) {
        ("long name of a picture.jpg", "LONGNA~1.JPG")
    } else {
        ("caf\u{e9}.jpg", "cafe\u{301}.jpg")
    };
    for name in [name, "a.jpg", "z.jpg"] {
        fs::write(folder.path().join(name), "x").unwrap();
    }
    let opened = folder.path().join(other);
    if !opened.exists() {
        eprintln!("this disk knows no other names");
        return;
    }
    let known = known_files(SET, &[at(opened)]);
    let set = list_with(folder.path(), Some(known), FolderView::default());
    assert_eq!(names(&set), ["a.jpg", name, "z.jpg"]);
    assert_eq!(slot(&set, name), 0, "it stays on screen");
    let again = list_with(folder.path(), Some(set), FolderView::default());
    assert_eq!(names(&again), ["a.jpg", name, "z.jpg"]);
}

#[test]
fn a_file_name_without_a_folder() {
    // Tests run in the folder of the crate.
    let known = known_files(SET, &[at("Cargo.toml")]);
    let set = list_with(Path::new(""), Some(known), FolderView::default());
    assert_eq!(names(&set)[..2], ["src", "tests"]);
    assert_eq!(set.store.row(0).unwrap().name, "Cargo.toml");
    assert_eq!(slot(&set, "Cargo.toml"), 0);
    let location = set.store.location(0).unwrap();
    assert!(open_local(&location, 1 << 20, &Cancel::new()).is_ok());
}

#[test]
fn long_paths() {
    let folder = tempfile::tempdir().unwrap();
    let deep = (0..6).fold(folder.path().to_owned(), |path, _| {
        path.join("a folder with a long name ".repeat(3).trim_end())
    });
    fs::create_dir_all(&deep).unwrap();
    assert!(deep.as_os_str().len() > 300);
    fs::write(deep.join("deep.png"), "x").unwrap();
    let set = list(&deep);
    assert_eq!(names(&set), ["deep.png"]);
    let location = set.store.location(0).unwrap();
    assert!(open_local(&location, 1, &Cancel::new()).is_ok());

    let view = FolderView {
        subfolders: true,
        media_only: true,
        ..FolderView::default()
    };
    assert_eq!(names(&list_with(folder.path(), None, view)), ["deep.png"]);
}

#[test]
fn source_code_is_no_film() {
    let folder = tempfile::tempdir().unwrap();
    let packets: Vec<u8> = (0..2000)
        .map(|at| if at % 188 == 0 { 0x47 } else { 0 })
        .collect();
    fs::write(folder.path().join("film.ts"), packets).unwrap();
    fs::write(folder.path().join("main.ts"), "export const a = 1;").unwrap();
    fs::write(folder.path().join("main.obj"), b"\x64\x86\x05\0\0\0").unwrap();
    fs::write(folder.path().join("cube.obj"), "v 0 0 0").unwrap();
    let set = list(folder.path());
    let kind = |name| set.store.row(slot(&set, name)).unwrap().kind;
    assert_eq!(kind("film.ts"), MediaKind::Video);
    assert_eq!(kind("main.ts"), MediaKind::Other);
    assert_eq!(kind("main.obj"), MediaKind::Other);
    assert_eq!(kind("cube.obj"), MediaKind::Model);
}

#[test]
fn errors_name_the_problem() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.jpg");
    fs::write(&file, "12345").unwrap();
    let kind = |path: &Path| {
        let request = ListRequest {
            set: SET,
            source: ListSource::Folder(at(path)),
            view: FolderView::default(),
            known: None,
            visible: OnScreen::default(),
        };
        let result = LocalLister.list(&request, &Cancel::new(), &mut |_| {});
        result.unwrap_err().kind
    };
    assert_eq!(kind(&folder.path().join("none")), VfsErrorKind::NotFound);
    assert_eq!(kind(&file), VfsErrorKind::NotAFolder);

    let open = |path: &Path, max, cancel: &Cancel| {
        let result = open_local(&at(path), max, cancel);
        result.map(drop).map_err(|error| error.kind)
    };
    let go = Cancel::new();
    assert_eq!(open(&file, 5, &go), Ok(()));
    assert_eq!(open(&file, 4, &go), Err(VfsErrorKind::TooLarge));
    assert_eq!(open(folder.path(), 5, &go), Err(VfsErrorKind::IsAFolder));
    let none = folder.path().join("none.jpg");
    assert_eq!(open(&none, 5, &go), Err(VfsErrorKind::NotFound));
    go.cancel();
    assert_eq!(open(&file, 5, &go), Err(VfsErrorKind::Cancelled));
}

#[test]
fn a_large_file_is_read_in_pieces() {
    const LEN: u64 = (64 << 20) + 5;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("large.psd");
    let mut file = File::create(&path).unwrap();
    file.write_all(b"start").unwrap();
    file.set_len(LEN).unwrap();
    drop(file);
    let cancel = Cancel::new();
    let source = open_local(&at(&path), u64::MAX, &cancel).unwrap();
    assert!(source.whole().is_none());
    assert_eq!(source.len(), Some(LEN));
    let mut buf = [1; 8];
    assert_eq!(source.read_at(LEN - 3, &mut buf, &cancel).unwrap(), 3);
    assert_eq!(buf[..3], [0; 3]);
    assert_eq!(source.read_at(LEN, &mut buf, &cancel).unwrap(), 0);
    assert_eq!(source.read_at(1, &mut buf[..4], &cancel).unwrap(), 4);
    assert_eq!(&buf[..4], b"tart");
    cancel.cancel();
    let error = source.read_at(0, &mut buf, &cancel).unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::Cancelled);
}

#[cfg(unix)]
#[test]
fn links_and_dot_files() {
    use std::os::unix::fs::symlink;

    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    fs::write(path("a.jpg"), "12345").unwrap();
    fs::write(path(".dot.jpg"), "1").unwrap();
    fs::create_dir(path("sub")).unwrap();
    symlink("a.jpg", path("b.jpg")).unwrap();
    symlink("nowhere", path("dead.jpg")).unwrap();
    symlink(".", path("loop")).unwrap();
    let set = list(folder.path());
    let expected = ["loop", "sub", "a.jpg", "b.jpg", "dead.jpg"];
    assert_eq!(names(&set), expected);
    let row = |name: &str| set.store.row(slot(&set, name)).unwrap();
    assert_eq!(row("b.jpg").size, Some(5));
    assert!(row("b.jpg").flags.contains(EntryFlags::SYMLINK));
    assert_eq!(row("dead.jpg").size, None);
    assert_eq!(row("loop").kind, MediaKind::Folder);

    let everything = FolderView {
        subfolders: true,
        hidden: true,
        ..FolderView::default()
    };
    let set = list_with(folder.path(), None, everything);
    assert_eq!(set.len(), 6, "the link back up is not followed");
}

// APFS refuses such names.
#[cfg(target_os = "linux")]
#[test]
fn bytes_that_are_not_unicode() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(OsStr::from_bytes(b"\xff.jpg"));
    fs::write(&path, "x").unwrap();
    let known = known_files(SET, &[at(&path)]);
    let set = list_with(folder.path(), Some(known), FolderView::default());
    assert_eq!(names(&set), ["\u{fffd}.jpg"]);
    let location = set.store.location(0).unwrap();
    assert_eq!(location.path.as_local(), Some(&*path));
    assert!(open_local(&location, 1, &Cancel::new()).is_ok());
}

#[cfg(windows)]
#[test]
fn half_a_surrogate_pair_in_a_name() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    let folder = tempfile::tempdir().unwrap();
    let name = OsString::from_wide(&[0xd800, 0x2e, 0x6a, 0x70, 0x67]);
    let path = folder.path().join(name);
    fs::write(&path, "x").unwrap();
    let set = list(folder.path());
    assert_eq!(set.len(), 1);
    let location = set.store.location(0).unwrap();
    assert_eq!(location.path.as_local(), Some(&*path));
    assert!(open_local(&location, 1, &Cancel::new()).is_ok());
}

#[cfg(windows)]
#[test]
fn attributes_and_both_kinds_of_slashes() {
    use std::os::windows::fs::OpenOptionsExt;

    let folder = tempfile::tempdir().unwrap();
    let hidden = folder.path().join("hidden.jpg");
    let mut options = File::options();
    options.write(true).create_new(true).attributes(0x2);
    drop(options.open(&hidden).unwrap());
    fs::write(folder.path().join("a.jpg"), "x").unwrap();
    let set = list(folder.path());
    assert_eq!(names(&set), ["a.jpg"]);
    assert_eq!(set.rank.len(), 2);

    let slashes = folder.path().to_str().unwrap().replace('\\', "/");
    let known = known_files(SET, &[at(format!("{slashes}/hidden.jpg"))]);
    let set = list_with(folder.path(), Some(known), FolderView::default());
    assert_eq!(
        names(&set),
        ["a.jpg", "hidden.jpg"],
        "it was opened by name"
    );
    assert_eq!(slot(&set, "hidden.jpg"), 0);
    let flags = set.store.row(0).unwrap().flags;
    assert!(flags.contains(EntryFlags::HIDDEN));
}
