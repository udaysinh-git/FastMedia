use std::io::Write as _;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use fm_core::MemorySource;

use super::*;

/// A ZIP with files as they are given: name, bytes, and whether they are packed.
pub(crate) fn zip_of(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut all = Vec::new();
    let mut directory = Vec::new();
    for (name, bytes, is_packed) in files {
        let mut crc = flate2::Crc::new();
        crc.update(bytes);
        let packed = if *is_packed {
            let mut to = DeflateEncoder::new(Vec::new(), Compression::fast());
            to.write_all(bytes).unwrap();
            to.finish().unwrap()
        } else {
            bytes.to_vec()
        };
        let offset = all.len() as u32;
        let mut about = Vec::new();
        about.extend([20, 0, 0, 8, if *is_packed { 8 } else { 0 }, 0]);
        // 10:20:30 on 2 January 2024.
        about.extend(0x528fu16.to_le_bytes());
        about.extend(0x5822u16.to_le_bytes());
        about.extend(crc.sum().to_le_bytes());
        about.extend((packed.len() as u32).to_le_bytes());
        about.extend((bytes.len() as u32).to_le_bytes());
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0, 0]);
        all.extend(*b"PK\x03\x04");
        all.extend(&about);
        all.extend(name.as_bytes());
        all.extend(&packed);
        directory.extend(*b"PK\x01\x02\x14\x00");
        directory.extend(&about);
        directory.extend([0; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let start = all.len() as u32;
    all.extend(&directory);
    all.extend(*b"PK\x05\x06\0\0\0\0");
    all.extend((files.len() as u16).to_le_bytes());
    all.extend((files.len() as u16).to_le_bytes());
    all.extend((directory.len() as u32).to_le_bytes());
    all.extend(start.to_le_bytes());
    all.extend([0, 0]);
    all
}

fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut all = Vec::new();
    for (name, bytes) in files {
        let mut header = [0; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[124..135].copy_from_slice(format!("{:011o}", bytes.len()).as_bytes());
        header[136..147].copy_from_slice(format!("{:011o}", 1_000_000_000).as_bytes());
        header[156] = if name.ends_with('/') { b'5' } else { b'0' };
        header[257..263].copy_from_slice(b"ustar\0");
        header[148..156].fill(b' ');
        let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
        header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        all.extend(header);
        all.extend(*bytes);
        all.resize(all.len().next_multiple_of(512), 0);
    }
    all.resize(all.len() + 1024, 0);
    all
}

fn archive(bytes: Vec<u8>) -> Archive {
    let file = Arc::new(MemorySource::new(bytes));
    Archive::read(file, Version::default(), &Cancel::new()).unwrap()
}

fn names(archive: &Archive, folder: &str) -> Vec<String> {
    let all = archive.list(folder).unwrap().into_iter();
    all.map(|entry| entry.name.display().into_owned()).collect()
}

fn contents(archive: &Archive, path: &str) -> Vec<u8> {
    let file = archive.open(path, &Cancel::new()).unwrap();
    let mut bytes = vec![0; file.len().unwrap() as usize];
    read(&*file, 0, &mut bytes, &Cancel::new()).unwrap();
    bytes
}

#[test]
fn a_zip_has_folders_and_files() {
    let long: Vec<u8> = (0..700_000u32)
        .map(|n| (n.wrapping_mul(n) >> 7) as u8)
        .collect();
    let zip = archive(zip_of(&[
        ("a/b/1.jpg", &long, true),
        ("a/2.jpg", b"two", false),
        ("../out.jpg", b"bad", false),
        ("c/", b"", false),
    ]));
    assert_eq!(names(&zip, ""), ["a", "c"]);
    assert_eq!(names(&zip, "a"), ["b", "2.jpg"]);
    assert_eq!(contents(&zip, "a/2.jpg"), b"two");
    assert!(contents(&zip, "a/b/1.jpg") == long);
    // Forwards, then back.
    let file = zip.open("a/b/1.jpg", &Cancel::new()).unwrap();
    for at in [400_000, 600_000, 5] {
        let mut some = [0; 100];
        assert_eq!(file.read_at(at, &mut some, &Cancel::new()).unwrap(), 100);
        assert!(some == long[at as usize..at as usize + 100]);
    }
    let date = zip.stat("a/2.jpg").unwrap().mtime_ns;
    assert_eq!(date, Some(1_704_190_830_000_000_000));
    let missing = zip.open("a", &Cancel::new()).err().unwrap();
    assert_eq!(missing.kind, VfsErrorKind::IsAFolder);
}

#[test]
fn a_program_before_a_zip_does_not_matter() {
    let mut bytes = vec![7; 5_000];
    bytes.extend(zip_of(&[("1.jpg", b"one", false)]));
    assert_eq!(contents(&archive(bytes), "1.jpg"), b"one");
}

#[test]
fn a_tar_is_read_too() {
    let tar = archive(tar_of(&[
        ("a/", b""),
        ("a/1.jpg", b"one"),
        ("2.jpg", b"two"),
    ]));
    assert_eq!(names(&tar, ""), ["a", "2.jpg"]);
    assert_eq!(contents(&tar, "a/1.jpg"), b"one");
    let date = tar.stat("2.jpg").unwrap().mtime_ns;
    assert_eq!(date, Some(1_000_000_000_000_000_000));
}

#[test]
fn damaged_archives_are_refused() {
    let zip = zip_of(&[("1.jpg", b"one one one one", true)]);
    for len in 0..zip.len() {
        let file = Arc::new(MemorySource::new(zip[..len].to_vec()));
        assert!(Archive::read(file, Version::default(), &Cancel::new()).is_err());
    }
    for at in 0..zip.len() {
        let mut zip = zip.clone();
        zip[at] ^= 0x55;
        let file = Arc::new(MemorySource::new(zip));
        // Only that nothing breaks.
        if let Ok(zip) = Archive::read(file, Version::default(), &Cancel::new())
            && let Ok(file) = zip.open("1.jpg", &Cancel::new())
        {
            let _ = file.read_at(0, &mut [0; 10], &Cancel::new());
        }
    }
}

#[test]
fn a_path_goes_into_an_archive() {
    let one = |path: &str, is_folder| {
        let (archive, inner) = split(&VPath::remote(path), is_folder)?;
        Some((archive.to_string_lossy().into_owned(), inner))
    };
    let pair = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
    assert_eq!(one("/a/B.ZIP/c/1.jpg", false), pair("/a/B.ZIP", "c/1.jpg"));
    assert_eq!(one("/a/b.zip/", true), pair("/a/b.zip", ""));
    assert_eq!(one("/a/b.zip", false), None);
    assert_eq!(one("/a/.zip/c", false), None);
    let local = VPath::local(
        ["a", "b.tar", "c", "1.jpg"]
            .iter()
            .collect::<std::path::PathBuf>(),
    );
    let (archive, inner) = split(&local, false).unwrap();
    assert!(
        archive
            .as_local()
            .is_some_and(|path| path.ends_with("b.tar"))
    );
    assert_eq!(inner, "c/1.jpg");
}
