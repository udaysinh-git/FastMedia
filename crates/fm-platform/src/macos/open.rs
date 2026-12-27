//! Files that Finder, the Dock or `open` hand to the program. They come as Apple events and never on
//! the command line.
//!
//! winit 0.30 says that a program may set its own application delegate, but it panics when the
//! delegate is not the one it has made. So its class gets one more method, and `NSApplication` does
//! the rest: it calls the method before the event loop starts for the files of the launch, and at
//! any time later.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSString, NSURL, NSURLNameKey};

use crate::{EventSink, FrameError, PlatformEvent};

static SINK: Mutex<Option<EventSink>> = Mutex::new(None);

type OpenUrls = unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>);

/// The event loop has to exist, because it makes the delegate.
pub fn listen(mtm: MainThreadMarker, sink: &EventSink) -> Result<(), FrameError> {
    let app = NSApplication::sharedApplication(mtm);
    let delegate = app.delegate();
    let delegate = delegate.ok_or_else(|| FrameError("there is no event loop".into()))?;
    *SINK.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink.clone());
    let selector = sel!(application:openURLs:);
    let object: &AnyObject = delegate.as_ref();
    let class = object.class();
    if class.instance_method(selector).is_none() {
        // SAFETY: a function pointer, called with the arguments that `OpenUrls` names.
        let method = unsafe { std::mem::transmute::<OpenUrls, Imp>(open_urls) };
        let class = std::ptr::from_ref::<AnyClass>(class).cast_mut();
        // SAFETY: the class is registered and lacks the method. The types say: returns nothing,
        // takes two objects after the receiver and the selector.
        unsafe { class_addMethod(class, selector, method, c"v@:@@".as_ptr()) };
        // The application looks up the methods of its delegate only when it is set.
        app.setDelegate(None);
        app.setDelegate(Some(&delegate));
    }
    Ok(())
}

/// # Safety
///
/// Only for the runtime, which passes the arguments of `application:openURLs:`.
unsafe extern "C-unwind" fn open_urls(_: &AnyObject, _: Sel, _: &AnyObject, urls: &NSArray<NSURL>) {
    let paths: Vec<PathBuf> = urls.iter().filter_map(|url| path_of(&url)).collect();
    let sink = SINK.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(sink) = sink.filter(|_| !paths.is_empty()) {
        sink(PlatformEvent::OpenFiles(paths));
    }
}

/// Finder and `NSURL::to_file_path` take accents apart, so ö comes as o and a sign. That opens the
/// file, but its name has to be the one in the list of the folder.
fn path_of(url: &NSURL) -> Option<PathBuf> {
    let path = url.isFileURL().then(|| url.path()).flatten()?.to_string();
    let is_plain = path.is_ascii();
    let mut path = PathBuf::from(path);
    let mut name: Option<Retained<AnyObject>> = None;
    if !is_plain {
        // SAFETY: a constant of Foundation. The type of the value is checked below.
        let found = unsafe { url.getResourceValue_forKey_error(&mut name, NSURLNameKey) };
        if let Err(error) = found {
            tracing::debug!(%error, "no name of an opened file");
        }
    }
    if let Some(Ok(name)) = name.map(Retained::downcast::<NSString>) {
        path.set_file_name(name.to_string());
    }
    Some(path)
}
