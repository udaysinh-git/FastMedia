//! Memory that the host and one worker share: a number, the bytes of the file, and the pixels.

use std::ffi::c_void;
use std::io;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use bytes::Bytes;

const HEAD: usize = 64 << 10;
/// Larger files are read in parts.
pub const INPUT: usize = 64 << 20;
/// More than the largest picture that a decoder may give.
pub const OUTPUT: usize = 768 << 20;
pub const SIZE: usize = HEAD + INPUT + OUTPUT;

#[derive(Copy, Clone)]
pub enum Area {
    Input,
    Output,
}

/// Address space for all of it. Pages take memory when they are used for the first time.
pub struct Section {
    base: NonNull<u8>,
    #[cfg(windows)]
    pub handle: std::os::windows::io::OwnedHandle,
    #[cfg(unix)]
    pub file: std::os::fd::OwnedFd,
}

// SAFETY: the address is valid in every thread until the drop. Its bytes are only touched by copies
// inside the bounds and by one atomic number.
unsafe impl Send for Section {}
// SAFETY: as above.
unsafe impl Sync for Section {}

impl Section {
    /// The number of the last call that nobody waits for any more.
    pub fn cancelled(&self) -> &AtomicU32 {
        // SAFETY: the start of the section is committed, aligned and only used as this number.
        unsafe { AtomicU32::from_ptr(self.base.as_ptr().cast()) }
    }

    /// `None` when it does not fit.
    pub fn write(&self, area: Area, at: u64, bytes: &[u8]) -> Option<()> {
        let to = self.place(area, at, bytes.len())?;
        // SAFETY: `place` has checked the bounds, and `bytes` is not part of the section. The other
        // process may write at the same time, which gives wrong pixels and nothing worse.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), to.as_ptr(), bytes.len()) };
        Some(())
    }

    /// `None` when the section ends before that.
    pub fn read(&self, area: Area, at: u64, bytes: &mut [u8]) -> Option<()> {
        let from = self.place(area, at, bytes.len())?;
        // SAFETY: as in `write`.
        unsafe { ptr::copy_nonoverlapping(from.as_ptr(), bytes.as_mut_ptr(), bytes.len()) };
        Some(())
    }

    /// The first bytes of the input without a copy, for the worker. The host writes there only when
    /// it begins with another file, and the decoder of this one is not asked again after that.
    pub fn input(self: &Arc<Self>, len: usize) -> Option<Bytes> {
        let start = self.place(Area::Input, 0, len)?;
        Some(Bytes::from_owner(Input {
            _section: Arc::clone(self),
            start,
            len,
        }))
    }

    /// Checks the bounds and makes sure that there is memory.
    fn place(&self, area: Area, at: u64, len: usize) -> Option<NonNull<u8>> {
        let (start, most) = match area {
            Area::Input => (HEAD, INPUT),
            Area::Output => (HEAD + INPUT, OUTPUT),
        };
        let at = usize::try_from(at).ok()?;
        if at.checked_add(len)? > most {
            return None;
        }
        // SAFETY: the sum is inside of the section.
        let place = unsafe { self.base.add(start + at) };
        commit(place, len).then_some(place)
    }
}

struct Input {
    _section: Arc<Section>,
    start: NonNull<u8>,
    len: usize,
}

// SAFETY: the bytes stay mapped as long as the section, which this holds, and are only read.
unsafe impl Send for Input {}

impl AsRef<[u8]> for Input {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `input` has checked the bounds, and nobody writes while a decoder reads.
        unsafe { std::slice::from_raw_parts(self.start.as_ptr(), self.len) }
    }
}

#[cfg(windows)]
mod map {
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEM_COMMIT, MEMORY_MAPPED_VIEW_ADDRESS,
        MapViewOfFile, PAGE_READWRITE, SEC_RESERVE, UnmapViewOfFile, VirtualAlloc,
    };

    use super::*;

    impl Section {
        pub fn create() -> io::Result<Self> {
            // SAFETY: a section without a name and a file. The handle is checked and new.
            let handle = unsafe {
                let handle = CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    ptr::null(),
                    PAGE_READWRITE | SEC_RESERVE,
                    0,
                    SIZE as u32,
                    ptr::null(),
                );
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                OwnedHandle::from_raw_handle(handle)
            };
            Self::open(handle)
        }

        pub fn open(handle: OwnedHandle) -> io::Result<Self> {
            let access = FILE_MAP_READ | FILE_MAP_WRITE;
            // SAFETY: a section smaller than `SIZE` makes the call fail.
            let view = unsafe { MapViewOfFile(handle.as_raw_handle(), access, 0, 0, SIZE) };
            let base = NonNull::new(view.Value.cast()).ok_or_else(io::Error::last_os_error)?;
            let section = Self { base, handle };
            if !commit(base, HEAD) {
                return Err(io::Error::last_os_error());
            }
            Ok(section)
        }
    }

    impl Drop for Section {
        fn drop(&mut self) {
            let view = MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.base.as_ptr().cast(),
            };
            // SAFETY: the view is ours and nothing points into it any more.
            unsafe { UnmapViewOfFile(view) };
        }
    }

    /// Pages that nobody has committed end the process that touches them, so the host commits the
    /// pages of a worker again, which changes nothing in them.
    pub fn commit(place: NonNull<u8>, len: usize) -> bool {
        let place: *const c_void = place.as_ptr().cast();
        // SAFETY: the pages belong to our view of the section.
        len == 0 || !unsafe { VirtualAlloc(place, len, MEM_COMMIT, PAGE_READWRITE) }.is_null()
    }
}

#[cfg(unix)]
mod map {
    use std::os::fd::OwnedFd;

    use rustix::fs::ftruncate;
    use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

    use super::*;

    impl Section {
        pub fn create() -> io::Result<Self> {
            Self::open(memory()?)
        }

        pub fn open(file: OwnedFd) -> io::Result<Self> {
            if rustix::fs::fstat(&file)?.st_size < SIZE as _ {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let (access, flags) = (ProtFlags::READ | ProtFlags::WRITE, MapFlags::SHARED);
            // SAFETY: a new mapping at a place that the system chooses.
            let base = unsafe { mmap(ptr::null_mut(), SIZE, access, flags, &file, 0) }?;
            let base = NonNull::new(base.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
            Ok(Self { base, file })
        }
    }

    impl Drop for Section {
        fn drop(&mut self) {
            // SAFETY: the mapping is ours and nothing points into it any more.
            let _ = unsafe { munmap(self.base.as_ptr().cast::<c_void>(), SIZE) };
        }
    }

    /// Sealed, since a worker that makes it smaller would end the host.
    #[cfg(target_os = "linux")]
    fn memory() -> io::Result<OwnedFd> {
        use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
        let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
        let file = memfd_create("fastmedia", flags)?;
        ftruncate(&file, SIZE as u64)?;
        fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        Ok(file)
    }

    /// macOS lets nobody change the size a second time.
    #[cfg(not(target_os = "linux"))]
    fn memory() -> io::Result<OwnedFd> {
        use std::sync::atomic::Ordering;

        use rustix::fs::Mode;
        use rustix::shm::{self, OFlags};
        static COUNT: AtomicU32 = AtomicU32::new(0);
        loop {
            let count = COUNT.fetch_add(1, Ordering::Relaxed);
            let name = format!("/fastmedia-{}-{count}", std::process::id());
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::RDWR;
            match shm::open(&*name, flags, Mode::RUSR | Mode::WUSR) {
                // Left by another process that was ended between these two calls.
                Err(rustix::io::Errno::EXIST) => {}
                file => {
                    let file = file?;
                    shm::unlink(&*name)?;
                    ftruncate(&file, SIZE as u64)?;
                    return Ok(file);
                }
            }
        }
    }

    pub fn commit(_: NonNull<u8>, _: usize) -> bool {
        true
    }

    impl Section {
        /// Gives the pages of a large picture back.
        #[cfg(target_os = "linux")]
        pub fn forget_output(&self) {
            use rustix::fs::{FallocateFlags, fallocate};
            let hole = FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE;
            let _ = fallocate(&self.file, hole, (HEAD + INPUT) as u64, OUTPUT as u64);
        }
    }
}

use map::commit;

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    #[test]
    fn copies_stay_inside() {
        let section = Section::create().unwrap();
        let mut back = [0; 3];
        section.write(Area::Input, 5, b"abc").unwrap();
        section.write(Area::Output, 5, b"def").unwrap();
        section.read(Area::Input, 5, &mut back).unwrap();
        assert_eq!(&back, b"abc");
        // Nobody has written there.
        let end = OUTPUT as u64 - 3;
        section.read(Area::Output, end, &mut back).unwrap();
        assert_eq!(back, [0; 3]);
        assert!(section.read(Area::Output, end + 1, &mut back).is_none());
        assert!(section.write(Area::Input, u64::MAX, b"a").is_none());
        let section = Arc::new(section);
        let input = section.input(8).unwrap();
        assert_eq!(&input[5..], b"abc");
        assert!(section.input(INPUT + 1).is_none());
        section.cancelled().store(7, Ordering::Relaxed);
        section.read(Area::Input, 5, &mut back).unwrap();
        assert_eq!(&back, b"abc");
    }
}
