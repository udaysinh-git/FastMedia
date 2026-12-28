//! The swapchain of a window and the log of its frames.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_gpu::{Acquired, GpuContext, SurfaceError, SurfaceOptions, WindowSurface, wgpu};
use winit::window::Window;

#[cfg(feature = "automation")]
use crate::redraw::Dirty;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The final frame: the picture, or what is shown when there is none.
    Picture,
    /// A frame with a stand-in, such as the thumbnail of the file. A better one follows.
    Preview,
    /// A frame with the canvas colour only.
    Canvas,
    /// No frame yet: the swapchain image is there, and input that has come in the meantime is read
    /// before it is drawn.
    Held,
    /// No frame, try again soon: the swapchain timed out.
    Busy,
    /// No frame, because the window is covered. Not every system reports the end of that, so the
    /// loop asks again now and then.
    Occluded,
    /// No frame, and none before something changes: there is no device or no area.
    NotReady,
    /// The surface is beyond repair. The device has to be opened again.
    Lost,
}

/// The swapchain of one window, with the image that waits to be drawn.
pub struct Screen {
    /// With the time it took to come. It stands first, because it has to go before the surface.
    pub held: Option<(wgpu::SurfaceTexture, Duration)>,
    pub surface: WindowSurface,
}

impl Screen {
    pub fn new(gpu: &GpuContext, window: Arc<Window>) -> Result<Self, SurfaceError> {
        crate::dialog::add(&window);
        let size = window.inner_size().into();
        let surface = WindowSurface::new(gpu, window, size, SurfaceOptions::default())?;
        Ok(Self {
            surface,
            held: None,
        })
    }

    /// `hidden` for the first frame of a window, before it appears.
    pub fn acquire(&mut self, gpu: &GpuContext, size: [u32; 2], hidden: bool) -> Acquired {
        let _step = crate::bench::start::step("acquire");
        self.surface.resize(gpu, size);
        if hidden {
            self.surface.acquire_hidden(gpu)
        } else {
            self.surface.acquire(gpu)
        }
    }

    /// Gives the image back. It has to happen before the swapchain can change its size.
    pub fn release(&mut self) {
        self.held = None;
    }
}

/// One presented frame.
#[derive(Clone, Copy, Debug)]
pub struct FrameTimes {
    /// For the image of the swapchain.
    pub waited: Duration,
    /// From the image to the present, on the CPU.
    pub work: Duration,
    pub presented: Instant,
    /// Arrival of the newest input that this frame shows.
    pub input: Option<Instant>,
    /// Another frame was due right after this one.
    pub moving: bool,
    pub resized: bool,
    /// What the frame was drawn for.
    #[cfg(feature = "automation")]
    pub cause: Dirty,
}

/// The last frames of a window. Answers how long a frame takes and how old the input in it is.
#[derive(Debug, Default)]
pub struct FrameLog(VecDeque<FrameTimes>);

impl FrameLog {
    const LEN: usize = 600;
    const MISS_WINDOW: Duration = Duration::from_secs(2);

    pub fn push(&mut self, frame: FrameTimes) {
        if self.0.len() == Self::LEN {
            self.0.pop_front();
        }
        self.0.push_back(frame);
    }

    /// Time between two presents of an animation. The first frame after a rest has none.
    fn intervals(&self) -> impl Iterator<Item = (Instant, Duration)> {
        let pairs = self.0.iter().zip(self.0.iter().skip(1));
        pairs
            .filter(|(a, _)| a.moving)
            .map(|(a, b)| (b.presented, b.presented - a.presented))
    }

    /// The last frames one by one, for a script that has failed.
    #[cfg(feature = "automation")]
    pub fn last(&self, count: usize) -> String {
        let now = Instant::now();
        let ms = |time: Duration| time.as_secs_f64() * 1000.0;
        let frames = self.0.iter().skip(self.0.len().saturating_sub(count));
        let lines = frames.map(|frame| {
            let input = frame.input.map_or_else(String::new, |input| {
                format!(", input {:.0} ms before", ms(frame.presented - input))
            });
            format!(
                "{:>8.0} ms ago, wait {:.0}, work {:.0}, {}{input}\n",
                ms(now - frame.presented),
                ms(frame.waited),
                ms(frame.work),
                frame.cause,
            )
        });
        lines.collect()
    }

    /// More than one frame in ten of the last two seconds came at least half a refresh late.
    pub fn misses_frames(&self, refresh: Duration) -> bool {
        let Some(last) = self.0.back() else {
            return false;
        };
        let recent = |at: Instant| last.presented - at < Self::MISS_WINDOW;
        let (mut frames, mut late) = (0, 0);
        for (_, interval) in self.intervals().filter(|(at, _)| recent(*at)) {
            frames += 1;
            late += usize::from(interval > refresh.mul_f32(1.5));
        }
        frames >= 60 && late * 10 > frames
    }
}

impl fmt::Display for FrameLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut line = |name: &str, mut times: Vec<Duration>| {
            if times.is_empty() {
                return Ok(());
            }
            times.sort_unstable();
            let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1000.0;
            writeln!(
                f,
                "{name:<14} {:>4} frames, ms at 50%: {:.2}, 95%: {:.2}, 100%: {:.2}",
                times.len(),
                at(50),
                at(95),
                at(100),
            )
        };
        let resized = || self.0.iter().filter(|frame| frame.resized);
        line("interval", self.intervals().map(|(_, time)| time).collect())?;
        line("wait", self.0.iter().map(|frame| frame.waited).collect())?;
        line("work", self.0.iter().map(|frame| frame.work).collect())?;
        let ages = self.0.iter();
        let ages = ages.filter_map(|frame| Some(frame.presented - frame.input?));
        line("input age", ages.collect())?;
        line(
            "resize, wait",
            resized().map(|frame| frame.waited).collect(),
        )?;
        line("resize, work", resized().map(|frame| frame.work).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: Duration = Duration::from_millis(10);

    fn log(intervals: impl IntoIterator<Item = u64>, moving: bool) -> FrameLog {
        let mut log = FrameLog::default();
        let mut now = Instant::now();
        for interval in intervals {
            now += Duration::from_millis(interval);
            log.push(FrameTimes {
                waited: Duration::ZERO,
                work: Duration::from_millis(1),
                presented: now,
                input: None,
                moving,
                resized: false,
                #[cfg(feature = "automation")]
                cause: Dirty::MEDIA,
            });
        }
        log
    }

    #[test]
    fn late_frames_count_only_while_something_moves() {
        let every = |late: usize| (0..200).map(move |i| if i % late == 0 { 20 } else { 10 });
        assert!(log(every(5), true).misses_frames(REFRESH));
        assert!(!log(every(5), false).misses_frames(REFRESH));
        assert!(!log(every(50), true).misses_frames(REFRESH));
        assert!(!log([20; 10], true).misses_frames(REFRESH));
        assert!(!FrameLog::default().misses_frames(REFRESH));
    }

    #[test]
    fn the_log_keeps_the_last_frames_and_prints_them() {
        let log = log([10; 700], true);
        assert_eq!(log.0.len(), FrameLog::LEN);
        let text = log.to_string();
        assert!(
            text.contains("interval        599 frames, ms at 50%: 10.00"),
            "{text}"
        );
        assert!(!text.contains("resize"), "{text}");
    }
}
