//! How much of a file has come from its server: a line at the lower edge of the picture, and
//! numbers when it takes long.

use std::time::{Duration, Instant};

use egui::{Align2, Context, Id, LayerId, Order, Rect, pos2, vec2};
use fm_core::{ItemId, Quality};
use fm_engine::ItemView;
use fm_ui::t;
use fm_ui::text::file_size;
use fm_ui::theme::space;
use fm_ui::widgets::text_plate;

use crate::screen::ScreenCx;

const LINE: f32 = 2.0;
/// Most files are there before anybody would read a number.
const LINE_AFTER: Duration = Duration::from_millis(400);
const TEXT_AFTER: Duration = Duration::from_secs(2);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

pub fn show(ctx: &Context, cx: &ScreenCx<'_>, item: &ItemView, region: fm_gpu::Rect) {
    let Some((focus, location)) = wanted(cx, item) else {
        return;
    };
    let id = Id::unique("fetch");
    let since = ctx.data(|data| data.get_temp::<(ItemId, Instant)>(id));
    let since = since.filter(|(of, _)| *of == focus).map(|(_, since)| since);
    let since = since.unwrap_or_else(|| {
        ctx.data_mut(|data| data.insert_temp(id, (focus, cx.now)));
        cx.now
    });
    // Nobody wakes the window for a few more bytes.
    ctx.request_repaint_after(LOOK_AGAIN);
    let Some((done, total)) = cx.engine.servers().fetching(&location) else {
        return;
    };
    let gone = cx.now.saturating_duration_since(since);
    if gone < LINE_AFTER || done == 0 || total == 0 {
        return;
    }
    let area = Rect::from_min_size(
        pos2(region.x, region.y) / cx.scale,
        vec2(region.width, region.height) / cx.scale,
    );
    let part = (done as f64 / total as f64).clamp(0.0, 1.0) as f32;
    let start = pos2(area.left(), area.bottom() - LINE);
    let line = Rect::from_min_size(start, vec2(area.width() * part, LINE));
    let painter = ctx.layer_painter(LayerId::new(Order::Middle, id));
    painter.rect_filled(line, 0.0, cx.theme.color.accent);
    if gone < TEXT_AFTER {
        return;
    }
    let speed = (done as f64 / gone.as_secs_f64()) as u64;
    let text = t!(
        "places-fetched",
        done = file_size(done),
        total = file_size(total),
        speed = file_size(speed)
    );
    egui::Area::new(id.with("text"))
        .order(Order::Middle)
        .pivot(Align2::LEFT_BOTTOM)
        .fixed_pos(area.left_bottom() + vec2(space::S16, -space::S16))
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| text_plate(ui, &text));
}

/// The item in focus while its picture is on the way from a server.
fn wanted(cx: &ScreenCx<'_>, item: &ItemView) -> Option<(ItemId, fm_core::Location)> {
    if item.quality >= Some(Quality::Fit) || item.error.is_some() {
        return None;
    }
    #[cfg(feature = "video")]
    if cx.window.viewer.film.kind().is_some() {
        return None;
    }
    let focus = cx.window.focus?;
    let set = cx.engine.snapshot(cx.window.set?)?;
    let location = set.store.location(focus.slot)?;
    location
        .path
        .as_local()
        .is_none()
        .then_some((focus, location))
}
