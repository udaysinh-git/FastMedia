//! What this computer has to offer: the folders of the user and the disks.

use std::path::PathBuf;

use fm_config::{UserFolder, user_folders};
use fm_ui::t;
use fm_ui::theme::{Icon, icon};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalKind {
    Folder(UserFolder),
    Drive,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalPlace {
    pub kind: LocalKind,
    pub path: PathBuf,
}

impl LocalPlace {
    pub(crate) fn name(&self) -> String {
        match self.kind {
            LocalKind::Folder(UserFolder::Home) => t!("places-home"),
            LocalKind::Folder(UserFolder::Pictures) => t!("places-pictures"),
            LocalKind::Folder(UserFolder::Videos) => t!("places-videos"),
            LocalKind::Folder(UserFolder::Music) => t!("places-music"),
            LocalKind::Folder(UserFolder::Downloads) => t!("places-downloads"),
            LocalKind::Folder(UserFolder::Desktop) => t!("places-desktop"),
            LocalKind::Drive if self.path.parent().is_none() && !cfg!(windows) => {
                t!("places-computer")
            }
            LocalKind::Drive => {
                let name = self.path.file_name().unwrap_or(self.path.as_os_str());
                let name = name.to_string_lossy();
                name.trim_end_matches('\\').to_owned()
            }
        }
    }

    pub(crate) fn icon(&self) -> Icon {
        match self.kind {
            LocalKind::Folder(UserFolder::Pictures) => icon::IMAGE,
            LocalKind::Folder(UserFolder::Videos) => icon::FILM_STRIP,
            LocalKind::Folder(UserFolder::Music) => icon::MUSIC_NOTE,
            LocalKind::Folder(_) => icon::FOLDER,
            LocalKind::Drive => icon::HARD_DRIVE,
        }
    }
}

/// Looks at the disks, so not on the interface thread. `first` gets the folders of the user before
/// a drive has had the chance to be slow.
pub(super) fn find(first: impl FnOnce(&[LocalPlace])) -> Vec<LocalPlace> {
    let folders = user_folders().into_iter().map(|(folder, path)| LocalPlace {
        kind: LocalKind::Folder(folder),
        path,
    });
    let drives = drives().into_iter().map(|path| LocalPlace {
        kind: LocalKind::Drive,
        path,
    });
    let mut places: Vec<LocalPlace> = Vec::new();
    add(&mut places, folders);
    first(&places);
    add(&mut places, drives);
    places
}

fn add(places: &mut Vec<LocalPlace>, more: impl Iterator<Item = LocalPlace>) {
    for place in more {
        // A system without a folder for music may name the home folder in its place.
        let is_known = places.iter().any(|known| known.path == place.path);
        if !is_known && place.path.is_dir() {
            places.push(place);
        }
    }
}

#[cfg(windows)]
fn drives() -> Vec<PathBuf> {
    let letters = 'A'..='Z';
    letters
        .map(|letter| format!("{letter}:\\").into())
        .collect()
}

#[cfg(target_os = "macos")]
fn drives() -> Vec<PathBuf> {
    let volumes = std::fs::read_dir("/Volumes").into_iter().flatten();
    // The disk of the system is a link to the root there.
    let mut drives: Vec<PathBuf> = volumes.flatten().map(|volume| volume.path()).collect();
    drives.retain(|drive| !drive.is_symlink());
    drives.sort();
    drives.insert(0, "/".into());
    drives
}

#[cfg(all(unix, not(target_os = "macos")))]
fn drives() -> Vec<PathBuf> {
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut drives = mounted(&mounts);
    drives.insert(0, "/".into());
    drives
}

/// The second word of each line, for the folders where a desktop mounts disks. Spaces are written
/// as `\040`.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn mounted(mounts: &str) -> Vec<PathBuf> {
    let points = mounts.lines().filter_map(|line| line.split(' ').nth(1));
    let points = points.filter(|point| {
        let roots = ["/media/", "/run/media/", "/mnt/"];
        roots.iter().any(|root| point.starts_with(root))
    });
    points
        .map(|point| point.replace("\\040", " ").into())
        .collect()
}

/// The drive of a folder of this computer is not there any more.
pub(crate) fn is_removed(_folder: &std::path::Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_disks_are_found() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /media/me/My\\040Disk vfat rw 0 0\n\
                      proc /proc proc rw 0 0\n/dev/sdc1 /mnt/backup ext4 rw 0 0\n";
        let found = [
            PathBuf::from("/media/me/My Disk"),
            PathBuf::from("/mnt/backup"),
        ];
        assert_eq!(mounted(mounts), found);
    }
}
