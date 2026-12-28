use std::fmt::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The fixed points of a start. Several threads work side by side, so the order can differ.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum Mark {
    /// The system has made the process.
    T0,
    /// The program is loaded and `main` runs.
    Main,
    /// The settings that count from the first moment on are read.
    SettingsRead,
    /// No other process has taken the files.
    Claimed,
    FileRead,
    PreviewReady,
    FitReady,
    /// The event loop can run.
    LoopReady,
    /// The first window exists, still hidden.
    WindowReady,
    /// The libraries of the graphics system are loaded.
    DriversLoaded,
    AdaptersFound,
    DeviceReady,
    /// The pipeline of the first frame is compiled.
    PipelineReady,
    /// The window has a swapchain.
    SurfaceReady,
    /// The picture or its preview is on its way to the screen. Without a file, the empty window.
    FirstPresent,
    /// The same for the final picture.
    SharpPresent,
    /// The window is visible.
    Shown,
    /// All files of the user are read.
    ConfigReady,
    /// The pipelines and fonts of the interface are there.
    LayersReady,
    /// The first folder is listed.
    Listed,
    /// The first frame with the interface.
    InterfacePresent,
    /// The first frame with cells. Only a measurement sets this one and the next.
    GridPresent,
    /// Every cell on screen has its thumbnail.
    ThumbsPresent,
    /// The GPU has drawn the first picture. Without a real one that takes long after the present. A
    /// measurement sets this one and the next.
    FirstDrawn,
    ThumbsDrawn,
}

impl Mark {
    pub const ALL: [Mark; 25] = [
        Mark::T0,
        Mark::Main,
        Mark::SettingsRead,
        Mark::Claimed,
        Mark::FileRead,
        Mark::PreviewReady,
        Mark::FitReady,
        Mark::LoopReady,
        Mark::WindowReady,
        Mark::DriversLoaded,
        Mark::AdaptersFound,
        Mark::DeviceReady,
        Mark::PipelineReady,
        Mark::SurfaceReady,
        Mark::FirstPresent,
        Mark::SharpPresent,
        Mark::Shown,
        Mark::ConfigReady,
        Mark::LayersReady,
        Mark::Listed,
        Mark::InterfacePresent,
        Mark::GridPresent,
        Mark::ThumbsPresent,
        Mark::FirstDrawn,
        Mark::ThumbsDrawn,
    ];

    /// The name in the timing file.
    pub const fn name(self) -> &'static str {
        match self {
            Mark::T0 => "t0",
            Mark::Main => "main",
            Mark::SettingsRead => "settings_read",
            Mark::Claimed => "claimed",
            Mark::FileRead => "file_read",
            Mark::PreviewReady => "preview_ready",
            Mark::FitReady => "fit_ready",
            Mark::LoopReady => "loop_ready",
            Mark::WindowReady => "window_ready",
            Mark::DriversLoaded => "drivers_loaded",
            Mark::AdaptersFound => "adapters_found",
            Mark::DeviceReady => "device_ready",
            Mark::PipelineReady => "pipeline_ready",
            Mark::SurfaceReady => "surface_ready",
            Mark::FirstPresent => "first_present",
            Mark::SharpPresent => "sharp_present",
            Mark::Shown => "shown",
            Mark::ConfigReady => "config_ready",
            Mark::LayersReady => "layers_ready",
            Mark::Listed => "listed",
            Mark::InterfacePresent => "interface_present",
            Mark::GridPresent => "grid_present",
            Mark::ThumbsPresent => "thumbs_present",
            Mark::FirstDrawn => "first_drawn",
            Mark::ThumbsDrawn => "thumbs_drawn",
        }
    }
}

/// Times of the start marks. Any thread may set one, only the first call for a mark counts.
#[derive(Debug)]
pub struct Timeline {
    t0: Instant,
    // Nanoseconds after `t0` plus one, so that zero can mean unset.
    marks: [AtomicU64; Mark::ALL.len()],
    is_measured: AtomicBool,
    notes: Mutex<Vec<(Duration, String)>>,
}

impl Timeline {
    /// Sets `Mark::T0` to `t0`.
    pub fn new(t0: Instant) -> Self {
        let marks = [const { AtomicU64::new(0) }; Mark::ALL.len()];
        marks[Mark::T0 as usize].store(1, Ordering::Relaxed);
        Self {
            t0,
            marks,
            is_measured: AtomicBool::new(false),
            notes: Mutex::default(),
        }
    }

    /// The timeline of this process. Without a call of [`Timeline::begin`] it starts now.
    pub fn global() -> &'static Timeline {
        Self::begin(Duration::ZERO)
    }

    /// The same, for the first line of `main`: the process is `age` old. Later calls change nothing.
    pub fn begin(age: Duration) -> &'static Timeline {
        static GLOBAL: OnceLock<Timeline> = OnceLock::new();
        GLOBAL.get_or_init(|| {
            let now = Instant::now();
            Timeline::new(now.checked_sub(age).unwrap_or(now))
        })
    }

    pub fn mark(&self, mark: Mark) {
        let nanos = u64::try_from(self.t0.elapsed().as_nanos()).unwrap_or(u64::MAX - 1);
        // A failed exchange means that the mark was set before.
        let _ = self.marks[mark as usize].compare_exchange(
            0,
            nanos + 1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    /// Time since `t0`.
    pub fn elapsed(&self) -> Duration {
        self.t0.elapsed()
    }

    /// Time since `t0`, or `None` while the mark is not set.
    pub fn get(&self, mark: Mark) -> Option<Duration> {
        let nanos = self.marks[mark as usize].load(Ordering::Relaxed);
        nanos.checked_sub(1).map(Duration::from_nanos)
    }

    /// From now on notes are kept.
    pub fn measure(&self) {
        self.is_measured.store(true, Ordering::Relaxed);
    }

    pub fn is_measured(&self) -> bool {
        self.is_measured.load(Ordering::Relaxed)
    }

    /// Something that a mark has no name for, begun `ago`. Does nothing outside a measurement.
    pub fn note(&self, ago: Duration, text: impl FnOnce() -> String) {
        if self.is_measured() {
            let at = self.elapsed().saturating_sub(ago);
            let note = (at, text());
            let mut notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
            notes.push(note);
        }
    }

    /// One line for each note, with its milliseconds since `t0`, in the order of the time.
    pub fn notes(&self) -> String {
        let notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        let mut notes = notes.clone();
        notes.sort();
        let lines = notes.iter();
        lines
            .map(|(at, text)| format!("{:.0} {text}\n", at.as_secs_f64() * 1000.0))
            .collect()
    }

    /// One JSON object with milliseconds since `t0` per mark, `null` for marks not set.
    pub fn to_json(&self) -> String {
        let mut json = String::from("{");
        for (index, mark) in Mark::ALL.into_iter().enumerate() {
            let comma = if index == 0 { "" } else { ", " };
            let _ = write!(json, "{comma}\"{}\": ", mark.name());
            let _ = match self.get(mark) {
                Some(time) => write!(json, "{:.3}", time.as_secs_f64() * 1000.0),
                None => write!(json, "null"),
            };
        }
        json.push('}');
        json
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_mark_counts() {
        let timeline = Timeline::new(Instant::now() - Duration::from_millis(5));
        assert_eq!(timeline.get(Mark::T0), Some(Duration::ZERO));
        assert_eq!(timeline.get(Mark::FileRead), None);
        timeline.mark(Mark::FileRead);
        let first = timeline.get(Mark::FileRead).unwrap();
        assert!(first >= Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(2));
        timeline.mark(Mark::FileRead);
        assert_eq!(timeline.get(Mark::FileRead), Some(first));
    }

    #[test]
    fn notes_are_kept_only_for_a_measurement() {
        let timeline = Timeline::new(Instant::now() - Duration::from_secs(1));
        timeline.note(Duration::ZERO, || "early".into());
        assert_eq!(timeline.notes(), "");
        timeline.measure();
        timeline.note(Duration::ZERO, || "second".into());
        timeline.note(Duration::from_millis(500), || "first".into());
        let notes = timeline.notes();
        let names: Vec<_> = notes.split_whitespace().skip(1).step_by(2).collect();
        assert_eq!(names, ["first", "second"], "{notes}");
    }

    #[test]
    fn json_names_all_marks() {
        let json = Timeline::new(Instant::now()).to_json();
        assert!(
            json.starts_with(r#"{"t0": 0.000, "main": null, "#),
            "{json}"
        );
        for mark in Mark::ALL {
            let name = format!("\"{}\": ", mark.name());
            assert_eq!(json.matches(&name).count(), 1, "{name}");
        }
    }
}
