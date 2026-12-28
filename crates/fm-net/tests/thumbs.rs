//! Thumbnails that a real copyparty makes. `.github/thumbs.sh` starts it and says what is in it.
#![cfg(feature = "copyparty")]
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

mod common;

use std::collections::BTreeMap;

use fm_config::{Paths, RemoteUrl};
use fm_core::{MediaKind, VPath, VfsError, VfsErrorKind};
use fm_net::{Net, Secret};
use fm_vfs::{ListOpts, Name, RemoteStorage, Storage};
use tempfile::TempDir;

use common::{limited, setting};

/// `None` where nobody has started the server.
fn server(password: Option<&str>) -> Option<(TempDir, RemoteStorage)> {
    let url = RemoteUrl::parse(&setting("FM_TEST_THUMBS")?).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let net = Net::new(Paths::resolve(Some(folder.path().to_owned())));
    net.set_password(&url.connection, password.map(Secret::new));
    Some((folder, net.open(&url.connection).unwrap()))
}

fn is_picture(bytes: &[u8]) -> bool {
    let is_webp = bytes.starts_with(b"RIFF") && bytes[8..].starts_with(b"WEBP");
    is_webp || bytes.starts_with(b"\xff\xd8\xff")
}

/// The size of one thumbnail in the usual size.
fn thumb(storage: &RemoteStorage, path: &str) -> Result<usize, VfsError> {
    let kind = match path.rsplit_once('.') {
        Some((_, extension)) => MediaKind::from_name(&format!("a.{extension}")),
        None => MediaKind::Folder,
    };
    let bytes = storage.server_thumb(&VPath::remote(path), kind, 320, &limited())?;
    assert!(is_picture(&bytes), "{path}");
    Ok(bytes.len())
}

const MIXED: [&str; 12] = [
    "a.jpg",
    "a.png",
    "b.jpg",
    "c.png",
    "turned.webp",
    "tiles.tif",
    "rgb.psd",
    "Sommer & 100% ü #1.jpg",
    "clip.mp4",
    "song.mp3",
    "album",
    "photo.dng",
];

#[test]
fn pictures_films_songs_and_folders_have_thumbnails() {
    let Some(password) = setting("FM_TEST_THUMBS_PASSWORD") else {
        return;
    };
    for (folder, password) in [("/mixed", None), ("/private", Some(&*password))] {
        let (_data, storage) = server(password).unwrap();
        let mut sizes = BTreeMap::new();
        for name in MIXED {
            match thumb(&storage, &format!("{folder}/{name}")) {
                Ok(size) => {
                    sizes.insert(name, size);
                }
                // Not every build of Pillow and FFmpeg reads these.
                Err(error) if name == "photo.dng" => eprintln!("{name}: {error}"),
                Err(error) => panic!("{folder}/{name}: {error}"),
            }
        }
        eprintln!("{folder}: {sizes:?}");
        assert!(sizes.values().all(|size| *size < 64 << 10), "{sizes:?}");
        for name in ["empty", "broken.jpg"] {
            let error = thumb(&storage, &format!("{folder}/{name}")).unwrap_err();
            assert_eq!(error.kind, VfsErrorKind::Unsupported, "{name}");
        }
    }
    let (_data, storage) = server(None).unwrap();
    let error = thumb(&storage, "/private/a.jpg").unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::PermissionDenied);
}

#[test]
fn large_cells_get_the_triple_size() {
    let Some((_data, storage)) = server(None) else {
        return;
    };
    let shot = VPath::remote("/shots/IMG_0000.jpg");
    let get = |edge| {
        let bytes = storage.server_thumb(&shot, MediaKind::Image, edge, &limited());
        bytes.unwrap().len()
    };
    let (usual, triple) = (get(320), get(640));
    eprintln!("a photo of 6 megapixels: {usual} and {triple} bytes");
    assert!(triple > 2 * usual);
}

#[test]
fn a_server_without_thumbnails_is_not_asked_for_ever() {
    let Some((_data, storage)) = server(None) else {
        return;
    };
    for n in 0..20 {
        let error = thumb(&storage, &format!("/plain/{}", MIXED[n % 8])).unwrap_err();
        assert_eq!(error.kind, VfsErrorKind::Unsupported);
    }
}

#[test]
fn one_answer_holds_many_thumbnails() {
    let Some((_data, storage)) = server(None) else {
        return;
    };
    let folder = VPath::remote("/shots");
    let many = |folder: &VPath, names: &[Name]| {
        let mut found = BTreeMap::new();
        let result = storage.server_thumbs(folder, names, 320, &limited(), &mut |at, bytes| {
            assert!(is_picture(&bytes), "{:?}", names[at]);
            assert_eq!(found.insert(at, bytes.len()), None);
        });
        (result, found)
    };
    let shots: Vec<Name> = (0..64)
        .map(|n| Name::Text(format!("IMG_{n:04}.jpg")))
        .collect();
    // Nobody knows yet whether the server can do it, and a file without thumbnail comes whole.
    let (result, found) = many(&folder, &shots);
    assert_eq!(result.unwrap_err().kind, VfsErrorKind::Unsupported);
    assert!(found.is_empty());
    thumb(&storage, "/shots/IMG_0000.jpg").unwrap();
    let (result, found) = many(&folder, &shots);
    result.unwrap();
    assert!(found.keys().copied().eq(0..64), "{found:?}");
    // The same picture as from a single request.
    let bytes = found[&0];
    assert_eq!(thumb(&storage, "/shots/IMG_0000.jpg").unwrap(), bytes);

    let mixed = VPath::remote("/mixed");
    for name in ["c.png", "clip.mp4", "tiles.tif"] {
        thumb(&storage, &format!("/mixed/{name}")).unwrap();
    }
    let names = MIXED.map(|name| Name::Text(name.into()));
    let (result, found) = many(&mixed, &names);
    result.unwrap();
    let found: Vec<&str> = found.keys().map(|at| MIXED[*at]).collect();
    let expected = [
        "a.jpg",
        "b.jpg",
        "c.png",
        "tiles.tif",
        "Sommer & 100% ü #1.jpg",
        "clip.mp4",
    ];
    assert_eq!(found, expected);

    // The server sends the file itself when it fails, here with the size of a small one.
    let names = ["a.jpg", "broken.jpg", "gone.jpg"].map(|name| Name::Text(name.into()));
    let (result, found) = many(&mixed, &names);
    result.unwrap();
    assert!(found.keys().eq([&0]), "{found:?}");
    // And a large one is not read.
    let (result, found) = many(
        &VPath::remote("/plain"),
        &["a.jpg", "large.mp4"].map(|name| Name::Text(name.into())),
    );
    assert_eq!(result.unwrap_err().kind, VfsErrorKind::TooLarge);
    assert!(found.is_empty());
}

#[test]
fn a_listing_names_what_has_a_thumbnail() {
    let Some((_data, storage)) = server(None) else {
        return;
    };
    let mut count = 0;
    let folder = VPath::remote("/shots");
    let page = &mut |page: fm_vfs::ListPage| {
        count += page.entries.len();
        Ok(())
    };
    storage
        .list(&folder, ListOpts::default(), &limited(), page)
        .unwrap();
    assert_eq!(count, 200);
}
