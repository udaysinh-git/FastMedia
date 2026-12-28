//! What a file system keeps beside the contents of a file.

use std::path::Path;

/// Takes the extended attributes along, as far as the drive of `to` can keep them. They hold tags,
/// comments and where a file was downloaded from.
#[cfg(target_os = "linux")]
pub(crate) fn copy(from: &Path, to: &Path) {
    use rustix::fs::{XattrFlags, getxattr, listxattr, setxattr};

    /// Linux allows no longer list and no longer value.
    const LARGEST: usize = 1 << 16;

    let mut names = vec![0_u8; LARGEST];
    let Ok(length) = listxattr(from, &mut names[..]) else {
        return;
    };
    if length == 0 {
        return;
    }
    let mut value = vec![0_u8; LARGEST];
    let names = names[..length].split(|byte| *byte == 0);
    for name in names.filter(|name| !name.is_empty()) {
        // Those of the system need rights that a user does not have.
        if let Ok(length) = getxattr(from, name, &mut value[..]) {
            let _ = setxattr(to, name, &value[..length], XattrFlags::empty());
        }
    }
}

/// Takes along the mark of a file from the internet, which makes Windows ask before it is run.
#[cfg(windows)]
pub(crate) fn copy(from: &Path, to: &Path) {
    use std::fs::{self, File};
    use std::io::Read as _;

    /// The mark is a few lines of text.
    const LARGEST: u64 = 1 << 16;

    let stream = |path: &Path| {
        let mut path = path.as_os_str().to_owned();
        path.push(":Zone.Identifier");
        path
    };
    let mut mark = Vec::new();
    let read = File::open(stream(from)).and_then(|file| file.take(LARGEST).read_to_end(&mut mark));
    if read.is_ok() {
        // A drive without streams cannot keep it.
        let _ = fs::write(stream(to), mark);
    }
}

/// The system copies all of it with the file.
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn copy(_: &Path, _: &Path) {}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[cfg(windows)]
    #[test]
    fn the_mark_of_the_internet_goes_along() {
        let folder = tempfile::tempdir().unwrap();
        let [from, to] = ["a", "b"].map(|name| folder.path().join(name));
        for file in [&from, &to] {
            fs::write(file, "text").unwrap();
        }
        copy(&from, &to);
        let mark = folder.path().join("b:Zone.Identifier");
        assert!(fs::read(&mark).is_err());
        let source = folder.path().join("a:Zone.Identifier");
        // Only NTFS has streams.
        if fs::write(source, "[ZoneTransfer]\r\nZoneId=3\r\n").is_ok() {
            copy(&from, &to);
            assert_eq!(fs::read(mark).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
            assert_eq!(fs::read(&to).unwrap(), b"text");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_attributes_go_along() {
        use rustix::fs::{XattrFlags, getxattr, setxattr};

        let folder = tempfile::tempdir().unwrap();
        let [from, to] = ["a", "b"].map(|name| folder.path().join(name));
        for file in [&from, &to] {
            fs::write(file, "text").unwrap();
        }
        // Not every file system has them.
        if setxattr(&from, "user.tag", b"blue", XattrFlags::empty()).is_ok() {
            copy(&from, &to);
            let mut value = [0_u8; 16];
            let length = getxattr(&to, "user.tag", &mut value[..]).unwrap();
            assert_eq!(&value[..length], b"blue");
        }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    #[test]
    fn a_file_stays_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a");
        fs::write(&file, "text").unwrap();
        copy(&file, &file);
        assert_eq!(fs::read(&file).unwrap(), b"text");
    }
}
