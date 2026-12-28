//! Finds black bars that are part of a film. The filter `cropdetect` of FFmpeg looks at the frames,
//! and [`BarFinder`] decides what its answers are worth.

/// Property of mpv with the answer of the filter with the name `bars`.
pub const BARS_FOUND: &str = "vf-metadata/bars";
/// Less is no bar but an unclean edge.
const LEAST: f32 = 0.02;
/// A dark scene hides more than any real shape does.
const MOST: f32 = 0.5;
/// Bars lie on both sides and are equally wide, but for this much.
const UNEVEN: f32 = 0.03;

/// The filter for mpv. With `resets` it forgets the brightest frames after half a second, for films
/// that change their shape.
pub fn bars_filter(resets: bool) -> String {
    let reset = if resets { 12 } else { 0 };
    format!("@bars:lavfi=[cropdetect=limit=0.094:round=2:reset={reset}:skip=0]")
}

/// What is left of the stored picture without its bars, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kept {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Kept {
    pub const ALL: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
}

/// Left, top, right and lower edge in pixels.
type Edges = [i64; 4];

/// Collects the answers of the filter.
#[derive(Clone, Debug, Default)]
pub struct BarFinder {
    seen: Vec<Edges>,
}

impl BarFinder {
    /// `answer` is the text of [`BARS_FOUND`], and `size` the one of the stored picture. Returns
    /// what to keep once `count` answers say the same or, taken together, leave no doubt. A black
    /// frame gives no answer.
    pub fn look(&mut self, answer: &str, size: [u32; 2], count: usize) -> Option<Kept> {
        self.seen.push(edges(answer, size)?);
        let extra = self.seen.len().saturating_sub(count);
        self.seen.drain(..extra);
        let all = self.seen.iter().copied().reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })?;
        let kept = kept(all, size);
        // A picture that has grown shows at once.
        (self.seen.len() >= count || kept == Kept::ALL).then_some(kept)
    }
}

/// `{"lavfi.cropdetect.w":"1920",...}`, or one line for each value.
fn number(answer: &str, name: &str) -> Option<i64> {
    let key = format!("lavfi.cropdetect.{name}");
    let rest = answer.split(&key).skip(1);
    let mut rest = rest.filter(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()));
    let rest = rest.next()?.trim_start_matches(['"', ':', ' ']);
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '-');
    rest[..end.unwrap_or(rest.len())].parse().ok()
}

fn edges(answer: &str, [width, height]: [u32; 2]) -> Option<Edges> {
    let [x, y, w, h] = ["x", "y", "w", "h"].map(|name| number(answer, name));
    let (x, y, w, h) = (x?, y?, w?, h?);
    let is_inside = x >= 0 && y >= 0 && x + w <= width.into() && y + h <= height.into();
    (is_inside && w > 0 && h > 0).then_some([x, y, x + w, y + h])
}

fn kept([left, top, right, bottom]: Edges, [width, height]: [u32; 2]) -> Kept {
    let side = |start: i64, end: i64, length: u32| {
        let length = length as f32;
        let (before, after) = (start as f32 / length, 1.0 - end as f32 / length);
        let is_bar =
            before + after >= LEAST && before + after <= MOST && (before - after).abs() <= UNEVEN;
        if is_bar {
            (before, end as f32 / length - before)
        } else {
            (0.0, 1.0)
        }
    };
    let (x, width) = side(left, right, width);
    let (y, height) = side(top, bottom, height);
    Kept {
        x,
        y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [u32; 2] = [1920, 1080];

    fn answer(x: i64, y: i64, w: i64, h: i64) -> String {
        format!(
            "{{\"lavfi.cropdetect.x1\":\"7\",\"lavfi.cropdetect.w\":\"{w}\",\
             \"lavfi.cropdetect.h\":\"{h}\",\"lavfi.cropdetect.x\":\"{x}\",\
             \"lavfi.cropdetect.y\":\"{y}\"}}"
        )
    }

    #[test]
    fn a_wide_film_loses_its_bars() {
        let wide = answer(0, 140, 1920, 800);
        let mut finder = BarFinder::default();
        assert_eq!(finder.look(&wide, SIZE, 2), None);
        let kept = finder.look(&wide, SIZE, 2).unwrap();
        assert_eq!((kept.x, kept.width), (0.0, 1.0));
        assert!((kept.y - 140.0 / 1080.0).abs() < 1e-4);
        assert!((kept.height - 800.0 / 1080.0).abs() < 1e-4);
        // The film fills the frame from now on.
        let full = answer(0, 0, 1920, 1080);
        assert_eq!(finder.look(&full, SIZE, 2), Some(Kept::ALL));
        let lines = "lavfi.cropdetect.w: 1920\nlavfi.cropdetect.h: 800\n";
        assert_eq!(number(lines, "h"), Some(800));
    }

    #[test]
    fn a_dark_scene_has_no_bars() {
        let mut finder = BarFinder::default();
        assert_eq!(finder.look("", SIZE, 1), None);
        let mut look = |x, y, w, h| {
            let mut finder = BarFinder::default();
            finder.look(&answer(x, y, w, h), SIZE, 1)
        };
        assert_eq!(look(0, 0, -1904, -1064), None);
        assert_eq!(look(800, 500, 100, 80), Some(Kept::ALL));
        assert_eq!(look(0, 0, 1920, 800), Some(Kept::ALL));
        assert_eq!(look(0, 2, 1920, 1076), Some(Kept::ALL));
    }
}
