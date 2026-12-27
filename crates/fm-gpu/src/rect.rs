/// A rectangle with the origin at the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    /// The whole picture, for [`PictureDraw::src`](crate::PictureDraw::src).
    pub const UNIT: Self = Self::new(0.0, 0.0, 1.0, 1.0);

    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Centres a picture of `size` pixels in this rectangle. It shrinks to fit and is never
    /// enlarged. The result lies on whole pixels, so a picture at 100% is drawn texel by texel.
    pub fn fit(self, size: [u32; 2]) -> Self {
        let [width, height] = size.map(|v| v.max(1) as f32);
        let scale = (self.width / width)
            .min(self.height / height)
            .clamp(0.0, 1.0);
        let width = (width * scale).round().max(1.0);
        let height = (height * scale).round().max(1.0);
        Self {
            x: (self.x + (self.width - width) / 2.0).floor(),
            y: (self.y + (self.height - height) / 2.0).floor(),
            width,
            height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_shrinks_and_keeps_its_ratio() {
        let area = Rect::new(0.0, 40.0, 1000.0, 600.0);
        assert_eq!(area.fit([4000, 3000]), Rect::new(100.0, 40.0, 800.0, 600.0));
    }

    #[test]
    fn a_small_picture_keeps_its_size_on_whole_pixels() {
        let area = Rect::new(0.0, 0.0, 101.0, 100.0);
        assert_eq!(area.fit([10, 20]), Rect::new(45.0, 40.0, 10.0, 20.0));
    }

    #[test]
    fn an_empty_area_gives_a_valid_rectangle() {
        let fitted = Rect::new(0.0, 0.0, 0.0, 0.0).fit([10, 10]);
        assert_eq!((fitted.width, fitted.height), (1.0, 1.0));
    }
}
