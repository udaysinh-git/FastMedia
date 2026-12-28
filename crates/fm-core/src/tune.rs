//! Numbers of the settings for code that does not see them: how long something waits, how much is
//! kept, how far a step goes. The shell writes them after each change, and whoever uses one reads
//! it again each time.
//!
//! A new one needs a line here and `.wired()` in the schema of `fm-config`, where its default, its
//! range and its texts are. A switch is 0 or 1, a choice is its place in the list of the schema.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// One number that the user can change.
#[derive(Debug)]
pub struct Tune {
    /// The key of the setting, such as `viewer.zoom_step`.
    pub key: &'static str,
    /// Of an `f64`.
    bits: AtomicU64,
}

impl Tune {
    const fn new(key: &'static str, usual: f64) -> Self {
        Self {
            key,
            bits: AtomicU64::new(usual.to_bits()),
        }
    }

    pub fn get(&self) -> f64 {
        f64::from_bits(self.bits.load(Ordering::Relaxed))
    }

    pub fn set(&self, value: f64) {
        self.bits.store(value.to_bits(), Ordering::Relaxed);
    }

    /// Of a switch.
    pub fn is_on(&self) -> bool {
        self.get() != 0.0
    }

    /// The place of a choice in its list.
    pub fn choice(&self) -> usize {
        self.get() as usize
    }

    /// Of a setting in seconds.
    pub fn seconds(&self) -> Duration {
        Duration::try_from_secs_f64(self.get()).unwrap_or_default()
    }

    /// Of a setting in milliseconds.
    pub fn millis(&self) -> Duration {
        Duration::try_from_secs_f64(self.get() / 1e3).unwrap_or_default()
    }

    /// Of a setting in megabytes. 0 has a meaning of its own.
    pub fn bytes(&self) -> u64 {
        (self.get() as u64) << 20
    }
}

macro_rules! tunes {
    ($($(#[$about:meta])* $name:ident = $key:literal, $usual:expr;)+) => {
        $($(#[$about])* pub static $name: Tune = Tune::new($key, $usual);)+

        /// For the shell, which writes them.
        pub static ALL: &[&Tune] = &[$(&$name),+];
    };
}

tunes! {
    /// In percent of the length.
    VIDEO_FRAME_AT = "browser.video_frame_at", 10.0;
    CELL_NAMES = "browser.names", 1.0;
    /// 0 for a double click, 1 for a single one.
    OPEN_WITH = "browser.open_with", 0.0;
    TYPE_TO_FIND = "input.type_to_find", 1.0;

    /// Films are drawn by the GPU and never come back to main memory, where the system can do that.
    FILMS_ON_GPU = "playback.films_on_gpu", 1.0;
    /// The same for HDR films.
    HDR_ON_GPU = "playback.hdr_on_gpu", 1.0;
    /// 1080p, 1440p, 2160p, and no limit. Only for frames through main memory.
    LARGEST_PICTURE = "playback.largest_picture", 0.0;
    SHORT_STEP = "playback.short_step", 5.0;
    LONG_STEP = "playback.long_step", 60.0;
    VOLUME_STEP = "playback.volume_step", 2.0;
    LARGEST_VOLUME = "playback.largest_volume", 130.0;
    HIDE_CONTROLS = "playback.hide_controls", 2.0;
    RESUME_SECONDS = "advanced.resume_seconds", 60.0;

    /// In percent.
    ZOOM_STEP = "viewer.zoom_step", 25.0;
    /// 0 for the pointer, 1 for the middle of the window.
    ZOOM_AT = "viewer.zoom_at", 0.0;
    /// 1 switches between 100% and the fit mode.
    CLICK = "viewer.click", 0.0;
    HOLD_TO_ZOOM = "viewer.hold_to_zoom", 1.0;
    WHEEL_ALWAYS_MOVES = "viewer.wheel_always_moves", 0.0;
    /// 11 is never.
    HIDE_POINTER = "viewer.hide_pointer", 2.0;
    NAME_ON_CHANGE = "viewer.name_on_change", 1.0;
    EDGE_PANELS = "viewer.edge_panels", 1.0;
    EDGE_DELAY = "viewer.edge_delay", 80.0;
    PIXEL_VALUES = "image.pixel_values", 1.0;
    /// Hex, RGB, HSL.
    COLOR_FORMAT = "image.color_format", 0.0;
    /// 1 when an animation runs for ever, whatever its file says.
    ANIMATION_LOOPS = "image.animation_loops", 0.0;

    HOLD = "input.hold_ms", 180.0;
    /// 0 is the time of the system.
    DOUBLE_CLICK = "input.double_click_ms", 0.0;
    REVERSE_WHEEL = "input.reverse_wheel", 0.0;
    REVERSE_ZOOM = "input.reverse_zoom", 0.0;
    SWIPE = "input.swipe", 1.0;
    PAN_SPEED = "input.pan_speed", 1200.0;

    /// Always, only with the mouse, never.
    MOVE_OPEN = "animation.open_close", 0.0;
    MOVE_ZOOM = "animation.zoom", 1.0;
    MOVE_PANELS = "animation.panels", 1.0;
    MOVE_SCROLL = "animation.scroll", 1.0;

    /// As the system writes them, or 2025-03-14.
    DATES = "general.dates", 1.0;
    /// The colour profile inside a picture.
    USE_PROFILES = "image.use_profiles", 1.0;
    EXACT_THUMBS = "browser.exact_thumbs", 0.0;
    /// Automatic, date, size, dimensions, nothing.
    SECOND_LINE = "browser.details", 0.0;
    EXTENSIONS = "browser.extensions", 1.0;
    /// Lengths and kinds of files beside the names.
    BADGES = "browser.badges", 1.0;
    FOLDER_COUNTS = "browser.folder_counts", 1.0;
    HOVER_CARD = "browser.hover_card", 1.0;
    /// Whole, square.
    CELL_SHAPE = "browser.cell", 0.0;

    /// Off, few, automatic, many.
    PRELOAD = "viewer.preload", 2.0;
    REMOTE_AHEAD = "remote.read_ahead_pictures", 2.0;
    /// Three with 0 for what fits the machine.
    MEMORY_MB = "performance.memory_mb", 0.0;
    GPU_MEMORY_MB = "performance.gpu_memory_mb", 0.0;
    THREADS = "performance.threads", 0.0;
    /// 0 for as many as the processor has threads.
    VIDEO_THUMBS = "performance.video_thumbs", 0.0;
    /// Megabytes count a million bytes here.
    PRELOAD_MB = "advanced.preload_mb", 200.0;
    FULL_MEGAPIXELS = "advanced.full_megapixels", 100.0;
    DECODE_SECONDS = "advanced.decode_seconds", 10.0;
    MODEL_MB = "advanced.model_mb", 1024.0;

    CONNECT_SECONDS = "remote.connect_seconds", 10.0;
    ANSWER_SECONDS = "remote.answer_seconds", 20.0;
    KNOWN_HOSTS = "remote.known_hosts", 1.0;
    SSH_AGENT = "remote.use_ssh_agent", 1.0;
    SSH_CONFIG = "remote.use_ssh_config", 1.0;
    FIND_SERVERS = "remote.find_servers", 1.0;
    WARN_PLAIN = "remote.warn_plain_http", 1.0;
    /// In minutes. 0 keeps a connection for as long as the program runs.
    IDLE = "remote.idle_disconnect_minutes", 5.0;
    ORIGINALS_MB = "cache.originals_limit_mb", 5120.0;
    KEEP_LISTINGS = "cache.keep_listings", 1.0;
    RECONNECT = "remote.reconnect", 1.0;
    SERVER_PREVIEWS = "remote.server_previews", 1.0;
    /// The preview in the file, that and small files, all files, nothing.
    THUMBS_WITHOUT_SERVER = "remote.thumbs_without_server", 1.0;
    THUMB_MB = "remote.thumb_mb", 8.0;

    /// In minutes. How long a film waits for a server that has gone.
    VIDEO_RETRY = "video.network_retry_minutes", 2.0;

    /// Z, Y.
    UP_STL = "model.up_stl", 0.0;
    /// Y, Z.
    UP_OTHER = "model.up_other", 0.0;
    /// 1 when a drag moves the camera and not the model.
    MODEL_DRAG = "model.drag", 0.0;
    /// In percent of the distance.
    WHEEL_STEP = "model.wheel_step", 10.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_read_in_the_unit_of_its_setting() {
        let tune = Tune::new("a.b", 80.0);
        assert_eq!(tune.millis(), Duration::from_millis(80));
        tune.set(2.5);
        assert_eq!(tune.seconds(), Duration::from_millis(2500));
        tune.set(0.0);
        assert!(!tune.is_on());
        tune.set(3.0);
        assert_eq!((tune.choice(), tune.bytes()), (3, 3 << 20));
    }
}
