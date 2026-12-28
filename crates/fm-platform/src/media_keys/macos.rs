//! Now Playing of macOS, which also brings the media keys. The framework is loaded with the first
//! film, so that the start of the program does not wait for it.

use std::io;
use std::ptr::NonNull;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread, msg_send};
use objc2_app_kit::NSImage;
use objc2_foundation::{
    NSBundle, NSData, NSMutableDictionary, NSNumber, NSSize, NSString, ns_string,
};
use winit::window::Window;

use super::{MediaKey, NowPlaying};
use crate::{EventSink, PlatformEvent};

/// Of the keys for going back and forth, in seconds.
const STEP: f64 = 10.0;

pub struct Cover(Vec<u8>);

impl Cover {
    pub fn new(png: Vec<u8>) -> io::Result<Self> {
        Ok(Self(png))
    }
}

pub struct Panel {
    center: Retained<AnyObject>,
    /// Each command with what it calls.
    keys: Vec<(Retained<AnyObject>, Retained<AnyObject>)>,
    info: Retained<NSMutableDictionary<NSString, AnyObject>>,
}

fn missing() -> io::Error {
    io::Error::other("the system has no Now Playing")
}

impl Panel {
    pub fn new(_: &Window, sink: EventSink) -> io::Result<Self> {
        let framework = ns_string!("/System/Library/Frameworks/MediaPlayer.framework");
        let framework = NSBundle::bundleWithPath(framework).ok_or_else(missing)?;
        // SAFETY: a framework of the system without conditions for loading it.
        if !unsafe { framework.load() } {
            return Err(missing());
        }
        let center = AnyClass::get(c"MPNowPlayingInfoCenter").ok_or_else(missing)?;
        let remote = AnyClass::get(c"MPRemoteCommandCenter").ok_or_else(missing)?;
        // SAFETY: class methods without arguments that return the one object of their class.
        let (center, remote): (Retained<AnyObject>, Retained<AnyObject>) = unsafe {
            (
                msg_send![center, defaultCenter],
                msg_send![remote, sharedCommandCenter],
            )
        };
        let mut panel = Self {
            center,
            keys: Vec::new(),
            info: NSMutableDictionary::new(),
        };
        // SAFETY: properties of the command centre that return a command.
        let commands: [(Retained<AnyObject>, MediaKey); 8] = unsafe {
            [
                (msg_send![&remote, playCommand], MediaKey::Play),
                (msg_send![&remote, pauseCommand], MediaKey::Pause),
                (msg_send![&remote, togglePlayPauseCommand], MediaKey::Toggle),
                (msg_send![&remote, stopCommand], MediaKey::Stop),
                (msg_send![&remote, nextTrackCommand], MediaKey::Next),
                (msg_send![&remote, previousTrackCommand], MediaKey::Previous),
                (
                    msg_send![&remote, skipForwardCommand],
                    MediaKey::SeekBy(STEP),
                ),
                (
                    msg_send![&remote, skipBackwardCommand],
                    MediaKey::SeekBy(-STEP),
                ),
            ]
        };
        for (command, key) in commands {
            let sink = sink.clone();
            panel.listen(command, move |_| sink(PlatformEvent::MediaKey(key)));
        }
        // SAFETY: as above.
        let jump: Retained<AnyObject> =
            unsafe { msg_send![&remote, changePlaybackPositionCommand] };
        panel.listen(jump, move |event| {
            // SAFETY: the events of this command have the time in seconds.
            let to: f64 = unsafe { msg_send![event, positionTime] };
            if let Ok(to) = Duration::try_from_secs_f64(to) {
                sink(PlatformEvent::MediaKey(MediaKey::SeekTo(to)));
            }
        });
        Ok(panel)
    }

    fn listen(&mut self, command: Retained<AnyObject>, run: impl Fn(&AnyObject) + 'static) {
        let block = RcBlock::new(move |event: NonNull<AnyObject>| -> isize {
            // SAFETY: the event is alive during the call.
            run(unsafe { event.as_ref() });
            // MPRemoteCommandHandlerStatusSuccess
            0
        });
        // SAFETY: the command copies the block, whose type is the one that it asks for.
        let target: Retained<AnyObject> =
            unsafe { msg_send![&command, addTargetWithHandler: &*block] };
        self.keys.push((command, target));
    }

    fn tell(&self) {
        // SAFETY: a property that copies a dictionary with texts as keys.
        unsafe { msg_send![&self.center, setNowPlayingInfo: &*self.info] }
    }

    pub fn show(&mut self, now: &NowPlaying, is_new: bool) -> io::Result<()> {
        if is_new {
            self.info.removeAllObjects();
        }
        let number = |value: f64| -> Retained<AnyObject> { NSNumber::new_f64(value).into() };
        let text = |value: &str| -> Retained<AnyObject> { NSString::from_str(value).into() };
        // The names behind the constants of the framework.
        let mut entries = vec![
            ("title", text(&now.title)),
            ("artist", text(&now.artist)),
            ("albumTitle", text(&now.album)),
            (
                "MPNowPlayingInfoPropertyElapsedPlaybackTime",
                number(now.position.as_secs_f64()),
            ),
            (
                "MPNowPlayingInfoPropertyPlaybackRate",
                number(if now.is_playing { now.speed } else { 0.0 }),
            ),
        ];
        if let Some(length) = now.length {
            entries.push(("playbackDuration", number(length.as_secs_f64())));
        }
        for (name, value) in entries {
            self.info.insert(&*NSString::from_str(name), &*value);
        }
        self.tell();
        // MPNowPlayingPlaybackStatePlaying and Paused
        let state: usize = if now.is_playing { 1 } else { 2 };
        // SAFETY: a property with one of its values.
        unsafe { msg_send![&self.center, setPlaybackState: state] }
        Ok(())
    }

    pub fn set_cover(&mut self, cover: Option<Cover>) -> io::Result<()> {
        let Some(cover) = cover else {
            return Ok(());
        };
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&cover.0));
        let image = image.ok_or_else(|| io::Error::other("not a picture"))?;
        let class = AnyClass::get(c"MPMediaItemArtwork").ok_or_else(missing)?;
        let size = image.size();
        let block = RcBlock::new(move |_: NSSize| -> NonNull<NSImage> {
            // The block keeps the picture as long as the panel can ask for it.
            NonNull::from(&*image)
        });
        // SAFETY: the initialiser of the class with the types that it asks for.
        let artwork: Option<Retained<AnyObject>> = unsafe {
            let new: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![new, initWithBoundsSize: size, requestHandler: &*block]
        };
        if let Some(artwork) = artwork {
            self.info.insert(ns_string!("artwork"), &*artwork);
            self.tell();
        }
        Ok(())
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        for (command, target) in &self.keys {
            // SAFETY: the target came from the same command.
            unsafe { msg_send![command, removeTarget: &**target] }
        }
        let nothing: Option<&AnyObject> = None;
        // SAFETY: the property takes nothing as an empty panel, and 3 means stopped.
        unsafe {
            let _: () = msg_send![&self.center, setNowPlayingInfo: nothing];
            let _: () = msg_send![&self.center, setPlaybackState: 3usize];
        }
    }
}
