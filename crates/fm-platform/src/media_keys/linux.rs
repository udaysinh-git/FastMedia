//! A player on the session bus, as the MPRIS specification describes it. The desktop sends it the
//! media keys. A thread of its own talks to the bus, which can take its time.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{env, fs, io, process, thread};

use winit::window::Window;
use zbus::{Connection, ObjectPath, OwnedVariant, Variant, connection, interface};

use super::{MediaKey, NowPlaying};
use crate::{EventSink, PlatformEvent};

const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const TRACK: &str = "/io/github/udaysinh_git/FastMedia/track";

/// The bus only takes the address of a picture, so it is a file.
pub struct Cover(std::path::PathBuf);

impl Cover {
    pub fn new(png: Vec<u8>) -> io::Result<Self> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("fastmedia-cover-{}-{number}.png", process::id());
        let cover = Self(env::temp_dir().join(name));
        fs::write(&cover.0, png)?;
        Ok(cover)
    }

    fn url(&self) -> String {
        let mut url = "file://".to_owned();
        for byte in self.0.to_string_lossy().bytes() {
            if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
                url.push(byte.into());
            } else {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
        url
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct Shown {
    now: NowPlaying,
    at: Instant,
    cover: Option<Cover>,
}

type Shared = Arc<Mutex<Shown>>;

fn lock(shared: &Shared) -> MutexGuard<'_, Shown> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Panel {
    shared: Shared,
    /// Whether the position has jumped. The thread ends when it is dropped, and with it the player.
    changed: Sender<bool>,
}

impl Panel {
    pub fn new(_: &Window, sink: EventSink) -> io::Result<Self> {
        Self::on_bus(sink)
    }

    pub(super) fn on_bus(sink: EventSink) -> io::Result<Self> {
        let shared = Arc::new(Mutex::new(Shown {
            now: NowPlaying::default(),
            at: Instant::now(),
            cover: None,
        }));
        let (changed, inbox) = channel();
        let known = Arc::clone(&shared);
        let run = move || {
            if let Err(error) = serve(&known, sink, &inbox) {
                tracing::warn!(%error, "no media keys");
            }
        };
        thread::Builder::new()
            .name("media keys".into())
            .spawn(run)?;
        Ok(Self { shared, changed })
    }

    pub fn show(&mut self, now: &NowPlaying, is_new: bool) -> io::Result<()> {
        let mut shown = lock(&self.shared);
        shown.now.clone_from(now);
        shown.at = Instant::now();
        if is_new {
            shown.cover = None;
        }
        drop(shown);
        // Fails when there is no bus, which was said already.
        let _ = self.changed.send(!is_new);
        Ok(())
    }

    pub fn set_cover(&mut self, cover: Option<Cover>) -> io::Result<()> {
        lock(&self.shared).cover = cover;
        let _ = self.changed.send(false);
        Ok(())
    }
}

fn serve(shared: &Shared, sink: EventSink, inbox: &Receiver<bool>) -> zbus::Result<()> {
    let player = Player {
        shared: Arc::clone(shared),
        sink,
    };
    let name = format!("org.mpris.MediaPlayer2.fastmedia.instance{}", process::id());
    let session = connection::Builder::session()
        .method_timeout(Duration::from_secs(5))
        .serve_at(PATH, Program)
        .serve_at(PATH, player)
        .name(name.as_str());
    let bus = zbus::block_on(session.build())?;
    while let Ok(mut has_jumped) = inbox.recv() {
        while let Ok(newer) = inbox.try_recv() {
            has_jumped |= newer;
        }
        zbus::block_on(tell(&bus, shared, has_jumped))?;
    }
    zbus::block_on(bus.close())
}

async fn tell(bus: &Connection, shared: &Shared, has_jumped: bool) -> zbus::Result<()> {
    let (status, rate, about, position) = {
        let shown = lock(shared);
        (
            status(&shown.now),
            shown.now.speed,
            about(&shown),
            micros(shown.now.position),
        )
    };
    let changed = HashMap::from([
        ("PlaybackStatus", Variant::from(status)),
        ("Rate", Variant::from(rate)),
        ("Metadata", Variant::from(about)),
    ]);
    let nobody: Option<&str> = None;
    let properties = "org.freedesktop.DBus.Properties";
    let gone: Vec<&str> = Vec::new();
    let body = (PLAYER, changed, gone);
    bus.emit_signal(nobody, PATH, properties, "PropertiesChanged", &body)
        .await?;
    if has_jumped {
        bus.emit_signal(nobody, PATH, PLAYER, "Seeked", &position)
            .await?;
    }
    Ok(())
}

fn status(now: &NowPlaying) -> &'static str {
    if now.is_playing { "Playing" } else { "Paused" }
}

fn micros(time: Duration) -> i64 {
    i64::try_from(time.as_micros()).unwrap_or(i64::MAX)
}

fn about(shown: &Shown) -> HashMap<String, OwnedVariant> {
    let now = &shown.now;
    let mut about = HashMap::new();
    let mut add = |name: &str, value: Variant<'_>| match value.try_into_owned() {
        Ok(value) => {
            about.insert(name.to_owned(), value);
        }
        Err(error) => tracing::debug!(%error, name, "the media panel misses something"),
    };
    add(
        "mpris:trackid",
        ObjectPath::from_static_str_unchecked(TRACK).into(),
    );
    add("xesam:title", now.title.as_str().into());
    if !now.artist.is_empty() {
        add("xesam:artist", vec![now.artist.as_str()].into());
    }
    if !now.album.is_empty() {
        add("xesam:album", now.album.as_str().into());
    }
    if let Some(length) = now.length {
        add("mpris:length", micros(length).into());
    }
    if let Some(cover) = &shown.cover {
        add("mpris:artUrl", cover.url().into());
    }
    about
}

struct Program;

#[interface(name = "org.mpris.MediaPlayer2")]
impl Program {
    fn raise(&self) {}

    fn quit(&self) {}

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        "FastMedia"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "io.github.udaysinh_git.FastMedia"
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    shared: Shared,
    sink: EventSink,
}

impl Player {
    fn press(&self, key: MediaKey) {
        (self.sink)(PlatformEvent::MediaKey(key));
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.press(MediaKey::Next);
    }

    fn previous(&self) {
        self.press(MediaKey::Previous);
    }

    fn pause(&self) {
        self.press(MediaKey::Pause);
    }

    fn play_pause(&self) {
        self.press(MediaKey::Toggle);
    }

    fn stop(&self) {
        self.press(MediaKey::Stop);
    }

    fn play(&self) {
        self.press(MediaKey::Play);
    }

    fn seek(&self, offset: i64) {
        self.press(MediaKey::SeekBy(offset as f64 / 1e6));
    }

    fn set_position(&self, _track: ObjectPath<'_>, position: i64) {
        if let Ok(position) = u64::try_from(position) {
            self.press(MediaKey::SeekTo(Duration::from_micros(position)));
        }
    }

    fn open_uri(&self, _uri: &str) {}

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        status(&lock(&self.shared).now)
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        lock(&self.shared).now.speed
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        about(&lock(&self.shared))
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        let shown = lock(&self.shared);
        let now = &shown.now;
        let mut position = now.position;
        if now.is_playing {
            position += shown.at.elapsed().mul_f64(now.speed.clamp(0.0, 100.0));
        }
        micros(position.min(now.length.unwrap_or(Duration::MAX)))
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}
