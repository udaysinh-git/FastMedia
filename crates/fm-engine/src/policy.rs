//! Which work comes first and how far ahead it goes. Tables of 01 sections 4.6 and 5.1.

use fm_core::tune;
use std::time::Duration;

use fm_core::{DemandMode, Direction, Nav, Size};

/// After this time without a new focus a fast run counts as over.
pub const SETTLE: Duration = Duration::from_millis(80);
/// After this time without a new focus the picture on screen is decoded at full size.
pub const REST: Duration = Duration::from_millis(250);
/// The rate of the last moves says nothing any more after this time.
const STALE_RATE: Duration = Duration::from_millis(500);

/// Full pictures are decoded ahead of a request only on machines with this much memory.
pub const REST_MEMORY: u64 = 8_000_000_000;
/// Larger pictures wait for a request, since they will be shown in tiles.
pub fn rest_pixels() -> u64 {
    tune::FULL_MEGAPIXELS.get() as u64 * 1_000_000
}
/// Larger files are never read ahead.
pub fn prefetch_input() -> u64 {
    tune::PRELOAD_MB.get() as u64 * 1_000_000
}

/// Larger files get no thumbnail.
pub const THUMB_INPUT: u64 = 200_000_000;

/// How fast the user moves through the set.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Pace {
    /// At rest or stepping.
    Steps,
    Moving,
    /// The key is held. Only previews and thumbnails are worth the work.
    Run,
}

/// The pace `since` the last new focus, and when it changes by itself.
pub fn pace(nav: &Nav, since: Duration) -> (Pace, Option<Duration>) {
    let until = |end: Duration| (since < end).then_some(end);
    if nav.held {
        (Pace::Run, None)
    } else if nav.items_per_second > 8.0 && since < SETTLE {
        (Pace::Run, Some(SETTLE))
    } else if (2.0..=8.0).contains(&nav.items_per_second) && since < STALE_RATE {
        (Pace::Moving, until(STALE_RATE))
    } else {
        (Pace::Steps, None)
    }
}

/// Neighbours to keep ready in the direction of travel and against it.
pub fn reach(pace: Pace, mode: DemandMode, remote: bool) -> (u32, u32) {
    const OFF: usize = 0;
    const FEW: usize = 1;
    const MANY: usize = 3;
    let chosen = tune::PRELOAD.choice();
    if chosen == OFF {
        return (0, 0);
    }
    let (ahead, behind) = match (pace, mode) {
        (Pace::Run, _) => return (8, 0),
        _ if remote => {
            let ahead = tune::REMOTE_AHEAD.get() as u32;
            return (ahead, ahead.div_ceil(2));
        }
        // The selected item of a grid is rarely the way to the next one.
        (_, DemandMode::Browser) => (1, 1),
        (Pace::Moving, _) => (4, 1),
        (Pace::Steps, _) => (3, 2),
    };
    match chosen {
        FEW => (1, 1),
        MANY => (2 * ahead, 2 * behind),
        _ => (ahead, behind),
    }
}

/// Rank of each kind of work, 0 first. The gaps belong to thumbnails and metadata.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Lanes {
    pub preview: u8,
    pub fit: u8,
    pub full: u8,
    pub ahead: u8,
    pub behind: u8,
}

pub fn lanes(mode: DemandMode) -> Lanes {
    match mode {
        DemandMode::Browser => Lanes {
            preview: 0,
            fit: 2,
            full: 2,
            ahead: 5,
            behind: 5,
        },
        _ => Lanes {
            preview: 0,
            fit: 1,
            full: 2,
            ahead: 3,
            behind: 4,
        },
    }
}

/// Display positions around `at`, nearest first and the direction of travel before the other. The
/// second value is the distance, the third says whether the position lies ahead.
pub fn neighbours(
    at: usize,
    len: usize,
    wraps: bool,
    direction: Direction,
    (ahead, behind): (u32, u32),
) -> impl Iterator<Item = (usize, u32, bool)> {
    let step = move |distance: u32, forward: bool| {
        let distance = distance as usize;
        if distance >= len {
            None
        } else if forward {
            let position = at + distance;
            (position < len || wraps).then(|| position % len)
        } else if at >= distance {
            Some(at - distance)
        } else {
            wraps.then(|| at + len - distance)
        }
    };
    let forward = direction == Direction::Forward;
    (1..=ahead.max(behind)).flat_map(move |distance| {
        let next = (distance <= ahead)
            .then(|| step(distance, forward))
            .flatten();
        let back = (distance <= behind)
            .then(|| step(distance, !forward))
            .flatten();
        let next = next.map(|position| (position, distance, true));
        let back = back.map(|position| (position, distance, false));
        next.into_iter().chain(back)
    })
}

/// The size of a picture of `full` pixels inside `canvas`. Never larger than the picture.
pub fn fitted(full: Size, canvas: Size) -> Size {
    if full.is_empty() || (full.width <= canvas.width && full.height <= canvas.height) {
        return full;
    }
    let [fw, fh] = [u64::from(full.width), u64::from(full.height)];
    let [cw, ch] = [u64::from(canvas.width), u64::from(canvas.height)];
    let side = |value: u64| u32::try_from(value.max(1)).unwrap_or(u32::MAX);
    if fw * ch <= fh * cw {
        Size::new(side((fw * ch).div_ceil(fh)), side(ch))
    } else {
        Size::new(side(cw), side((fh * cw).div_ceil(fw)))
    }
}

/// Whether a picture of `have` pixels shows no less than one of `want`. One pixel is rounding.
pub fn covers(have: Size, want: Size) -> bool {
    have.width.saturating_add(1) >= want.width && have.height.saturating_add(1) >= want.height
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav(items_per_second: f32, held: bool) -> Nav {
        Nav {
            items_per_second,
            held,
            ..Nav::default()
        }
    }

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_settings_say_how_much_is_ready_in_advance() {
        let steps = || reach(Pace::Steps, DemandMode::Viewer, false);
        let remote = || reach(Pace::Steps, DemandMode::Viewer, true);
        assert_eq!((steps(), remote()), ((3, 2), (2, 1)));
        tune::PRELOAD.set(3.0);
        tune::REMOTE_AHEAD.set(5.0);
        assert_eq!((steps(), remote()), ((6, 4), (5, 3)));
        tune::PRELOAD.set(0.0);
        assert_eq!((steps(), remote()), ((0, 0), (0, 0)));
    }

    #[test]
    fn a_run_ends_by_itself_only_without_a_key() {
        assert_eq!(pace(&nav(0.0, false), MS), (Pace::Steps, None));
        assert_eq!(pace(&nav(12.0, true), 900 * MS), (Pace::Run, None));
        assert_eq!(pace(&nav(12.0, false), 79 * MS), (Pace::Run, Some(SETTLE)));
        assert_eq!(pace(&nav(12.0, false), 80 * MS), (Pace::Steps, None));
        let (moving, change) = pace(&nav(4.0, false), 100 * MS);
        assert_eq!((moving, change), (Pace::Moving, Some(STALE_RATE)));
        assert_eq!(pace(&nav(4.0, false), 500 * MS), (Pace::Steps, None));
    }

    fn positions(
        at: usize,
        len: usize,
        wraps: bool,
        direction: Direction,
        reach: (u32, u32),
    ) -> Vec<usize> {
        neighbours(at, len, wraps, direction, reach)
            .map(|(position, ..)| position)
            .collect()
    }

    #[test]
    fn neighbours_follow_the_direction_and_the_ends() {
        use Direction::{Backward, Forward};
        assert_eq!(positions(5, 20, true, Forward, (3, 2)), [6, 4, 7, 3, 8]);
        assert_eq!(positions(5, 20, true, Backward, (3, 2)), [4, 6, 3, 7, 2]);
        assert_eq!(positions(19, 20, true, Forward, (2, 1)), [0, 18, 1]);
        assert_eq!(positions(19, 20, false, Forward, (2, 1)), [18]);
        assert_eq!(positions(0, 20, true, Forward, (1, 2)), [1, 19, 18]);
        assert_eq!(positions(0, 1, true, Forward, (3, 2)), [0_usize; 0]);
        assert_eq!(positions(0, 0, true, Forward, (3, 2)), [0_usize; 0]);
    }

    #[test]
    fn fitting_keeps_the_shape() {
        let canvas = Size::new(1500, 960);
        assert_eq!(fitted(Size::new(6000, 4000), canvas), Size::new(1440, 960));
        assert_eq!(fitted(Size::new(4000, 6000), canvas), Size::new(640, 960));
        assert_eq!(fitted(Size::new(20000, 10), canvas), Size::new(1500, 1));
        assert_eq!(fitted(Size::new(300, 200), canvas), Size::new(300, 200));
        assert!(covers(Size::new(1499, 960), Size::new(1500, 960)));
        assert!(!covers(Size::new(1498, 960), Size::new(1500, 960)));
    }
}
