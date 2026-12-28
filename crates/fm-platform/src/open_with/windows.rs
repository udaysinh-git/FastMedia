use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_NO_ASSOCIATION, GetLastError, RPC_E_CHANGED_MODE,
};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
use windows_sys::Win32::UI::Shell::{
    AssocIsDangerous, OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_IDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems,
    SHOpenWithDialog, SHParseDisplayName, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub(super) fn reveal(path: &Path, inside: bool) -> io::Result<()> {
    let _com = Com::start()?;
    let item = Item::find(path)?;
    if inside {
        return execute(&item);
    }
    // Explorer opens a folder that it has never shown before without choosing the file, also when it
    // is asked with `explorer.exe /select`.
    // SAFETY: the list of the item lives until the end of this function. Without children the call
    // selects the item in the folder above it.
    check(unsafe { SHOpenFolderAndSelectItems(item.0, 0, null(), 0) })
}

pub(super) fn open(path: &Path) -> io::Result<()> {
    let _com = Com::start()?;
    match execute(&Item::find(path)?) {
        Err(error) if is(&error, ERROR_NO_ASSOCIATION) => ask(path),
        result => result,
    }
}

pub(super) fn choose_program(path: &Path) -> io::Result<()> {
    let _com = Com::start()?;
    ask(path)
}

/// Windows has a list of its own, which administrators can extend.
pub(super) fn is_program_ending(ending: &str) -> bool {
    let ending: Vec<u16> = "."
        .encode_utf16()
        .chain(ending.encode_utf16())
        .chain([0])
        .collect();
    // SAFETY: the text ends with a zero.
    unsafe { AssocIsDangerous(ending.as_ptr()) != 0 }
}

fn ask(path: &Path) -> io::Result<()> {
    let path = wide(path);
    let about = OPENASINFO {
        pcszFile: path.as_ptr(),
        pcszClass: null(),
        oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
    };
    // SAFETY: the structure and the text in it live until the call returns.
    match check(unsafe { SHOpenWithDialog(null_mut(), &about) }) {
        Err(error) if is(&error, ERROR_CANCELLED) => Ok(()),
        result => result,
    }
}

pub(super) fn open_page(address: &str) -> io::Result<()> {
    let _com = Com::start()?;
    let address: Vec<u16> = address.encode_utf16().chain([0]).collect();
    run(&mut SHELLEXECUTEINFOW {
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: address.as_ptr(),
        ..Default::default()
    })
}

/// The usual action of an item. It is named by its list and not by its path, since `ShellExecute`
/// runs `notes.exe` when it is asked for `notes`.
fn execute(item: &Item) -> io::Result<()> {
    run(&mut SHELLEXECUTEINFOW {
        // The thread ends after the call.
        fMask: SEE_MASK_IDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpIDList: item.0.cast(),
        ..Default::default()
    })
}

/// What `about` points to has to live until the end of the call.
fn run(about: &mut SHELLEXECUTEINFOW) -> io::Result<()> {
    about.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    about.nShow = SW_SHOWNORMAL;
    // SAFETY: the structure has its size, and both callers own what it points to.
    if unsafe { ShellExecuteExW(about) } != 0 {
        return Ok(());
    }
    // SAFETY: reads a number of this thread.
    let error = unsafe { GetLastError() };
    if error == ERROR_CANCELLED {
        return Ok(());
    }
    Err(io::Error::from_raw_os_error(error as i32))
}

fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == Some(code as i32)
}

fn check(result: i32) -> io::Result<()> {
    if result >= 0 {
        return Ok(());
    }
    // Codes of Windows itself come wrapped.
    let code = if result as u32 >> 16 == 0x8007 {
        result & 0xffff
    } else {
        result
    };
    Err(io::Error::from_raw_os_error(code))
}

/// The shell knows neither `/` nor the long form of a path.
fn wide(path: &Path) -> Vec<u16> {
    let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
    for unit in &mut path {
        if *unit == u16::from(b'/') {
            *unit = u16::from(b'\\');
        }
    }
    let starts = |path: &[u16], with: &str| {
        path.iter()
            .copied()
            .take(with.len())
            .eq(with.encode_utf16())
    };
    if starts(&path, r"\\?\UNC\") {
        path.drain(2..8);
    } else if starts(&path, r"\\?\") {
        path.drain(..4);
    }
    path.push(0);
    path
}

/// The shell needs COM on the thread that calls it.
struct Com {
    ends: bool,
}

impl Com {
    fn start() -> io::Result<Self> {
        let mode = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        // SAFETY: takes no pointer. `drop` ends it on the same thread.
        let result = unsafe { CoInitializeEx(null(), mode as u32) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self { ends: false });
        }
        check(result).map(|()| Self { ends: true })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.ends {
            // SAFETY: belongs to the start on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct Item(*mut ITEMIDLIST);

impl Item {
    fn find(path: &Path) -> io::Result<Self> {
        let path = wide(path);
        let mut list = null_mut();
        // SAFETY: the text ends with a zero, and the list is written before the call returns.
        check(unsafe { SHParseDisplayName(path.as_ptr(), null_mut(), &mut list, 0, null_mut()) })?;
        Ok(Self(list))
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        // SAFETY: the shell has made the list with this allocator, and nobody else has it.
        unsafe { CoTaskMemFree(self.0.cast()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_take_the_form_that_the_shell_knows() {
        let text = |path: &str| String::from_utf16(&wide(Path::new(path))).unwrap();
        assert_eq!(text(r"C:/a/b.txt"), "C:\\a\\b.txt\0");
        assert_eq!(text(r"\\?\C:\a"), "C:\\a\0");
        assert_eq!(text(r"\\?\UNC\server\a"), "\\\\server\\a\0");
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let missing = std::env::temp_dir().join("fastmedia has no such file.txt");
        assert!(open(&missing).is_err());
        assert!(reveal(&missing, false).is_err());
    }
}
