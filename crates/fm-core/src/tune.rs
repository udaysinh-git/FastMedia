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
