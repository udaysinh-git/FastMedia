//! What the system is told about playback: that the screen stays on, and what its media panel
//! shows. Also brings the results of work on other threads back to their window. Batch 6.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use fm_core::ViewId;
use fm_engine::{Engine, Wake};
use fm_platform::{Awake, EventSink, KeepAwake, MediaKey};
use fm_ui::widgets::Notice;
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::{Key, NamedKey};

use crate::commands::{Command, media};
use crate::redraw::Dirty;
use crate::state::WindowState;
use crate::viewer::slideshow;
use crate::window::AppWindow;

/// A press of a key can arrive as a key and through the media panel, in any order.
const SAME_PRESS: Duration = Duration::from_millis(300);

/// One for the program.
#[derive(Default)]
pub(crate) struct System {
    awake: KeepAwake,
    #[cfg(feature = "video")]
    panel: panel::Follower,
}

impl System {
    /// After each turn of the loop. Only changes reach the system.
    pub fn follow(&mut self, windows: &mut [AppWindow], sink: &EventSink) {
        deliver(windows);
        let states = windows.iter().map(|window| &window.state);
        self.awake.set(states.map(needs).max().unwrap_or(Awake::No));
        #[cfg(feature = "video")]
        self.panel.follow(windows, sink);
        #[cfg(not(feature = "video"))]
        let _ = sink;
    }

    /// A media key, whichever window or program has the focus.
    pub fn press(&mut self, key: MediaKey, windows: &mut [AppWindow], engine: &Engine) {
        if echoes(Way::Panel) {
            return;
        }
        #[cfg(feature = "video")]
        if let Some(window) = panel::playing(windows) {
            window.run(engine, vec![command(key)], Instant::now());
        }
        #[cfg(not(feature = "video"))]
        let _ = (key, windows, engine);
    }
}

/// How long the end of the program waits for a picture that is being saved.
/// The windows are gone by then, so nobody sees it.
pub(crate) const SAVES: Duration = Duration::from_secs(20);

impl Drop for System {
    fn drop(&mut self) {
        crate::viewer::tools::save::finish(SAVES);
        media::clip::clean();
    }
}

fn needs(window: &WindowState) -> Awake {
    #[cfg(feature = "video")]
    if let Some((_, kind, _)) = window.viewer.film.open_file()
        && window
            .viewer
            .film
            .state()
            .is_some_and(|now| now.is_playing())
    {
        let is_sound = kind == fm_core::MediaKind::Audio;
        if !is_sound {
            return Awake::Screen;
        }
        if !slideshow::runs(window) {
            return Awake::Computer;
        }
    }
    if slideshow::runs(window) {
        Awake::Screen
    } else {
        Awake::No
    }
}

#[cfg_attr(not(feature = "video"), expect(dead_code))]
fn command(key: MediaKey) -> Command {
    let with = |name, number: f64| Command {
        arg: Some(number.to_string().into()),
        ..Command::new(name)
    };
    match key {
        MediaKey::Play => Command::new("playback.play"),
        MediaKey::Pause | MediaKey::Stop => Command::new("playback.pause"),
        MediaKey::Toggle => Command::new("playback.toggle"),
        MediaKey::Next => Command::new("playback.next"),
        MediaKey::Previous => Command::new("playback.previous"),
        MediaKey::SeekBy(seconds) => with("playback.seek", seconds),
        MediaKey::SeekTo(to) => with("playback.seek_to", to.as_secs_f64()),
    }
}

/// How a press reaches the program.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Way {
    Key,
    Panel,
}

/// Whether the same press has come the other way already.
fn echoes(way: Way) -> bool {
    static LAST: Mutex<Option<(Way, Instant)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let is_echo = last.is_some_and(|(by, at)| by != way && at.elapsed() < SAME_PRESS);
    *last = (!is_echo).then(|| (way, Instant::now()));
    is_echo
}

/// Whether the event is a media key that the media panel has brought already.
pub(crate) fn has_come(event: &WindowEvent) -> bool {
    use NamedKey::{
        MediaPause, MediaPlay, MediaPlayPause, MediaStop, MediaTrackNext, MediaTrackPrevious,
    };
    let WindowEvent::KeyboardInput { event, .. } = event else {
        return false;
    };
    let is_media = matches!(
        event.logical_key,
        Key::Named(
            MediaPause
                | MediaPlay
                | MediaPlayPause
                | MediaStop
                | MediaTrackNext
                | MediaTrackPrevious
        )
    );
    is_media && event.state == ElementState::Pressed && !event.repeat && echoes(Way::Key)
}

type Answer = (ViewId, Box<dyn FnOnce(&mut AppWindow) + Send>);

static ANSWERS: Mutex<Vec<Answer>> = Mutex::new(Vec::new());

/// The way back to a window from work on another thread.
#[derive(Clone)]
pub(crate) struct Reply {
    view: ViewId,
    wake: Option<Wake>,
}

impl Reply {
    pub fn to(window: &WindowState) -> Self {
        Self {
            view: window.view,
            wake: window.viewer.wake.clone(),
        }
    }

    /// For tests without a window.
    #[cfg(all(test, any(feature = "video", feature = "model3d")))]
    pub fn to_nobody() -> Self {
        Self {
            view: ViewId(0),
            wake: None,
        }
    }

    /// Runs on the thread of the event loop, unless the window is closed by then.
    pub fn send(&self, run: impl FnOnce(&mut AppWindow) + Send + 'static) {
        let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
        answers.push((self.view, Box::new(run)));
        drop(answers);
        if let Some(wake) = &self.wake {
            wake();
        }
    }

    /// A plate for a moment, as after a key.
    pub fn tell(&self, text: String) {
        self.send(|window| {
            let now = Instant::now();
            window.state.viewer.controls.tell(text, now);
        });
    }

    pub fn say(&self, text: String) {
        self.send(|window| window.state.viewer.say(Notice::new(text)));
    }
}

fn deliver(windows: &mut [AppWindow]) {
    let answers = std::mem::take(&mut *ANSWERS.lock().unwrap_or_else(PoisonError::into_inner));
    for (view, run) in answers {
        if let Some(window) = windows.iter_mut().find(|window| window.state.view == view) {
            run(window);
            window.state.dirty |= Dirty::CHROME;
            window.window.request_redraw();
        }
    }
}

#[cfg(feature = "video")]
mod panel {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use fm_core::{Cancel, MediaKind, ViewId};
    use fm_engine::{Wake, encode_png, turned};
    use fm_platform::{Cover, EventSink, MediaPanel, NowPlaying};
    use fm_video::{Films, Playback, Stage};

    use crate::startup::spawn;
    use crate::window::AppWindow;

    const COVER: u32 = 384;

    /// Keeps the media panel up to date.
    #[derive(Default)]
    pub(super) struct Follower {
        shown: Option<Shown>,
        /// The system has none, which was said once.
        is_missing: bool,
    }

    struct Shown {
        /// The panel belongs to this window.
        view: ViewId,
        panel: MediaPanel,
        file: Option<PathBuf>,
        /// On its way.
        cover: Option<Receiver<Cover>>,
    }

    fn open_now(window: &AppWindow) -> Option<Playback> {
        let now = window.state.viewer.film.state()?;
        (now.stage == Stage::Ready).then_some(now)
    }

    /// The window that the keys are for: one that plays before one that is paused, and then the one
    /// that was used last.
    pub(super) fn playing(windows: &mut [AppWindow]) -> Option<&mut AppWindow> {
        let open = windows
            .iter_mut()
            .filter(|window| open_now(window).is_some());
        let plays = |window: &AppWindow| open_now(window).is_some_and(|now| now.is_playing());
        open.max_by_key(|window| (plays(window), window.last_used))
    }

    impl Follower {
        pub fn follow(&mut self, windows: &mut [AppWindow], sink: &EventSink) {
            let is_opening = |window: &AppWindow| {
                let film = window.state.viewer.film.state();
                film.is_some_and(|film| film.stage == Stage::Opening)
            };
            let known = self.shown.as_ref().map(|shown| shown.view);
            let waits = windows
                .iter()
                .any(|window| known == Some(window.state.view) && is_opening(window));
            let Some(window) = playing(windows) else {
                // Between two songs the panel stays.
                if !waits {
                    self.shown = None;
                }
                return;
            };
            if !window.state.settings.playback.media_keys {
                self.shown = None;
                return;
            }
            let view = window.state.view;
            if self.shown.as_ref().is_some_and(|shown| shown.view != view) {
                self.shown = None;
            }
            if self.shown.is_none() && !self.is_missing {
                match MediaPanel::new(&window.window, sink) {
                    Ok(panel) => {
                        self.shown = Some(Shown {
                            view,
                            panel,
                            file: None,
                            cover: None,
                        });
                    }
                    Err(error) => {
                        self.is_missing = true;
                        tracing::warn!(%error, "no media keys");
                    }
                }
            }
            if let (Some(shown), Some(now)) = (&mut self.shown, open_now(window)) {
                shown.follow(window, &now);
            }
        }
    }

    impl Shown {
        fn follow(&mut self, window: &AppWindow, now: &Playback) {
            let viewer = &window.state.viewer;
            let about = &now.about;
            let text = |text: &Option<String>| text.clone().unwrap_or_default();
            let title = about.title.clone().filter(|title| !title.is_empty());
            let open = viewer.film.open_file();
            let file = open.map(|(_, _, file)| file);
            // The title of a window with folders is the folder.
            let music = crate::viewer::queue::music(viewer).map(|(_, name)| name);
            let name = music.as_ref().unwrap_or(&viewer.title);
            self.panel.show(&NowPlaying {
                title: title.unwrap_or_else(|| without_extension(name)),
                artist: text(&about.artist),
                album: text(&about.album),
                is_sound: open.is_some_and(|(_, kind, _)| kind == MediaKind::Audio),
                is_playing: now.is_playing(),
                position: now.position,
                length: now.duration.filter(|length| *length > Duration::ZERO),
                speed: now.speed.into(),
            });
            if self.file.as_deref() != file {
                self.file = file.map(Path::to_owned);
                self.panel.set_cover(None);
                let file = file.filter(|file| file.is_absolute());
                let wake = viewer.wake.clone();
                self.cover = file.and_then(|file| ask_for_cover(file.to_owned(), wake));
            }
            let cover = self.cover.as_ref().and_then(|cover| cover.try_recv().ok());
            if cover.is_some() {
                self.panel.set_cover(cover);
                self.cover = None;
            }
        }
    }

    /// The picture of the song or a still of the film, from another thread.
    fn ask_for_cover(file: PathBuf, wake: Option<Wake>) -> Option<Receiver<Cover>> {
        let (send, cover) = channel();
        let make = move || match make_cover(&file) {
            Ok(made) => {
                let _ = send.send(made);
                if let Some(wake) = wake {
                    wake();
                }
            }
            Err(error) => tracing::debug!(%error, "no cover for the media panel"),
        };
        spawn("cover", make).ok()?;
        Some(cover)
    }

    fn make_cover(file: &Path) -> io::Result<Cover> {
        let still = Films::default().still(file, COVER, &Cancel::new());
        let still = still.map_err(io::Error::other)?;
        let pixels = turned(still.pixels, still.orientation).map_err(io::Error::other)?;
        Cover::new(encode_png(&pixels).map_err(io::Error::other)?)
    }

    fn without_extension(name: &str) -> String {
        match name.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem.to_owned(),
            _ => name.to_owned(),
        }
    }
}

#[cfg(all(test, feature = "video"))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::commands::{find, parse};

    #[test]
    fn every_media_key_has_a_command_of_the_player() {
        let keys = [
            MediaKey::Play,
            MediaKey::Pause,
            MediaKey::Toggle,
            MediaKey::Stop,
            MediaKey::Next,
            MediaKey::Previous,
            MediaKey::SeekBy(-10.0),
            MediaKey::SeekTo(Duration::from_millis(1500)),
        ];
        for key in keys {
            let command = command(key);
            assert!(find(command.id.0).is_some(), "{key:?}");
            assert_eq!(parse(&command.to_string()), Some(command));
        }
    }

    #[test]
    fn one_press_that_comes_two_ways_counts_once() {
        assert!(!echoes(Way::Panel));
        assert!(echoes(Way::Key));
        assert!(!echoes(Way::Key));
        assert!(!echoes(Way::Key), "the user presses quickly");
        assert!(echoes(Way::Panel));
    }
}
