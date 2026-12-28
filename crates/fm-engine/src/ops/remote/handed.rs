//! Files for other programs, which know nothing of servers and archives. Each comes into a folder of
//! its own, so that it keeps its name.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Duration;

use fm_core::{Location, PlaceId, SourceKey, VfsError, VfsErrorKind};
use fm_vfs::{LocalStorage, Storage};

use super::{Found, Side, Work, allowed_here};
use crate::FileReport;
use crate::ops::rename::{at, failed};
use crate::ops::{OpCx, Transfer};
use crate::remotes::Remotes;

/// A file that no program has written to for this long goes away.
const STAYS: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Another program can have changed what was brought for it, which then stays as it is.
const COPIES: u32 = 100;
/// The folder of the places of which nothing may stay after the end of the program.
const FOR_NOW: &str = "session";
const PART: &str = ".fastmedia.part";

/// The folder of these files, with one folder in it for each place.
pub(crate) struct Handed(pub PathBuf);

impl Handed {
    fn place(&self, place: PlaceId, stays: bool) -> PathBuf {
        let name = format!("{:016x}", place.0);
        if stays {
            self.0.join(name)
        } else {
            self.0.join(FOR_NOW).join(name)
        }
    }

    #[cfg(feature = "net")]
    pub fn size_of(&self, place: PlaceId) -> u64 {
        size(&self.place(place, true)) + size(&self.place(place, false))
    }

    #[cfg(feature = "net")]
    pub fn forget(&self, place: PlaceId) -> io::Result<()> {
        for stays in [true, false] {
            match fs::remove_dir_all(self.place(place, stays)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    /// At the end of the program. Another program can still have one of them open.
    pub fn end(&self) {
        if let Err(error) = fs::remove_dir_all(self.0.join(FOR_NOW))
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::debug!(%error, "files for other programs stay until the next time");
        }
    }

    /// Once in a session, before the first new file.
    fn tidy(&self) {
        self.end();
        let places = fs::read_dir(&self.0).into_iter().flatten().flatten();
        for file in places.filter_map(|place| fs::read_dir(place.path()).ok()) {
            for folder in file.flatten() {
                if !is_young(&folder.path())
                    && let Err(error) = fs::remove_dir_all(folder.path())
                {
                    tracing::debug!(%error, "an old file for another program stays");
                }
            }
        }
    }
}

fn is_young(folder: &Path) -> bool {
    let is_new = |path: &Path| {
        let changed = fs::metadata(path).and_then(|about| about.modified());
        // A date in the future counts as new.
        changed.is_ok_and(|time| time.elapsed().map_or(true, |age| age < STAYS))
    };
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    is_new(folder) || files.map(|file| file.path()).any(|file| is_new(&file))
}

#[cfg(feature = "net")]
fn size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let sizes = entries.map(|entry| match entry.metadata() {
        Ok(about) if about.is_dir() => size(&entry.path()),
        Ok(about) => about.len(),
        Err(_) => 0,
    });
    sizes.sum()
}

pub(super) fn hand_over(
    items: &[Location],
    most: Option<u64>,
    remotes: &Remotes,
    cx: &OpCx<'_>,
    report: &mut FileReport,
) -> Result<(), VfsError> {
    static TIDY: Once = Once::new();
    let handed = remotes.handed().ok_or(VfsErrorKind::Unsupported)?;
    TIDY.call_once(|| handed.tidy());
    let mut work = Work::new(Transfer::Copy, cx, report);
    let mut found = Vec::new();
    for item in items {
        let side = Side::of(item, remotes)?;
        // Without a wait for a server that is away: somebody looks at the screen.
        let about = side.look(cx.cancel)?.ok_or(VfsErrorKind::NotFound)?;
        work.count(&side, &about, &Side::Here(handed.0.clone()))?;
        found.push((item, side, about));
    }
    if most.is_some_and(|most| work.state.bytes_left > most) {
        return Err(VfsErrorKind::TooLarge.into());
    }
    for (item, side, about) in found {
        let made = match &side {
            Side::Here(path) => {
                let left = work.state.bytes_left.saturating_sub(about.size);
                work.done(left);
                path.clone()
            }
            _ => {
                let stays = item.place == PlaceId::LOCAL || remotes.may_keep(item);
                work.hand(&side, &about, &handed.place(item.place, stays))?
            }
        };
        work.report.created.push(at(&made));
    }
    Ok(())
}

impl Work<'_, '_> {
    fn hand(&mut self, from: &Side, about: &Found, base: &Path) -> Result<PathBuf, VfsError> {
        let name = allowed_here(&from.name().ok_or(VfsErrorKind::NameNotAllowed)?);
        let key = SourceKey::new(b"handed", &from.location(), &about.version());
        let key: String = key.0[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let (left, done) = (self.state.bytes_left, self.state.done);
        for number in 1..COPIES {
            let folder = base.join(format!("{key}-{number}"));
            let to = folder.join(&name);
            fs::create_dir_all(&folder).map_err(|error| failed(&folder, error))?;
            match self.bring(from, about, &to, &folder.join(PART)) {
                Err(error) if error.kind == VfsErrorKind::AlreadyExists => {
                    self.state.bytes_left = left;
                    self.state.done = done;
                }
                result => return result.map(|()| to),
            }
        }
        Err(VfsErrorKind::AlreadyExists.into())
    }

    /// `AlreadyExists` when something else is there.
    fn bring(
        &mut self,
        from: &Side,
        about: &Found,
        to: &Path,
        part: &Path,
    ) -> Result<(), VfsError> {
        self.check()?;
        let wrong = |error| failed(to, error);
        let taken = || VfsError::from(VfsErrorKind::AlreadyExists);
        let there = fs::symlink_metadata(to).ok();
        if about.is_folder {
            if there.as_ref().is_some_and(|there| !there.is_dir()) {
                return Err(taken());
            }
            fs::create_dir_all(to).map_err(wrong)?;
            let mut names = HashSet::new();
            for (below, about) in from.inside(self.cx.cancel)? {
                // A link could lead back to where it is.
                if about.is_folder && about.is_link {
                    continue;
                }
                let name = allowed_here(&below.name().ok_or(VfsErrorKind::NameNotAllowed)?);
                self.bring(&below, &about, &to.join(&name), part)?;
                names.insert(name);
            }
            for entry in fs::read_dir(to).map_err(wrong)? {
                let name = entry.map_err(wrong)?.file_name();
                if !names.contains(&*name.to_string_lossy()) {
                    return Err(taken());
                }
            }
            return Ok(());
        }
        let left = self.state.bytes_left.saturating_sub(about.size);
        match there {
            Some(there) => {
                let there = Found::from(&there);
                let is_same = about.is_same(&there)
                    || about.mtime_ns.is_none() && !there.is_folder && there.size == about.size;
                if !is_same {
                    return Err(taken());
                }
            }
            None => {
                let (storage, path): (&dyn Storage, _) = match from {
                    Side::There(storage, path) => (&**storage, path),
                    Side::Packed(path) => (&LocalStorage, path),
                    Side::Here(_) => return Err(VfsErrorKind::Unsupported.into()),
                };
                // Of another file, or of one that has changed since.
                let _ = fs::remove_file(part);
                self.fill(storage, path, about, part)?;
                fs::rename(part, to).map_err(wrong)?;
            }
        }
        self.done(left);
        Ok(())
    }
}
