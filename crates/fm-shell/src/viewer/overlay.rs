//! What lies over the picture: the text at the lower left in full screen, and the values of single
//! pixels.

use egui::{Align2, Color32, Context, Id, LayerId, Order, Stroke, StrokeKind, pos2, vec2};
use fm_canvas::{DVec2, ViewTransform};
use fm_core::{PixelBuf, PixelFormat, Size, tune};
use fm_engine::ItemView;
use fm_gpu::Rect;
use fm_ui::t;
use fm_ui::theme::{TextStyle, space};
use fm_ui::widgets::text_plate;

use super::{Facts, HEX_FROM, Status, moves};
use crate::info;
use crate::screen::ScreenCx;

/// More labels than any window shows at the lowest zoom that has them.
const MOST_PIXELS: usize = 20_000;
/// Around a window that files are held over, in points.
const DROP_LINE: f32 = 3.0;

pub fn status(ctx: &Context, cx: &ScreenCx<'_>, facts: &Facts, region: Rect) {
    let viewer = &cx.window.viewer;
    let status = match viewer.options.status {
        Status::Off if viewer.look.named => Status::Name,
        status => status,
    };
    let end = viewer.moves.end().map(|end| match end {
        moves::End::First => t!("view-first-item"),
        moves::End::Last => t!("view-last-item"),
    });
    let mut parts = Vec::new();
    if status != Status::Off || end.is_some() {
        parts.push(facts.name.clone());
        parts.extend(facts.page.clone());
        parts.extend(end.or_else(|| facts.counter.clone()));
    }
    if status == Status::Full {
        parts.extend(facts.stats.iter().cloned());
        parts.extend(facts.dimensions());
        parts.extend(facts.percent());
        parts.extend(facts.bytes.map(fm_ui::text::file_size));
        parts.extend(info::status(cx.window, cx.engine));
    }
    parts.retain(|part| !part.is_empty());
    if parts.is_empty() {
        return;
    }
    egui::Area::new(Id::unique("viewer status"))
        .order(Order::Middle)
        .anchor(
            Align2::LEFT_BOTTOM,
            vec2(region.x / cx.scale + space::S12, -space::S12),
        )
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            // The area remembers its width, and the next text may be longer.
            ui.set_max_width(region.width / cx.scale - space::S24);
            text_plate(ui, &parts.join("    "));
        });
}

/// Files are held over the window, which takes them.
pub fn drop_hint(ctx: &Context, cx: &ScreenCx<'_>) {
    if !cx.window.drop_waits {
        return;
    }
    let id = Id::unique("drop hint");
    let layer = LayerId::new(Order::Tooltip, id);
    let line = Stroke::new(DROP_LINE, cx.theme.color.accent);
    let area = ctx.content_rect();
    ctx.layer_painter(layer)
        .rect_stroke(area, 0.0, line, StrokeKind::Inside);
    egui::Area::new(id.with("text"))
        .order(Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| text_plate(ui, &t!("window-drop")));
}

/// Hex values inside the pixels of a picture that is enlarged far enough.
pub fn pixels(ctx: &Context, cx: &ScreenCx<'_>, item: &ItemView, region: Rect) {
    let viewer = &cx.window.viewer;
    if !viewer.has_picture() {
        return;
    }
    let stage = viewer.stage.borrow();
    let (view, size) = (stage.camera.view(), stage.camera.picture());
    let Some(pixels) = &item.pixels else { return };
    let pixels = &*pixels.base;
    if view.zoom < HEX_FROM
        || !tune::PIXEL_VALUES.is_on()
        || view.straighten != 0.0
        || view.orient.apply(pixels.size()) != size
        || size.is_empty()
    {
        return;
    }
    let corner = |x: f32, y: f32| view.screen_to_image(DVec2::new(x.into(), y.into()), size);
    let from = corner(region.x, region.y);
    let to = corner(region.x + region.width, region.y + region.height);
    let range = |from: f64, to: f64, side: u32| {
        let clip = |value: f64| value.clamp(0.0, side.into()) as u32;
        clip(from.floor())..clip(to.ceil())
    };
    let (columns, rows) = (
        range(from.x, to.x, size.width),
        range(from.y, to.y, size.height),
    );
    if columns.len() * rows.len() > MOST_PIXELS {
        return;
    }
    // A layer without an area takes no clicks from the picture.
    let layer = LayerId::new(Order::Middle, Id::unique("pixel values"));
    let clip = egui::Rect::from_min_size(
        pos2(region.x, region.y) / cx.scale,
        vec2(region.width, region.height) / cx.scale,
    );
    let painter = ctx.layer_painter(layer).with_clip_rect(clip);
    for y in rows {
        for x in columns.clone() {
            let Some([r, g, b]) = value(pixels, &view, size, x, y) else {
                return;
            };
            let color = if super::is_light([r, g, b]) {
                Color32::BLACK
            } else {
                Color32::WHITE
            };
            let middle = DVec2::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
            let at = view.image_to_screen(middle, size);
            let at = pos2(at.x as f32, at.y as f32) / cx.scale;
            let text = written([r, g, b]);
            painter.text(
                at,
                Align2::CENTER_CENTER,
                text,
                TextStyle::Figure.font(),
                color,
            );
        }
    }
}

/// The way in which the settings write colours. Three numbers stand below each other, since a
/// pixel is narrow.
fn written([r, g, b]: [u8; 3]) -> String {
    match tune::COLOR_FORMAT.choice() {
        1 => format!("{r}\n{g}\n{b}"),
        2 => {
            let [h, s, l] = hsl([r, g, b]);
            format!("{h:.0}\n{s:.0}%\n{l:.0}%")
        }
        _ => format!("{r:02X}{g:02X}{b:02X}"),
    }
}

/// Degrees, percent, percent.
fn hsl(color: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = color.map(|part| f32::from(part) / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let (sum, range) = (most + least, most - least);
    if range == 0.0 {
        return [0.0, 0.0, sum * 50.0];
    }
    let sector = if most == r {
        (g - b) / range
    } else if most == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    let saturation = range / (1.0 - (sum - 1.0).abs());
    [
        sector.rem_euclid(6.0) * 60.0,
        saturation * 100.0,
        sum * 50.0,
    ]
}

/// The colour of one pixel of the upright picture, as the file has it, in 8 bits.
fn value(pixels: &PixelBuf, view: &ViewTransform, size: Size, x: u32, y: u32) -> Option<[u8; 3]> {
    let place = [
        (x as f32 + 0.5) / size.width as f32,
        (y as f32 + 0.5) / size.height as f32,
    ];
    let [u, v] = view.orient.to_stored(place);
    let column = ((u * pixels.width as f32) as u32).min(pixels.width - 1) as usize;
    let row = pixels.row(((v * pixels.height as f32) as u32).min(pixels.height - 1));
    let wide = |index: usize| {
        let bytes = [*row.get(index * 2)?, *row.get(index * 2 + 1)?];
        Some((u16::from_ne_bytes(bytes) >> 8) as u8)
    };
    match pixels.format {
        PixelFormat::Rgba8 => {
            let at = column * 4;
            Some([*row.get(at)?, *row.get(at + 1)?, *row.get(at + 2)?])
        }
        PixelFormat::Gray8 => Some([*row.get(column)?; 3]),
        PixelFormat::Rgba16 => {
            let at = column * 4;
            Some([wide(at)?, wide(at + 1)?, wide(at + 2)?])
        }
        PixelFormat::Gray16 => Some([wide(column)?; 3]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use fm_canvas::FitMode;
    use fm_core::{Alpha, Orientation};

    use super::*;

    #[test]
    fn colours_have_a_hue() {
        assert_eq!(hsl([255, 0, 0]), [0.0, 100.0, 50.0]);
        assert_eq!(hsl([0, 0, 255]), [240.0, 100.0, 50.0]);
        assert_eq!(hsl([255, 255, 255]), [0.0, 0.0, 100.0]);
    }

    #[test]
    fn values_follow_the_turn_of_the_picture() {
        let size = Size::new(3, 2);
        let mut pixels = PixelBuf::new(PixelFormat::Gray8, size, Alpha::Opaque).unwrap();
        pixels.bytes_mut().copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        let window = Rect::new(0.0, 0.0, 300.0, 300.0);
        let mut view = ViewTransform::fit(FitMode::All, size, window);
        let mut at = |orient: Orientation, x, y| {
            view.orient = orient;
            value(&pixels, &view, orient.apply(size), x, y).unwrap()[0]
        };
        assert_eq!(at(Orientation::Normal, 2, 1), 6);
        // Clockwise: the first column from the bottom up becomes the first row.
        assert_eq!(at(Orientation::Rotate90, 0, 0), 4);
        assert_eq!(at(Orientation::Rotate90, 1, 0), 1);
        assert_eq!(at(Orientation::Rotate90, 1, 2), 3);
    }
}
