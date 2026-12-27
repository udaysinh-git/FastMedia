use std::fmt::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The fixed points of a start, in the order of the budget.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum Mark {
    T0,
    FileRead,
    PreviewReady,
    FitReady,
    DeviceReady,
    FirstPresent,
}

impl Mark {
    pub const ALL: [Mark; 6] = [
        Mark::T0,
        Mark::FileRead,
        Mark::PreviewReady,
        Mark::FitReady,
        Mark::DeviceReady,
        Mark::FirstPresent,
    ];

    /// The name in the timing file.
    pub const fn name(self) -> &'static str {
        match self {
            Mark::T0 => "t0",
            Mark::FileRead => "file_read",
            Mark::PreviewReady => "preview_ready",
            Mark::FitReady => "fit_ready",
            Mark::DeviceReady => "device_ready",
            Mark::FirstPresent => "first_present",
        }
    }
}

/// Times of the start marks. Any thread may set one, only the first call for a mark counts.
#[derive(Debug)]
pub struct Timeline {
    t0: Instant,
    // Nanoseconds after `t0` plus one, so that zero can mean unset.
    marks: [AtomicU64; Mark::ALL.len()],
}

impl Timeline {
    /// Sets `Mark::T0` to `t0`.
    pub fn new(t0: Instant) -> Self {
        let marks = [const { AtomicU64::new(0) }; Mark::ALL.len()];
        marks[Mark::T0 as usize].store(1, Ordering::Relaxed);
        Self { t0, marks }
    }

    /// The timeline of this process. The first call sets `t0`, so make it early in `main`.
    pub fn global() -> &'static Timeline {
        static GLOBAL: OnceLock<Timeline> = OnceLock::new();
        GLOBAL.get_or_init(|| Timeline::new(Instant::now()))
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

    /// Time since `t0`, or `None` while the mark is not set.
    pub fn get(&self, mark: Mark) -> Option<Duration> {
        let nanos = self.marks[mark as usize].load(Ordering::Relaxed);
        nanos.checked_sub(1).map(Duration::from_nanos)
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
    fn json_names_all_marks() {
        let timeline = Timeline::new(Instant::now());
        assert_eq!(
            timeline.to_json(),
            r#"{"t0": 0.000, "file_read": null, "preview_ready": null, "fit_ready": null, "device_ready": null, "first_present": null}"#
        );
    }
}
