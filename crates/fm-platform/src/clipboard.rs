//! Files on the clipboard of the system, as the file manager puts and reads them. Texts go through
//! egui.

use std::cell::RefCell;
use std::io;
use std::path::PathBuf;

use arboard::{Clipboard, Error};

/// Files that wait to be pasted.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Files {
    /// Absolute paths.
    pub paths: Vec<PathBuf>,
    /// Pasting moves them.
    pub cut: bool,
}

/// What this program has put there.
struct Own {
    files: Files,
    /// The paths as the clipboard gives them back. It follows links, which would make another file
    /// of a link that is moved.
    read: Vec<PathBuf>,
}

#[derive(Default)]
struct State {
    /// On Linux the files are gone from the clipboard when this is dropped.
    clipboard: Option<Clipboard>,
    own: Option<Own>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn wrong(error: Error) -> io::Error {
    io::Error::other(error)
}

impl State {
    fn clipboard(&mut self) -> io::Result<&mut Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = Some(Clipboard::new().map_err(wrong)?);
        }
        self.clipboard
            .as_mut()
            .ok_or_else(|| io::ErrorKind::Unsupported.into())
    }

    fn read(&mut self) -> io::Result<Option<Vec<PathBuf>>> {
        match self.clipboard()?.get().file_list() {
            Ok(paths) if paths.is_empty() => Ok(None),
            Ok(paths) => Ok(Some(paths)),
            Err(Error::ContentNotAvailable) => Ok(None),
            Err(error) => Err(wrong(error)),
        }
    }
}

/// Replaces what is on the clipboard. Call it on the thread of the event loop.
pub fn put(files: &Files) -> io::Result<()> {
    STATE.with_borrow_mut(|state| {
        state.own = None;
        let paths = &files.paths;
        state.clipboard()?.set().file_list(paths).map_err(wrong)?;
        #[cfg(windows)]
        effect::set(files.cut)?;
        let read = state.read()?.unwrap_or_default();
        state.own = (read.len() == paths.len()).then(|| Own {
            files: files.clone(),
            read,
        });
        Ok(())
    })
}

/// The files that this or another program has put there. `Ok(None)` when it holds something else.
/// Only Windows says that another program has cut them.
pub fn take() -> io::Result<Option<Files>> {
    STATE.with_borrow_mut(|state| {
        let Some(paths) = state.read()? else {
            state.own = None;
            return Ok(None);
        };
        #[cfg(windows)]
        let cut = effect::is_cut();
        #[cfg(not(windows))]
        let cut = false;
        match &state.own {
            // On Windows another program can have copied the files that were cut here.
            Some(own) if own.read == paths && (cfg!(not(windows)) || own.files.cut == cut) => {
                Ok(Some(own.files.clone()))
            }
            _ => {
                state.own = None;
                Ok(Some(Files { paths, cut }))
            }
        }
    })
}

/// Empties the clipboard. After files that were cut have moved, nobody can paste them again.
pub fn clear() -> io::Result<()> {
    STATE.with_borrow_mut(|state| {
        state.own = None;
        state.clipboard()?.clear().map_err(wrong)
    })
}

/// How the Explorer tells a cut from a copy.
#[cfg(windows)]
mod effect {
    use std::io;
    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::w;

    const COPY: u32 = 1;
    const MOVE: u32 = 2;
    const LINK: u32 = 4;

    struct Open;

    impl Open {
        fn new() -> io::Result<Self> {
            for _ in 0..10 {
                // SAFETY: a window is not needed.
                if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                    return Ok(Self);
                }
                // Another program looks at it.
                thread::sleep(Duration::from_millis(5));
            }
            Err(io::Error::last_os_error())
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: this value has opened it.
            unsafe { CloseClipboard() };
        }
    }

    fn format() -> u32 {
        // SAFETY: the text ends with a zero.
        unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
    }

    pub fn set(cut: bool) -> io::Result<()> {
        let _open = Open::new()?;
        let effect = if cut { MOVE } else { COPY | LINK };
        // SAFETY: the memory is as large as the number that is written to it, and it belongs to the
        // system as soon as the clipboard has it.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>());
            if memory.is_null() {
                return Err(io::Error::last_os_error());
            }
            let place = GlobalLock(memory).cast::<u32>();
            let is_set = !place.is_null() && {
                place.write_unaligned(effect);
                GlobalUnlock(memory);
                !SetClipboardData(format(), memory.cast()).is_null()
            };
            if !is_set {
                let error = io::Error::last_os_error();
                GlobalFree(memory);
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn is_cut() -> bool {
        let Ok(_open) = Open::new() else {
            return false;
        };
        // SAFETY: the memory is valid while the clipboard is open, and its size is looked at.
        unsafe {
            let memory = GetClipboardData(format());
            if memory.is_null() || GlobalSize(memory.cast()) < size_of::<u32>() {
                return false;
            }
            let place = GlobalLock(memory.cast()).cast::<u32>();
            if place.is_null() {
                return false;
            }
            let effect = place.read_unaligned();
            GlobalUnlock(memory.cast());
            effect & MOVE != 0 && effect & COPY == 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, since there is only one clipboard. A computer without a desktop has none.
    #[test]
    fn files_come_back_as_they_were_put() {
        if Clipboard::new().is_err() {
            return;
        }
        let folder = std::env::temp_dir();
        let name = |name: &str| folder.join(format!("fastmedia-{}-{name}", std::process::id()));
        let paths = vec![name("a b.jpg"), name("\u{fc}.jpg")];
        for path in &paths {
            std::fs::write(path, "text").unwrap();
        }
        for cut in [true, false] {
            let files = Files {
                paths: paths.clone(),
                cut,
            };
            put(&files).unwrap();
            assert_eq!(take().unwrap(), Some(files));
        }
        clear().unwrap();
        assert_eq!(take().unwrap(), None);
        for path in &paths {
            std::fs::remove_file(path).unwrap();
        }
    }
}
