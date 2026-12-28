//! What this computer has to offer: the folders of the user and the disks.

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use fm_config::{UserFolder, user_folders};
use fm_platform::Drive;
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
    /// The name that the user has given to a drive, or nothing.
    pub label: String,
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
                let name = name.trim_end_matches('\\');
                if self.label.is_empty() {
                    name.to_owned()
                } else {
                    t!("sidebar-drive", name = &*self.label, letter = name)
                }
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

/// How often the disks are looked at. A card has to show within two seconds.
pub(super) const EVERY: Duration = Duration::from_secs(1);

/// Looks at the disks for as long as `tell` returns true, so it needs a thread of its own. `tell`
/// gets the places when they are different, and at first the folders of the user before a drive has
/// had the chance to be slow.
pub(super) fn follow(
    disks: impl Fn() -> Vec<Drive>,
    every: Duration,
    mut tell: impl FnMut(Vec<LocalPlace>) -> bool,
) {
    let folders = user_folders().into_iter().map(|(folder, path)| LocalPlace {
        kind: LocalKind::Folder(folder),
        path,
        label: String::new(),
    });
    let mut own = Vec::new();
    add(&mut own, folders);
    if !tell(own.clone()) {
        return;
    }
    let mut last = None;
    loop {
        let now = disks();
        if last.as_ref() != Some(&now) {
            let mut places = own.clone();
            let drives = now.iter().cloned().map(|Drive { path, label }| LocalPlace {
                kind: LocalKind::Drive,
                path,
                label,
            });
            add(&mut places, drives);
            last = Some(now);
            if !tell(places) {
                return;
            }
        }
        thread::sleep(every);
    }
}

fn add(places: &mut Vec<LocalPlace>, more: impl Iterator<Item = LocalPlace>) {
    for place in more {
        // A system without a folder for music may name the home folder in its place.
        let is_known = places.iter().any(|known| known.path == place.path);
        // A drive on the network is not asked whether it is there.
        let is_there = || place.kind == LocalKind::Drive || place.path.is_dir();
        if !is_known && is_there() {
            places.push(place);
        }
    }
}

#[cfg(windows)]
pub(super) fn drives() -> Vec<Drive> {
    fm_platform::drives()
}

#[cfg(target_os = "macos")]
pub(super) fn drives() -> Vec<Drive> {
    let volumes = std::fs::read_dir("/Volumes").into_iter().flatten();
    // The disk of the system is a link to the root there.
    let mut drives: Vec<PathBuf> = volumes.flatten().map(|volume| volume.path()).collect();
    drives.retain(|drive| !drive.is_symlink());
    drives.sort();
    drives.insert(0, "/".into());
    unnamed(drives)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn drives() -> Vec<Drive> {
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut drives = mounted(&mounts);
    drives.insert(0, "/".into());
    unnamed(drives)
}

/// The folder where they are mounted has their name.
#[cfg(unix)]
fn unnamed(drives: Vec<PathBuf>) -> Vec<Drive> {
    let drives = drives.into_iter().map(|path| Drive {
        path,
        label: String::new(),
    });
    drives.collect()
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

/// The drives that were there before and are not in the new list, together with those that were gone
/// already and have not come back.
pub(super) fn gone(old: &[LocalPlace], gone: &[PathBuf], new: &[LocalPlace]) -> Vec<PathBuf> {
    let is_drive = |place: &&LocalPlace| place.kind == LocalKind::Drive;
    let old = old.iter().filter(is_drive).map(|place| &place.path);
    let mut all: Vec<PathBuf> = gone.iter().chain(old).cloned().collect();
    all.retain(|drive| !new.iter().any(|place| place.path == *drive));
    all.sort();
    all.dedup();
    all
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

    #[test]
    fn disks_come_and_go() {
        let disk = |name: &str| Drive {
            path: name.into(),
            label: String::new(),
        };
        let lists = [
            vec![disk("/")],
            vec![disk("/")],
            vec![disk("/"), disk("/media/card")],
            vec![disk("/")],
        ];
        let step = std::cell::Cell::new(0);
        let next = || {
            let list = lists[step.get().min(3)].clone();
            step.set(step.get() + 1);
            list
        };
        let mut told = Vec::new();
        follow(next, Duration::ZERO, |places| {
            let drives = places.iter().filter(|place| place.kind == LocalKind::Drive);
            told.push(drives.cloned().collect::<Vec<_>>());
            told.len() < 4
        });
        // The user's folders first, then only what is different.
        let counts: Vec<usize> = told.iter().map(Vec::len).collect();
        assert_eq!(counts, [0, 1, 2, 1]);
        let card = PathBuf::from("/media/card");
        assert_eq!(gone(&told[2], &[], &told[3]), [card.clone()]);
        assert_eq!(gone(&told[3], &[card.clone()], &told[3]), [card.clone()]);
        assert!(gone(&told[3], &[card], &told[2]).is_empty());
    }
}
