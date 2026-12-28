//! The thread that runs mpv.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use fm_mpv_sys::{Error, Event, Format, Library, Mpv, Value};

use super::command::Command;
use super::frames::Way;
use super::stream::open_source;
use super::watch::{LISTS, LISTS_FROM, OWN_FROM, WATCHED};
use super::{File, Message, Options, PROTOCOL, Shared, Stage};
use crate::port::{Broken, FramePath};

/// A seek that says nothing for this long has failed.
const SEEK: Duration = Duration::from_secs(1);
/// Decodes on the GPU where that is known to work, and copies the frames back.
const DECODER: &str = "auto-copy";
/// Set before the start of mpv, in this order.
const OPTIONS: &[(&str, &str)] = &[
    ("config", "no"),
    ("terminal", "no"),
    ("load-scripts", "no"),
    ("ytdl", "no"),
    ("osc", "no"),
    ("osd-level", "0"),
    ("input-default-bindings", "no"),
    ("input-media-keys", "no"),
    ("audio-client-name", "FastMedia"),
    ("vo", "libmpv"),
    // zimg cuts a film that is scaled into columns that fit the cache of the processor. A column may
    // begin or end at an odd pixel, for which mpv ends the whole program with an assertion in
    // `repack.c`. swscale has no such columns. With its usual options it needs 15 ms for a frame of
    // 1080p and 30 ms for 4K, and with these it is about as fast as zimg.
    ("sws-allow-zimg", "no"),
    ("sws-fast", "yes"),
    ("sws-scaler", "bilinear"),
    ("hwdec", DECODER),
    ("idle", "yes"),
    // The last frame stays at the end.
    ("keep-open", "yes"),
    // The view asks for frames of the right shape, and rounding must not add black lines.
    ("keepaspect", "no"),
    // The software renderer of mpv cuts a film with a quarter turn as if it had turned it, which
    // reaches past the frame and ends the program. mpv must not know of the turn.
    ("video-rotate", "no"),
    // Frames arrive when they are due and not a little earlier.
    ("video-timing-offset", "0"),
    // Without a sound device films play silently, and music runs on.
    ("audio-fallback-to-null", "yes"),
    (
        "reset-on-next-file",
        "pause,speed,loop-file,ab-loop-a,ab-loop-b,audio-delay,sub-delay",
    ),
];

/// The thread that talks to mpv.
pub(super) struct Control {
    pub shared: Arc<Shared>,
    pub inbox: Receiver<Message>,
}

pub(super) struct Session {
    pub mpv: Mpv,
    /// Of the file that mpv was told to open last.
    pub serial: u64,
    /// Its number in the playlist of mpv.
    entry: Option<i64>,
    /// Its events have begun. Until then they belong to the file before it.
    started: bool,
    pub size: [i64; 2],
    /// The file comes through [`PROTOCOL`].
    pub is_remote: bool,
    /// Orders for a file that has not begun. Before that, mpv takes them for the file before it.
    waiting: Vec<Command>,
    /// See [`Options::watch`].
    pub watch: Vec<&'static str>,
    pub way: Way,
}

impl Control {
    pub fn run(&self, options: Options) {
        // Commands before the first file have nothing to act on.
        while let Ok(message) = self.inbox.recv() {
            match message {
                Message::Quit => return,
                Message::Load(serial, file) => match self.open(&options) {
                    Ok(mpv) => {
                        self.shared.lock().handle = Some(mpv.handle().clone());
                        let own = options.mpv.iter().rev().find(|(name, _)| name == "hwdec");
                        let decoder = own.map_or(DECODER, |(_, value)| value).to_owned();
                        let mut session = Session {
                            mpv,
                            serial,
                            entry: None,
                            started: false,
                            size: [0; 2],
                            is_remote: false,
                            waiting: Vec::new(),
                            watch: options.watch,
                            way: Way::new(decoder),
                        };
                        self.load(&mut session, serial, file);
                        self.play(&mut session);
                        // It owns the render context, which goes before the player.
                        self.end_way(&mut session);
                        self.shared.lock().handle = None;
                        return;
                    }
                    Err(reason) => {
                        tracing::warn!(reason, "no video and no sound");
                        self.shared.update(serial, |playback| {
                            playback.stage = Stage::Failed(reason.as_str().into());
                        });
                    }
                },
                Message::Stop | Message::Command(_) => {}
            }
        }
    }

    fn open(&self, options: &Options) -> Result<Mpv, String> {
        let library = Library::get().map_err(|error| error.to_string())?;
        let mpv = Mpv::create(library).ok_or("mpv does not start")?;
        let handle = mpv.handle();
        let ours = OPTIONS.iter().copied();
        let more = options.mpv.iter();
        for (name, value) in ours.chain(more.map(|(name, value)| (name.as_str(), value.as_str()))) {
            // Builds differ in the parts they contain.
            if let Err(error) = handle.set_option(name, value) {
                tracing::debug!(name, value, %error, "mpv does not take an option");
            }
        }
        let failed = |error: Error| format!("mpv does not start: {error}");
        if let Err(error) = handle.request_log("warn") {
            tracing::debug!(%error, "mpv gives no messages");
        }
        handle.initialize().map_err(failed)?;
        for (number, (name, format)) in (0..).zip(WATCHED) {
            handle.observe(number, name, format).map_err(failed)?;
        }
        for (number, name) in (LISTS_FROM..).zip(LISTS) {
            handle.observe(number, name, Format::Text).map_err(failed)?;
        }
        for (number, name) in (OWN_FROM..).zip(&options.watch) {
            handle.observe(number, name, Format::Text).map_err(failed)?;
        }
        let shared = Arc::clone(&self.shared);
        // Weak, since the player owns the function.
        let shared = Arc::downgrade(&shared);
        let source = Box::new(move |address: &str| open_source(&shared, address));
        handle.add_streams(PROTOCOL, source).map_err(failed)?;
        Ok(mpv)
    }

    fn play(&self, session: &mut Session) {
        loop {
            loop {
                match self.inbox.try_recv() {
                    Ok(Message::Load(serial, file)) => self.load(session, serial, file),
                    Ok(Message::Stop) => {
                        self.leave(session);
                        session.started = false;
                        session.entry = None;
                        report(session.mpv.handle().command(&[b"stop"]), "stop");
                    }
                    Ok(Message::Command(command)) => {
                        if session.entry.is_some() && !session.started {
                            session.waiting.push(command);
                        } else {
                            self.command(session, command);
                        }
                    }
                    Ok(Message::Quit) | Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => break,
                }
            }
            self.mend_way(session);
            let event = session.mpv.wait_event();
            if event == Event::Shutdown {
                return;
            }
            self.event(session, event);
        }
    }

    /// Orders that waited for a file which nobody wants any more. Some are for all files.
    fn leave(&self, session: &mut Session) {
        for command in std::mem::take(&mut session.waiting) {
            if command.is_for_all_files() {
                self.command(session, command);
            }
        }
    }

    fn load(&self, session: &mut Session, serial: u64, file: File) {
        self.leave(session);
        if !self.shared.is_current(serial) {
            return;
        }
        session.serial = serial;
        session.started = false;
        session.size = [0; 2];
        session.is_remote = file.source.is_some();
        // What was read once belongs to the last file.
        self.shared.update(serial, |playback| {
            let watch = &session.watch;
            let watched = Arc::make_mut(&mut playback.watched);
            watched.retain(|name, _| watch.contains(&name.as_str()));
        });
        if let Err(reason) = self.choose_way(session, &file.name) {
            session.entry = None;
            return self.fail(session, &reason);
        }
        let handle = session.mpv.handle();
        let start = match file.start {
            Duration::ZERO => "none".to_owned(),
            start => format!("{:.3}", start.as_secs_f64()),
        };
        report(handle.set("start", &start), "start");
        // Reads ahead, as it does for its own network files.
        let cache = if file.source.is_some() { "yes" } else { "auto" };
        report(handle.set("cache", cache), "cache");
        self.shared
            .lend(file.source.map(|source| (file.name.clone(), source)));
        let result = handle.command(&[b"loadfile", &file.name, b"replace"]);
        session.entry = match handle.get("playlist/0/id", Format::Int) {
            Value::Int(entry) => Some(entry),
            _ => None,
        };
        if let Err(error) = result {
            session.entry = None;
            self.fail(session, &error.to_string());
        }
    }

    fn fail(&self, session: &Session, reason: &str) {
        tracing::warn!(reason, "a file does not play");
        self.shared.update(session.serial, |playback| {
            playback.stage = Stage::Failed(reason.into());
        });
    }

    fn event(&self, session: &mut Session, event: Event) {
        match event {
            // Files that are opened in quick succession begin one after the other. A question for the
            // path would come too late for a file that fails at once.
            Event::StartFile(entry) => {
                session.started = session.entry == Some(entry);
                if session.started {
                    for command in std::mem::take(&mut session.waiting) {
                        self.command(session, command);
                    }
                }
            }
            Event::Log {
                level,
                prefix,
                text,
            } => {
                tracing::debug!(level, prefix, "mpv: {text}");
                // mpv draws a blue frame then and says so nowhere else.
                if session.way.path() == FramePath::Gpu
                    && matches!(&*level, "error" | "fatal")
                    && prefix.starts_with("libmpv_render")
                {
                    tracing::warn!(text, "mpv cannot draw this film on the GPU");
                    self.shared.exchange.set_broken(Broken::Failed);
                }
            }
            Event::Property(number @ OWN_FROM.., value) => {
                let index = (number - OWN_FROM) as usize;
                if let Some(name) = session.watch.get(index) {
                    self.note(session, name, &value);
                }
            }
            _ if !session.started => {
                // These do not belong to a file.
                if let Event::Property(number @ 7..=8, value) = event {
                    self.changed(session, number, &value);
                }
            }
            Event::FileLoaded => {
                self.refresh(session);
                self.read_about(session);
                self.shared.update(session.serial, |playback| {
                    playback.stage = Stage::Ready;
                });
                self.check_format(session, false);
            }
            Event::EndFile(Some(error)) => {
                session.started = false;
                session.entry = None;
                self.fail(session, &error.to_string());
            }
            // An unchanged value is not reported again for the next file.
            Event::VideoReconfig => {
                self.check_format(session, false);
                self.refresh(session);
            }
            Event::PlaybackRestart => {
                self.check_format(session, true);
                self.shared.lock().seeking = None;
                self.refresh(session);
                // The end of a seek. While the file is paused, nobody asks for the new position.
                (self.shared.wake)();
            }
            Event::Property(LISTS_FROM.., _) => self.read_about(session),
            Event::Property(0, _) if self.is_seeking() => {}
            Event::Property(number, value) => self.changed(session, number, &value),
            _ => {}
        }
    }

    fn is_seeking(&self) -> bool {
        let since = self.shared.lock().seeking;
        since.is_some_and(|since| since.elapsed() < SEEK)
    }
}

/// Such errors are normal, for example a seek while no file is open.
pub(super) fn report(result: Result<(), Error>, what: &str) {
    if let Err(error) = result {
        tracing::debug!(%error, what, "mpv refuses");
    }
}
