//! Pictures on the clipboard of the system. Files are in [`crate::clipboard`].
//!
//! All of it can take a while for a large picture, so it does not belong on the thread of the event
//! loop.

use std::io;

/// A picture for other programs.
pub struct Picture<'a> {
    pub width: u32,
    pub height: u32,
    /// Four bytes for each pixel, upright, in sRGB, with straight alpha.
    pub rgba: &'a [u8],
    /// The same as a file.
    pub png: &'a [u8],
}

/// A picture from another program.
pub enum Pasted {
    /// A whole file, with the end of its name.
    File {
        extension: &'static str,
        bytes: Vec<u8>,
    },
    /// As in [`Picture::rgba`].
    Pixels {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

/// What is on the clipboard now. Other contents have another mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mark(u64);

pub fn mark() -> Mark {
    Mark(system::count())
}

/// Whether [`add`] can put pixels beside files here.
pub const CAN_ADD: bool = cfg!(any(windows, target_os = "macos"));

/// Puts the picture on the clipboard in place of what is there.
pub fn put(picture: &Picture<'_>) -> io::Result<()> {
    system::put(picture, None).map(drop)
}

/// Puts the picture beside the files that were put there just before `mark`. Returns false when the
/// clipboard has something else since then.
pub fn add(picture: &Picture<'_>, mark: Mark) -> io::Result<bool> {
    system::put(picture, Some(mark.0))
}

/// `Ok(None)` when no picture is there.
pub fn take() -> io::Result<Option<Pasted>> {
    system::take()
}

#[cfg(windows)]
mod system {
    use std::thread;
    use std::time::Duration;
    use std::{io, ptr, slice};

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::Graphics::Gdi::{BI_BITFIELDS, BITMAPV5HEADER, LCS_GM_IMAGES};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::{CF_DIB, CF_DIBV5};
    use windows_sys::w;

    use super::{Pasted, Picture};

    /// `sRGB` as a number.
    const SRGB: u32 = 0x7352_4742;

    pub fn count() -> u64 {
        // SAFETY: has no conditions.
        unsafe { GetClipboardSequenceNumber() }.into()
    }

    fn png() -> u32 {
        // SAFETY: the text ends with a zero.
        unsafe { RegisterClipboardFormatW(w!("PNG")) }
    }

    struct Open;

    impl Open {
        fn new() -> io::Result<Self> {
            for _ in 0..50 {
                // SAFETY: a window is not needed.
                if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                    return Ok(Self);
                }
                // Another program looks at it.
                thread::sleep(Duration::from_millis(10));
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

    pub fn put(picture: &Picture<'_>, beside: Option<u64>) -> io::Result<bool> {
        let bitmap = bitmap(picture)?;
        let open = Open::new()?;
        match beside {
            Some(mark) if mark != count() => return Ok(false),
            Some(_) => {}
            None => {
                // SAFETY: `open` holds the clipboard.
                let is_empty = unsafe { EmptyClipboard() } != 0;
                if !is_empty {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        // Programs take the first one that they know.
        set(&open, png(), &[picture.png])?;
        set(&open, CF_DIBV5.into(), &bitmap.parts())?;
        Ok(true)
    }

    fn set(_: &Open, format: u32, parts: &[&[u8]]) -> io::Result<()> {
        let size = parts.iter().map(|part| part.len()).sum();
        // SAFETY: the parts are written one after the other into memory of their size, which belongs
        // to the system as soon as the clipboard has it.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, size);
            if memory.is_null() {
                return Err(io::Error::last_os_error());
            }
            let place = GlobalLock(memory).cast::<u8>();
            let is_set = !place.is_null() && {
                let mut at = 0;
                for part in parts {
                    ptr::copy_nonoverlapping(part.as_ptr(), place.add(at), part.len());
                    at += part.len();
                }
                GlobalUnlock(memory);
                !SetClipboardData(format, memory).is_null()
            };
            if !is_set {
                let error = io::Error::last_os_error();
                GlobalFree(memory);
                return Err(error);
            }
        }
        Ok(())
    }

    struct Bitmap {
        header: BITMAPV5HEADER,
        rows: Vec<u8>,
    }

    impl Bitmap {
        fn parts(&self) -> [&[u8]; 2] {
            let header = ptr::from_ref(&self.header).cast::<u8>();
            // SAFETY: a structure of numbers without gaps, for as long as it is borrowed.
            let header = unsafe { slice::from_raw_parts(header, size_of::<BITMAPV5HEADER>()) };
            [header, &self.rows]
        }
    }

    /// The rows go from the bottom to the top, since many programs know nothing else.
    fn bitmap(picture: &Picture<'_>) -> io::Result<Bitmap> {
        let too_large = |_| io::Error::from(io::ErrorKind::FileTooLarge);
        let stride = picture.width as usize * 4;
        let mut rows = Vec::with_capacity(picture.rgba.len());
        for row in picture.rgba.rchunks_exact(stride.max(4)) {
            let (row, _) = row.as_chunks::<4>();
            rows.extend(row.iter().flat_map(|&[r, g, b, a]| [b, g, r, a]));
        }
        let header = BITMAPV5HEADER {
            bV5Size: size_of::<BITMAPV5HEADER>() as u32,
            bV5Width: picture.width.try_into().map_err(too_large)?,
            bV5Height: picture.height.try_into().map_err(too_large)?,
            bV5Planes: 1,
            bV5BitCount: 32,
            bV5Compression: BI_BITFIELDS,
            bV5SizeImage: rows.len().try_into().map_err(too_large)?,
            bV5RedMask: 0x00FF_0000,
            bV5GreenMask: 0x0000_FF00,
            bV5BlueMask: 0x0000_00FF,
            bV5AlphaMask: 0xFF00_0000,
            bV5CSType: SRGB,
            bV5Intent: LCS_GM_IMAGES as u32,
            ..Default::default()
        };
        Ok(Bitmap { header, rows })
    }

    pub fn take() -> io::Result<Option<Pasted>> {
        let _open = Open::new()?;
        let file = |extension, bytes| Ok(Some(Pasted::File { extension, bytes }));
        if let Some(bytes) = read(png())? {
            return file("png", bytes);
        }
        // Windows makes this one out of every other kind of bitmap.
        let Some(bitmap) = read(CF_DIB.into())? else {
            return Ok(None);
        };
        let Some(start) = pixels_at(&bitmap) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let mut bytes = b"BM".to_vec();
        for number in [14 + bitmap.len(), 0, 14 + start] {
            bytes.extend((number as u32).to_le_bytes());
        }
        bytes.extend(bitmap);
        file("bmp", bytes)
    }

    /// Where the pixels start in a bitmap without the header of a file.
    fn pixels_at(bitmap: &[u8]) -> Option<usize> {
        let number = |at: usize| {
            let bytes = bitmap.get(at..at + 4)?.try_into().ok()?;
            Some(u32::from_le_bytes(bytes) as usize)
        };
        let header = number(0).filter(|size| *size >= 40)?;
        let bits = number(14)? & 0xFFFF;
        let compression = number(16)?;
        let masks = match compression {
            3 if header == 40 => 12,
            6 if header == 40 => 16,
            _ => 0,
        };
        let colors = match number(32)? {
            0 if bits <= 8 => 1 << bits,
            colors => colors,
        };
        let start = header.checked_add(masks)?;
        let start = start.checked_add(colors.checked_mul(4)?)?;
        (start <= bitmap.len()).then_some(start)
    }

    /// Only while the clipboard is open.
    fn read(format: u32) -> io::Result<Option<Vec<u8>>> {
        // SAFETY: the memory is valid while the clipboard is open, and its size is asked for.
        unsafe {
            if IsClipboardFormatAvailable(format) == 0 {
                return Ok(None);
            }
            let memory = GetClipboardData(format);
            if memory.is_null() {
                return Err(io::Error::last_os_error());
            }
            let place = GlobalLock(memory).cast::<u8>();
            if place.is_null() {
                return Err(io::Error::last_os_error());
            }
            let bytes = slice::from_raw_parts(place, GlobalSize(memory)).to_vec();
            GlobalUnlock(memory);
            Ok(Some(bytes))
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io;

    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF};
    use objc2_foundation::{NSArray, NSData};

    use super::{Pasted, Picture};

    pub fn count() -> u64 {
        NSPasteboard::generalPasteboard().changeCount() as u64
    }

    pub fn put(picture: &Picture<'_>, beside: Option<u64>) -> io::Result<bool> {
        let board = NSPasteboard::generalPasteboard();
        match beside {
            Some(mark) if mark != count() => return Ok(false),
            Some(_) => {}
            None => {
                board.clearContents();
            }
        }
        // SAFETY: a constant of AppKit.
        let png = unsafe { NSPasteboardTypePNG };
        // SAFETY: nobody has to provide the data later, so there is no owner.
        unsafe { board.addTypes_owner(&NSArray::from_slice(&[png]), None) };
        if board.setData_forType(Some(&NSData::with_bytes(picture.png)), png) {
            Ok(true)
        } else {
            Err(io::Error::other("the clipboard takes no picture"))
        }
    }

    pub fn take() -> io::Result<Option<Pasted>> {
        let board = NSPasteboard::generalPasteboard();
        // SAFETY: constants of AppKit.
        let kinds = unsafe { [(NSPasteboardTypePNG, "png"), (NSPasteboardTypeTIFF, "tiff")] };
        let found = kinds.into_iter().find_map(|(kind, extension)| {
            let bytes = board.dataForType(kind)?.to_vec();
            Some(Pasted::File { extension, bytes })
        });
        Ok(found)
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::borrow::Cow;
    use std::io;
    use std::sync::{Mutex, PoisonError};

    use arboard::{Clipboard, Error, ImageData};

    use super::{Pasted, Picture};

    /// The program that has the clipboard answers for its contents, so this one stays.
    static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

    fn wrong(error: Error) -> io::Error {
        io::Error::other(error)
    }

    fn with<T>(run: impl FnOnce(&mut Clipboard) -> Result<T, Error>) -> io::Result<T> {
        let mut known = CLIPBOARD.lock().unwrap_or_else(PoisonError::into_inner);
        let clipboard = match &mut *known {
            Some(clipboard) => clipboard,
            none => none.insert(Clipboard::new().map_err(wrong)?),
        };
        run(clipboard).map_err(wrong)
    }

    pub fn count() -> u64 {
        0
    }

    pub fn put(picture: &Picture<'_>, beside: Option<u64>) -> io::Result<bool> {
        if beside.is_some() {
            return Ok(false);
        }
        with(|clipboard| {
            clipboard.set_image(ImageData {
                width: picture.width as usize,
                height: picture.height as usize,
                bytes: Cow::Borrowed(picture.rgba),
            })
        })?;
        Ok(true)
    }

    pub fn take() -> io::Result<Option<Pasted>> {
        with(|clipboard| match clipboard.get_image() {
            Ok(image) => Ok(Some(Pasted::Pixels {
                width: image.width as u32,
                height: image.height as u32,
                rgba: image.bytes.into_owned(),
            })),
            Err(Error::ContentNotAvailable) => Ok(None),
            Err(error) => Err(error),
        })
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    /// One test, since there is only one clipboard.
    #[test]
    fn a_picture_comes_back_from_the_clipboard() {
        let picture = Picture {
            width: 2,
            height: 1,
            rgba: &[255, 0, 0, 255, 0, 0, 255, 128],
            png: b"stands for a file",
        };
        put(&picture).unwrap();
        let Some(Pasted::File { extension, bytes }) = take().unwrap() else {
            panic!("nothing is there");
        };
        assert_eq!(extension, "png");
        // Windows gives memory in steps of 16 bytes.
        assert!(bytes.starts_with(picture.png));

        let copied = mark();
        assert!(add(&picture, copied).unwrap());
        if cfg!(windows) {
            assert!(!add(&picture, copied).unwrap(), "it has changed since then");
        }
    }
}
