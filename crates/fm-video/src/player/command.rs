//! What the interface can ask of the player, and what mpv is told for it.

use std::sync::Arc;

use fm_mpv_sys::{Error, Format, Value};

use super::control::{Control, Session, report};
#[cfg(doc)]
use super::{Playback, Track};

/// Seconds count from the start of the file, or from the current position in `Seek`.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    TogglePause,
    Pause(bool),
    /// `exact` finds the very frame, which is slower than the nearest key frame.
    Seek {
        by: f64,
        exact: bool,
    },
    SeekTo {
        to: f64,
        exact: bool,
    },
    /// Shows the next frame, or the one before, and pauses.
    Frame {
        back: bool,
    },
    Chapter(i32),
    MultiplySpeed(f64),
    SetSpeed(f64),
    /// In percent.
    AddVolume(f64),
    SetVolume(f64),
    ToggleMute,
    NextAudio,
    /// By [`Track::id`].
    SetAudio(i64),
    /// `None` for no subtitles.
    SetSubtitle(Option<i64>),
    NextSubtitle {
        back: bool,
    },
    ToggleSubtitles,
    /// In seconds.
    AddSubtitleDelay(f64),
    AddAudioDelay(f64),
    ToggleLoop,
    /// Sets the start of a loop, then its end, then removes both.
    LoopPoint,
    /// Sets any property of mpv. An error goes to [`Playback::refused`].
    Set {
        name: &'static str,
        value: String,
    },
    /// Any command of mpv, with its arguments. [`Command::run`] makes one of texts.
    Run(Vec<Vec<u8>>),
    /// Puts the present value of a property into [`Playback::watched`], for those that change too
    /// often to be watched.
    Read(&'static str),
}

impl Command {
    pub fn set(name: &'static str, value: impl ToString) -> Self {
        let value = value.to_string();
        Self::Set { name, value }
    }

    /// Use [`super::file_name`] for a path.
    pub fn run(args: &[&str]) -> Self {
        let args = args.iter().map(|arg| arg.as_bytes().to_vec());
        Self::Run(args.collect())
    }

    /// The others are for the file that is open.
    pub(super) fn is_for_all_files(&self) -> bool {
        matches!(
            self,
            Self::Set { .. } | Self::AddVolume(_) | Self::SetVolume(_) | Self::ToggleMute
        )
    }
}

impl Control {
    pub(super) fn command(&self, session: &mut Session, command: Command) {
        let is_decoder = session.way.follow(&command);
        let changed = self.set_decoder(session);
        if is_decoder {
            self.answered(session, "hwdec".into(), &changed);
            return report(changed, "hwdec");
        }
        let session = &*session;
        let handle = session.mpv.handle();
        let run = |args: &[&str]| {
            let args: Vec<&[u8]> = args.iter().map(|arg| arg.as_bytes()).collect();
            report(handle.command(&args), "command");
        };
        let number = |value: f64| format!("{value:.6}");
        let mode = |exact: bool, whence: &str| {
            let precision = if exact { "exact" } else { "keyframes" };
            format!("{whence}+{precision}")
        };
        match command {
            Command::TogglePause => {
                if handle.get("eof-reached", Format::Flag) == Value::Flag(true) {
                    run(&["seek", "0", "absolute"]);
                    report(handle.set("pause", "no"), "pause");
                } else {
                    run(&["cycle", "pause"]);
                }
            }
            Command::Pause(paused) => {
                report(
                    handle.set("pause", if paused { "yes" } else { "no" }),
                    "pause",
                );
            }
            Command::Seek { by, exact } => run(&["seek", &number(by), &mode(exact, "relative")]),
            Command::SeekTo { to, exact } => {
                run(&["seek", &number(to.max(0.0)), &mode(exact, "absolute")]);
            }
            Command::Frame { back: false } => run(&["frame-step"]),
            Command::Frame { back: true } => run(&["frame-back-step"]),
            Command::Chapter(by) => run(&["add", "chapter", &by.to_string()]),
            Command::MultiplySpeed(by) => run(&["multiply", "speed", &number(by)]),
            Command::SetSpeed(to) => report(handle.set("speed", &number(to)), "speed"),
            Command::AddVolume(by) => run(&["add", "volume", &number(by)]),
            Command::SetVolume(to) => report(handle.set("volume", &number(to)), "volume"),
            Command::ToggleMute => run(&["cycle", "mute"]),
            Command::NextAudio => run(&["cycle", "audio"]),
            Command::SetAudio(id) => report(handle.set("aid", &id.to_string()), "aid"),
            Command::SetSubtitle(id) => {
                let track = id.map_or_else(|| "no".to_owned(), |id| id.to_string());
                report(handle.set("sid", &track), "sid");
                if id.is_some() {
                    report(handle.set("sub-visibility", "yes"), "sub-visibility");
                }
            }
            Command::NextSubtitle { back } => {
                run(&["cycle", "sub", if back { "down" } else { "up" }]);
            }
            Command::ToggleSubtitles => run(&["cycle", "sub-visibility"]),
            Command::AddSubtitleDelay(by) => run(&["add", "sub-delay", &number(by)]),
            Command::AddAudioDelay(by) => run(&["add", "audio-delay", &number(by)]),
            Command::ToggleLoop => run(&["cycle-values", "loop-file", "inf", "no"]),
            Command::LoopPoint => run(&["ab-loop"]),
            Command::Set { name, value } => {
                let result = handle.set(name, &value);
                self.answered(session, name.to_owned(), &result);
                report(result, name);
            }
            Command::Run(args) => {
                let args: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
                let result = handle.command(&args);
                let line = String::from_utf8_lossy(&args.join(&b' ')).into_owned();
                self.answered(session, line, &result);
                report(result, "command");
            }
            Command::Read(name) => {
                let value = handle.get(name, Format::Text);
                self.note(session, name, &value);
            }
        }
    }

    /// Notes whether mpv has taken a general order.
    fn answered(&self, session: &Session, what: String, result: &Result<(), Error>) {
        self.shared.update(session.serial, |playback| {
            if result.is_err() == playback.refused.contains(&what) {
                return;
            }
            let refused = Arc::make_mut(&mut playback.refused);
            if result.is_err() {
                refused.insert(what);
            } else {
                refused.remove(&what);
            }
        });
    }
}
