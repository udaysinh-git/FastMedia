//! Files that the program reads for mpv, through `mpv/stream_cb.h`.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::slice;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use crate::handle::{Error, Handle, c_text, check};
use crate::sys::*;

/// An open file. Its methods may block, and must not call into mpv.
pub trait Stream: Send + Sync {
    /// `None` when it is unknown.
    fn size(&self) -> Option<u64>;

    /// May give fewer bytes than there is room for. 0 is the end, and `None` a failure.
    fn read(&self, offset: u64, buf: &mut [u8]) -> Option<usize>;

    /// Ends a read that another thread waits in. Later ones fail.
    fn cancel(&self);
}

/// Opens an address of the protocol. Called on a thread of mpv, where it may block.
pub type OpenStream = Box<dyn Fn(&str) -> Option<Box<dyn Stream>> + Send + Sync>;

struct Reader {
    stream: Box<dyn Stream>,
    /// Only mpv's reading thread uses it, but `cancel` holds a shared borrow at the same time.
    offset: AtomicU64,
}

impl Handle {
    /// Addresses that begin with `protocol` and `://` are read through `open`. The name of a
    /// protocol can be given once for each player.
    pub fn add_streams(&self, protocol: &str, open: OpenStream) -> Result<(), Error> {
        let protocol = c_text(protocol)?;
        // The player owns it and drops it after mpv has ended.
        let open: &OpenStream = self.keep(open);
        let data = std::ptr::from_ref(open).cast_mut().cast();
        // SAFETY: the name outlives the call, and `data` lives for as long as mpv does.
        check(unsafe {
            (self.functions().mpv_stream_cb_add_ro)(self.ctx(), protocol.as_ptr(), data, open_ro)
        })
    }
}

/// A panic must not run through the C code.
fn guarded<T>(otherwise: T, work: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(otherwise)
}

unsafe extern "C" fn open_ro(
    data: *mut c_void,
    uri: *mut c_char,
    info: *mut mpv_stream_cb_info,
) -> c_int {
    // SAFETY: `data` comes from `add_streams`, and mpv passes a text that ends with zero.
    let (open, uri) = unsafe { (&*data.cast::<OpenStream>(), CStr::from_ptr(uri)) };
    let stream = guarded(None, || open(&uri.to_string_lossy()));
    let Some(stream) = stream else {
        return MPV_ERROR_LOADING_FAILED;
    };
    let reader = Box::new(Reader {
        stream,
        offset: 0.into(),
    });
    // SAFETY: mpv passes a valid struct that waits to be filled.
    unsafe {
        *info = mpv_stream_cb_info {
            cookie: Box::into_raw(reader).cast(),
            read_fn: Some(read),
            seek_fn: Some(seek),
            size_fn: Some(size),
            close_fn: Some(close),
            cancel_fn: Some(cancel),
        };
    }
    0
}

/// # Safety
/// The cookie comes from `open_ro`, and `close` has not run yet.
unsafe fn reader<'a>(cookie: *mut c_void) -> &'a Reader {
    // SAFETY: up to the caller. All access goes through shared borrows.
    unsafe { &*cookie.cast::<Reader>() }
}

unsafe extern "C" fn read(cookie: *mut c_void, buf: *mut c_char, len: u64) -> i64 {
    // SAFETY: mpv calls this between open and close, with room for `len` bytes.
    let (reader, buf) = unsafe {
        // mpv does not promise that the memory is initialised.
        std::ptr::write_bytes(buf, 0, len as usize);
        let buf = slice::from_raw_parts_mut(buf.cast::<u8>(), len as usize);
        (reader(cookie), buf)
    };
    let offset = reader.offset.load(Relaxed);
    match guarded(None, || reader.stream.read(offset, buf)) {
        Some(count) => {
            reader.offset.store(offset + count as u64, Relaxed);
            count as i64
        }
        None => -1,
    }
}

unsafe extern "C" fn seek(cookie: *mut c_void, offset: i64) -> i64 {
    // SAFETY: mpv calls this between open and close.
    let reader = unsafe { reader(cookie) };
    let Ok(to) = u64::try_from(offset) else {
        return MPV_ERROR_GENERIC.into();
    };
    reader.offset.store(to, Relaxed);
    offset
}

unsafe extern "C" fn size(cookie: *mut c_void) -> i64 {
    // SAFETY: mpv calls this between open and close.
    let reader = unsafe { reader(cookie) };
    let len = guarded(None, || reader.stream.size());
    let len = len.and_then(|len| i64::try_from(len).ok());
    len.unwrap_or(MPV_ERROR_UNSUPPORTED.into())
}

unsafe extern "C" fn close(cookie: *mut c_void) {
    // SAFETY: the box was made in `open_ro`, and mpv closes a stream once and last.
    let reader = unsafe { Box::from_raw(cookie.cast::<Reader>()) };
    guarded((), || drop(reader));
}

unsafe extern "C" fn cancel(cookie: *mut c_void) {
    // SAFETY: mpv stops calling this before it closes the stream.
    let reader = unsafe { reader(cookie) };
    guarded((), || reader.stream.cancel());
}
