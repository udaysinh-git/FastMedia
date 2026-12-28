use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::Library;
use crate::stream::OpenStream;
use crate::sys::*;

/// A negative answer of libmpv.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Error(pub i32);

impl std::error::Error for Error {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Ok(library) = Library::get() else {
            return write!(f, "error {}", self.0);
        };
        // SAFETY: the function accepts every number and returns a constant text.
        let text = unsafe { text((library.functions.mpv_error_string)(self.0)) };
        f.write_str(&text)
    }
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({self})", self.0)
    }
}

pub(crate) fn check(code: c_int) -> Result<(), Error> {
    if code < 0 { Err(Error(code)) } else { Ok(()) }
}

/// The type in which a property is asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Flag,
    Int,
    Float,
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// The property does not exist at the moment.
    None,
    Flag(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Nothing has happened, or somebody has called [`Handle::wakeup`].
    None,
    Shutdown,
    /// The number of the entry in the playlist, which no other file gets.
    StartFile(i64),
    FileLoaded,
    /// With the error, when the file has not ended by itself or by a command.
    EndFile(Option<Error>),
    VideoReconfig,
    PlaybackRestart,
    /// The number is the one that was given to [`Handle::observe`].
    Property(u64, Value),
    Log {
        level: String,
        prefix: String,
        text: String,
    },
    Other(i32),
}

struct Core {
    library: &'static Library,
    ctx: NonNull<mpv_handle>,
    /// mpv has their addresses. They are dropped after it has ended.
    #[expect(clippy::vec_box, reason = "libmpv keeps the address of each")]
    streams: Mutex<Vec<Box<OpenStream>>>,
}

// SAFETY: the functions of the client API can be called from every thread at the same time, except
// for `mpv_wait_event`, which only `Mpv` offers and only to one thread at a time.
unsafe impl Send for Core {}
// SAFETY: as above.
unsafe impl Sync for Core {}

impl Drop for Core {
    fn drop(&mut self) {
        // SAFETY: the last owner is gone, and render contexts are owners too.
        unsafe { (self.library.functions.mpv_terminate_destroy)(self.ctx.as_ptr()) }
    }
}

/// Sends commands to a player from any thread. The player ends with the last handle.
#[derive(Clone)]
pub struct Handle(Arc<Core>);

/// The one that receives the events of a player.
pub struct Mpv(Handle);

impl Mpv {
    /// Makes a player that is not initialised yet, so options can be set.
    pub fn create(library: &'static Library) -> Option<Self> {
        // SAFETY: Rust programs keep the C locale for numbers, which is the only condition.
        let ctx = unsafe { (library.functions.mpv_create)() };
        let ctx = NonNull::new(ctx)?;
        Some(Self(Handle(Arc::new(Core {
            library,
            ctx,
            streams: Mutex::default(),
        }))))
    }

    pub fn handle(&self) -> &Handle {
        &self.0
    }

    /// Waits for the next event, or for [`Handle::wakeup`].
    pub fn wait_event(&mut self) -> Event {
        self.wait(-1.0)
    }

    /// The same, but [`Event::None`] when nothing has come after `limit`.
    pub fn wait_event_for(&mut self, limit: Duration) -> Event {
        self.wait(limit.as_secs_f64())
    }

    /// For ever when `seconds` is negative.
    fn wait(&mut self, seconds: f64) -> Event {
        let functions = self.0.functions();
        // SAFETY: `&mut self` allows one thread only. The event stays valid until the next call,
        // and everything in it is copied before this method returns.
        unsafe {
            let event = &*(functions.mpv_wait_event)(self.0.ctx(), seconds);
            read_event(event)
        }
    }
}

impl Handle {
    pub(crate) fn functions(&self) -> &'static Functions {
        &self.0.library.functions
    }

    pub(crate) fn ctx(&self) -> *mut mpv_handle {
        self.0.ctx.as_ptr()
    }

    /// Keeps the value for as long as mpv runs.
    pub(crate) fn keep(&self, open: OpenStream) -> &OpenStream {
        let open = Box::new(open);
        let at = std::ptr::from_ref(&*open);
        let streams = self.0.streams.lock();
        streams.unwrap_or_else(PoisonError::into_inner).push(open);
        // SAFETY: the box does not move, and the list only grows until the last handle is gone.
        unsafe { &*at }
    }

    pub fn initialize(&self) -> Result<(), Error> {
        // SAFETY: the handle is valid. A second call is an error and does no harm.
        check(unsafe { (self.functions().mpv_initialize)(self.ctx()) })
    }

    pub fn set_option(&self, name: &str, value: &str) -> Result<(), Error> {
        let (name, value) = (c_text(name)?, c_text(value)?);
        // SAFETY: both texts end with zero and outlive the call.
        check(unsafe {
            (self.functions().mpv_set_option_string)(self.ctx(), name.as_ptr(), value.as_ptr())
        })
    }

    pub fn set(&self, name: &str, value: &str) -> Result<(), Error> {
        let (name, value) = (c_text(name)?, c_text(value)?);
        // SAFETY: both texts end with zero and outlive the call.
        check(unsafe {
            (self.functions().mpv_set_property_string)(self.ctx(), name.as_ptr(), value.as_ptr())
        })
    }

    /// Runs a command and waits until mpv has taken it. Not on the thread that draws.
    pub fn command(&self, args: &[&[u8]]) -> Result<(), Error> {
        let args: Vec<CString> = args
            .iter()
            .map(|arg| CString::new(*arg).map_err(|_| Error(MPV_ERROR_INVALID_PARAMETER)))
            .collect::<Result<_, _>>()?;
        let mut list: Vec<*const c_char> = args.iter().map(|arg| arg.as_ptr()).collect();
        list.push(ptr::null());
        // SAFETY: the list ends with a null pointer, and it and the texts outlive the call.
        check(unsafe { (self.functions().mpv_command)(self.ctx(), list.as_mut_ptr()) })
    }

    /// [`Value::None`] when the property does not exist at the moment.
    pub fn get(&self, name: &str, format: Format) -> Value {
        let Ok(name) = c_text(name) else {
            return Value::None;
        };
        let get = |format: c_int, data: *mut c_void| {
            // SAFETY: each call below passes a variable of the type that belongs to the format.
            unsafe {
                (self.functions().mpv_get_property)(self.ctx(), name.as_ptr(), format, data) >= 0
            }
        };
        match format {
            Format::Flag => {
                let mut value: c_int = 0;
                let done = get(MPV_FORMAT_FLAG, (&raw mut value).cast());
                done.then_some(Value::Flag(value != 0))
            }
            Format::Int => {
                let mut value = 0_i64;
                let done = get(MPV_FORMAT_INT64, (&raw mut value).cast());
                done.then_some(Value::Int(value))
            }
            Format::Float => {
                let mut value = 0_f64;
                let done = get(MPV_FORMAT_DOUBLE, (&raw mut value).cast());
                done.then_some(Value::Float(value))
            }
            Format::Text => {
                let mut value: *mut c_char = ptr::null_mut();
                let done = get(MPV_FORMAT_STRING, (&raw mut value).cast());
                (done && !value.is_null()).then(|| {
                    // SAFETY: mpv has made the text for us, and it is freed once.
                    unsafe {
                        let copy = text(value);
                        (self.functions().mpv_free)(value.cast());
                        Value::Text(copy)
                    }
                })
            }
        }
        .unwrap_or(Value::None)
    }

    /// Sends [`Event::Property`] with this number now and after each change.
    pub fn observe(&self, number: u64, name: &str, format: Format) -> Result<(), Error> {
        let name = c_text(name)?;
        let format = match format {
            Format::Flag => MPV_FORMAT_FLAG,
            Format::Int => MPV_FORMAT_INT64,
            Format::Float => MPV_FORMAT_DOUBLE,
            Format::Text => MPV_FORMAT_STRING,
        };
        // SAFETY: the name ends with zero and outlives the call.
        check(unsafe {
            (self.functions().mpv_observe_property)(self.ctx(), number, name.as_ptr(), format)
        })
    }

    /// Asks for [`Event::Log`] from this level on, for example `warn`.
    pub fn request_log(&self, level: &str) -> Result<(), Error> {
        let level = c_text(level)?;
        // SAFETY: the text ends with zero and outlives the call.
        check(unsafe { (self.functions().mpv_request_log_messages)(self.ctx(), level.as_ptr()) })
    }

    /// Ends [`Mpv::wait_event`], also the next one when none is waiting. Never blocks.
    pub fn wakeup(&self) {
        // SAFETY: the handle is valid, and every thread may call this.
        unsafe { (self.functions().mpv_wakeup)(self.ctx()) }
    }
}

pub(crate) fn c_text(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(|_| Error(MPV_ERROR_INVALID_PARAMETER))
}

/// # Safety
/// `text` is null or ends with zero.
unsafe fn text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: up to the caller.
    let text = unsafe { CStr::from_ptr(text) };
    text.to_string_lossy().into_owned()
}

/// # Safety
/// The event comes from `mpv_wait_event` and is still valid.
unsafe fn read_event(event: &mpv_event) -> Event {
    // SAFETY: `client.h` names the type of `data` for each event.
    unsafe {
        match event.event_id {
            MPV_EVENT_NONE => Event::None,
            MPV_EVENT_SHUTDOWN => Event::Shutdown,
            MPV_EVENT_START_FILE => {
                let start = &*event.data.cast::<mpv_event_start_file>();
                Event::StartFile(start.playlist_entry_id)
            }
            MPV_EVENT_FILE_LOADED => Event::FileLoaded,
            MPV_EVENT_VIDEO_RECONFIG => Event::VideoReconfig,
            MPV_EVENT_PLAYBACK_RESTART => Event::PlaybackRestart,
            MPV_EVENT_END_FILE => {
                let end = &*event.data.cast::<mpv_event_end_file>();
                let failed = end.reason == MPV_END_FILE_REASON_ERROR;
                Event::EndFile(failed.then_some(Error(end.error)))
            }
            MPV_EVENT_PROPERTY_CHANGE => {
                let property = &*event.data.cast::<mpv_event_property>();
                let data = property.data;
                let value = match property.format {
                    MPV_FORMAT_FLAG => Value::Flag(*data.cast::<c_int>() != 0),
                    MPV_FORMAT_INT64 => Value::Int(*data.cast::<i64>()),
                    MPV_FORMAT_DOUBLE => Value::Float(*data.cast::<f64>()),
                    MPV_FORMAT_STRING => Value::Text(text(*data.cast::<*const c_char>())),
                    _ => Value::None,
                };
                Event::Property(event.reply_userdata, value)
            }
            MPV_EVENT_LOG_MESSAGE => {
                let message = &*event.data.cast::<mpv_event_log_message>();
                Event::Log {
                    level: text(message.level),
                    prefix: text(message.prefix),
                    text: text(message.text).trim_end().to_owned(),
                }
            }
            other => Event::Other(other),
        }
    }
}
