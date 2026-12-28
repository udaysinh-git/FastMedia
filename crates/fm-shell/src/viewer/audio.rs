//! The view of a song: its cover, its title and who made it. The player and the way of the cover
//! into the window are those of a film, see `video.rs`.

use egui::{Align2, Context, Id, Order, pos2, vec2};
use fm_gpu::Rect;
use fm_ui::audio::{AudioModel, QueueAction, audio, queue as list};
use fm_ui::theme::space;
use fm_video::Stage;

use super::strip::theme_on;
use super::{Facts, queue};
use crate::commands::Command;
use crate::screen::{ScreenCx, ScreenOut};

/// Points. The largest cover, and the smallest that still helps.
const COVER: [f32; 2] = [96.0, 480.0];
const TEXT: f32 = 360.0;
const GAP: f32 = space::S32;
/// Below this width the text stands under the cover.
const NARROW: f32 = 600.0;
/// The controller and its margins at the lower edge.
const BELOW: f32 = 88.0 + 2.0 * space::S12;
const TEXT_BELOW: f32 = 64.0;
/// The list of the queue needs this much below the text.
const LIST: f32 = 96.0;

/// In physical pixels, on whole ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Places {
    pub cover: Rect,
    pub text: Rect,
}

/// `region` is the whole picture area in physical pixels.
pub(super) fn places(region: Rect, scale: f32) -> Places {
    let [width, height] = [region.width, region.height].map(|side| side / scale);
    let high = height - BELOW - 2.0 * space::S24;
    let [smallest, largest] = COVER;
    let place = |x: f32, y: f32, width: f32, height: f32| {
        Rect::new(
            region.x + (x * scale).round(),
            region.y + (y * scale).round(),
            (width * scale).round(),
            (height * scale).round(),
        )
    };
    let middle = (height - BELOW) / 2.0;
    if width < NARROW {
        let side = (high - TEXT_BELOW).min(width - 2.0 * space::S24);
        let side = side.clamp(smallest, largest);
        let left = (width - side) / 2.0;
        let top = middle - (side + TEXT_BELOW) / 2.0;
        return Places {
            cover: place(left, top, side, side),
            text: place(left, top + side, side, TEXT_BELOW),
        };
    }
    let side = high.min(width * 0.4).clamp(smallest, largest);
    let text = TEXT.min(width - side - GAP - 2.0 * space::S24);
    let left = (width - side - GAP - text) / 2.0;
    let top = middle - side / 2.0;
    Places {
        cover: place(left, top, side, side),
        text: place(left + side + GAP, top, text, side),
    }
}

pub(super) fn show(
    ctx: &Context,
    cx: &ScreenCx<'_>,
    facts: &Facts,
    region: Rect,
    out: &mut ScreenOut,
) {
    let viewer = &cx.window.viewer;
    let Some(playback) = viewer.film.playback() else {
        return;
    };
    let about = &playback.about;
    let model = AudioModel {
        title: about.title.clone().unwrap_or_else(|| facts.name.clone()),
        artist: about.artist.clone(),
        album: about.album.clone(),
        no_cover: playback.stage == Stage::Ready && playback.size.is_none(),
    };
    let canvas = if cx.window.full_screen {
        [0; 3]
    } else {
        viewer.options.canvas.color(cx.theme)
    };
    let theme = theme_on(canvas, cx.theme);
    let points = |rect: Rect| {
        let at = pos2(rect.x, rect.y) / cx.scale;
        egui::Rect::from_min_size(at, vec2(rect.width, rect.height) / cx.scale)
    };
    let places = places(region, cx.scale);
    let (cover, mut text) = (points(places.cover), points(places.text));
    let songs = queue::songs(viewer);
    if songs.0 > 1 && text.left() > cover.right() && text.height() >= TEXT_BELOW + LIST {
        let (above, below) = text.split_top_bottom_at_y(text.top() + TEXT_BELOW);
        text = above;
        egui::Area::new(Id::unique("viewer queue"))
            .order(Order::Middle)
            .fixed_pos(below.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_clip_rect(below);
                let row = |index| queue::row(viewer, cx.engine, index);
                let (action, rows) = list(ui, &theme, below, songs, row);
                if queue::note_rows(viewer, &rows) {
                    // The next frame asks for their tags.
                    ctx.request_repaint();
                }
                let command = action.map(|action| match action {
                    QueueAction::Play(index) => ("playback.play_queued", index.to_string()),
                    QueueAction::Remove(index) => ("playback.unqueue", index.to_string()),
                    QueueAction::Move(from, to) => ("playback.move_queued", format!("{from} {to}")),
                });
                out.commands.extend(command.map(|(name, arg)| Command {
                    arg: Some(arg.into()),
                    ..Command::new(name)
                }));
            });
    }
    egui::Area::new(Id::unique("viewer song"))
        .order(Order::Middle)
        .pivot(Align2::LEFT_TOP)
        .fixed_pos(cover.min)
        .constrain(false)
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| audio(ui, &theme, &model, cover, text));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_and_text_stay_in_the_window_and_above_the_controller() {
        for (width, height) in [(1200.0, 768.0), (640.0, 480.0), (420.0, 500.0)] {
            for scale in [1.0, 1.5] {
                let region = Rect::new(0.0, 32.0, width * scale, height * scale);
                let Places { cover, text } = places(region, scale);
                assert_eq!(cover.width, cover.height);
                assert!(cover.x >= 0.0 && cover.y >= region.y);
                assert!(text.x + text.width <= region.width + 1.0);
                let end = region.y + region.height - BELOW * scale + 1.0;
                assert!(cover.y + cover.height <= end && text.y + text.height <= end);
            }
        }
    }
}
