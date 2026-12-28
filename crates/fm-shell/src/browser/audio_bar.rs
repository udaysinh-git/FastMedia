//! Music that goes on while the user looks at folders. `viewer/queue.rs` knows what plays.

use egui::{Rect, Ui};

use super::BrowserState;
use crate::screen::{ScreenCx, ScreenOut};

/// Points.
const HEIGHT: f32 = 48.0;

#[derive(Default)]
pub(crate) struct State {
    pub is_shown: bool,
    /// The cover on screen and the song that it belongs to.
    #[cfg(feature = "video")]
    cover: Option<(std::path::PathBuf, egui::TextureHandle)>,
}

/// Above the status bar, in points.
pub(super) fn height(browser: &BrowserState) -> f32 {
    if browser.parts.audio_bar.is_shown {
        HEIGHT
    } else {
        0.0
    }
}

#[cfg_attr(not(feature = "video"), expect(unused_variables))]
pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    area: Rect,
    out: &mut ScreenOut,
) {
    #[cfg(feature = "video")]
    if browser.parts.audio_bar.is_shown {
        song::show(ui, cx, &mut browser.parts.audio_bar, area, out);
    }
}

#[cfg(feature = "video")]
mod song {
    use egui::{Align, Layout, Rect, Stroke, Ui, UiBuilder, pos2, vec2};
    use fm_ui::t;
    use fm_ui::text::duration;
    use fm_ui::theme::{Icon, TextRole, TextStyle, icon, radius, size, space};
    use fm_ui::timeline::{self, TimelineEvent, TimelineModel, timeline};
    use fm_ui::widgets::{IconButton, NameLabel, Text};

    use crate::commands::Command;
    use crate::screen::{ScreenCx, ScreenOut};
    use crate::viewer::queue;

    const COVER: f32 = 32.0;
    const TITLE: f32 = 220.0;
    /// Below this width the timeline has no room.
    const NARROW: f32 = 560.0;

    pub(super) fn show(
        ui: &mut Ui,
        cx: &ScreenCx<'_>,
        state: &mut super::State,
        area: Rect,
        out: &mut ScreenOut,
    ) {
        let Some((now, title)) = queue::music(&cx.window.viewer) else {
            return;
        };
        let theme = cx.theme;
        let color = &theme.color;
        ui.painter().rect_filled(area, 0.0, color.panel);
        let line = Stroke::new(theme.line_width(), color.line);
        ui.painter().hline(area.x_range(), area.top(), line);

        let inner = area.shrink2(vec2(space::S16, 0.0));
        let builder = UiBuilder::new()
            .id_salt("music")
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center));
        let ui = &mut ui.new_child(builder);

        let middle = inner.center().y;
        let cover =
            Rect::from_center_size(pos2(inner.left() + COVER / 2.0, middle), vec2(COVER, COVER));
        ui.painter().rect_filled(cover, radius::COVER, color.raised);
        let picture = queue::cover(&cx.window.viewer);
        let known = state.cover.as_ref().map(|(song, _)| song.as_path());
        if picture.map(|(song, _)| song) != known {
            state.cover = picture
                .map(|(song, pixels)| (song.to_owned(), crate::files::texture(ui.ctx(), pixels)));
        }
        if let Some((_, texture)) = &state.cover {
            let size = texture.size_vec2();
            let scale = (cover.size() / size).min_elem();
            let place = Rect::from_center_size(cover.center(), size * scale);
            egui::Image::new((texture.id(), place.size()))
                .corner_radius(radius::COVER)
                .paint_at(ui, place);
        } else {
            let note = icon::MUSIC_NOTE;
            note.paint(
                ui.painter(),
                cover.center(),
                size::ICON_BUTTON,
                color.text_muted,
            );
        }
        ui.add_space(COVER);
        let width = TITLE.min(inner.width() / 3.0);
        let place = Rect::from_min_max(
            pos2(cover.right() + space::S8, inner.top()),
            pos2(cover.right() + space::S8 + width, inner.bottom()),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(place)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_min_size(place.size());
                ui.add(NameLabel::new(&title).style(TextStyle::Body));
            },
        );

        let mut button = |ui: &mut Ui, icon: Icon, name: &str, command: &'static str| {
            if ui.add(IconButton::new(icon, name)).clicked() {
                out.commands.push(Command::new(command));
            }
        };
        let previous = t!("cmd-playback-previous");
        button(ui, icon::SKIP_BACK, &previous, "playback.previous");
        if now.is_playing() {
            button(ui, icon::PAUSE_FILL, &t!("queue-pause"), "playback.toggle");
        } else {
            button(ui, icon::PLAY_FILL, &t!("queue-play"), "playback.toggle");
        }
        button(
            ui,
            icon::SKIP_FORWARD,
            &t!("cmd-playback-next"),
            "playback.next",
        );

        let end = ui.cursor().left();
        let builder = UiBuilder::new()
            .id_salt("music end")
            .max_rect(Rect::from_min_max(pos2(end, inner.top()), inner.max))
            .layout(Layout::right_to_left(Align::Center));
        let ui = &mut ui.new_child(builder);
        button(ui, icon::X, &t!("queue-close"), "playback.close");
        if area.width() < NARROW {
            return;
        }
        let length = now.duration.unwrap_or_default();
        let time = |time| Text::new(duration(time)).style(TextStyle::Figure);
        ui.add(time(length).role(TextRole::Secondary));
        // As wide as the longest text, so the line stays where it is while time passes.
        let galley = TextStyle::Figure.line(duration(length), color.text, f32::INFINITY);
        let side = ui.painter().layout_job(galley).size().x.ceil() + space::S16;
        let room = ui.available_rect_before_wrap();
        let place = Rect::from_min_max(
            pos2(room.left() + side, middle - timeline::HEIGHT / 2.0),
            pos2(room.right(), middle + timeline::HEIGHT / 2.0),
        );
        if place.width() < space::S48 {
            return;
        }
        let model = TimelineModel {
            position: now.position,
            length,
            loop_points: now.loop_points,
            ..TimelineModel::default()
        };
        let builder = UiBuilder::new().id_salt("music line").max_rect(place);
        let shown = timeline(&mut ui.new_child(builder), &model, area.top() - space::S4);
        if let Some(event) = shown.event {
            let (name, to) = match event {
                TimelineEvent::Scrub(to) => ("playback.scrub_to", to),
                TimelineEvent::Seek(to) => ("playback.seek_to", to),
            };
            out.commands.push(Command {
                arg: Some(format!("{:.3}", to.as_secs_f64()).into()),
                ..Command::new(name)
            });
        }
        let builder = UiBuilder::new()
            .id_salt("music time")
            .max_rect(Rect::from_min_max(
                pos2(room.left() + space::S8, inner.top()),
                pos2(place.left(), inner.bottom()),
            ))
            .layout(Layout::left_to_right(Align::Center));
        ui.new_child(builder)
            .add(time(shown.position).role(TextRole::Secondary));
    }
}
