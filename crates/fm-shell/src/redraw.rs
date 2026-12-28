use std::fmt;
use std::time::Instant;

bitflags::bitflags! {
    /// What changed since the last frame. No frame is requested while this is empty.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Dirty: u32 {
        const BROWSER = 1;
        const CHROME = 2;
        const MEDIA = 4;
        const GEOMETRY = 8;
        const FLIGHT = 16;
        const DISPLAY = 32;
        /// Everything that needs a pass of egui. A video frame or a flight does not.
        const UI = Self::BROWSER.bits()
            | Self::CHROME.bits()
            | Self::GEOMETRY.bits()
            | Self::DISPLAY.bits();
    }
}

impl fmt::Display for Dirty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        bitflags::parser::to_writer(self, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    /// The window appears now, with or without a picture.
    Show,
    /// Ask a busy swapchain again.
    Retry,
    /// egui wants a pass, for a tooltip or a caret.
    Ui,
    /// The next picture of an animation.
    Media,
    /// The input router waits for a hold.
    Input,
    /// Free the textures of layers that nobody sees.
    Release,
    /// The end of the frames after a flight.
    Linger,
    /// The viewer hides something, or stops to wait.
    Viewer,
    /// The next step of a script.
    Script,
}

/// The deadlines a window sleeps towards, one per kind.
#[derive(Debug, Default)]
pub struct Timers([Option<Instant>; Timer::Script as usize + 1]);

impl Timers {
    pub fn set(&mut self, timer: Timer, at: Instant) {
        self.0[timer as usize] = Some(at);
    }

    pub fn clear(&mut self, timer: Timer) {
        self.0[timer as usize] = None;
    }

    pub fn is_set(&self, timer: Timer) -> bool {
        self.0[timer as usize].is_some()
    }

    /// Removes the timer and returns true if its time has come.
    pub fn take_due(&mut self, timer: Timer, now: Instant) -> bool {
        self.0[timer as usize].take_if(|at| *at <= now).is_some()
    }

    pub fn put(&mut self, timer: Timer, at: Option<Instant>) {
        self.0[timer as usize] = at;
    }

    pub fn next(&self) -> Option<Instant> {
        self.0.iter().flatten().min().copied()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_video_frame_and_a_flight_need_no_pass_of_egui() {
        assert!(!(Dirty::MEDIA | Dirty::FLIGHT).intersects(Dirty::UI));
        assert_eq!(Dirty::MEDIA | Dirty::FLIGHT | Dirty::UI, Dirty::all());
    }

    #[test]
    fn the_nearest_deadline_wins() {
        let now = Instant::now();
        let later = now + Duration::from_millis(100);
        let mut timers = Timers::default();
        assert_eq!(timers.next(), None);
        timers.set(Timer::Show, later);
        timers.set(Timer::Retry, now);
        assert_eq!(timers.next(), Some(now));
        assert!(timers.take_due(Timer::Retry, now));
        assert!(!timers.take_due(Timer::Retry, now));
        assert!(!timers.take_due(Timer::Show, now));
        assert_eq!(timers.next(), Some(later));
        timers.clear(Timer::Show);
        assert_eq!(timers.next(), None);
    }
}
