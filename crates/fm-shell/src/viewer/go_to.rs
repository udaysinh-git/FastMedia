//! The field for a time, an item or a page.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use egui::{Align2, Id, Key, Order, Ui, pos2, vec2};
use fm_core::GridSource as _;
#[cfg(feature = "video")]
use fm_core::MediaKind;
use fm_engine::Engine;
use fm_ui::t;
use fm_ui::text::duration;
use fm_ui::theme::space;
use fm_ui::widgets::TextField;

use super::canvas_region;
use crate::commands::{Command, CommandCx, Outcome};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, WindowState};

const WIDTH: f32 = 280.0;

/// Its own, in `viewer.parts.go_to`.
#[derive(Default)]
pub(crate) struct State {
    is_open: Cell<bool>,
    /// The field has not had the focus yet.
    is_new: Cell<bool>,
    text: RefCell<String>,
    error: RefCell<Option<String>>,
}

/// What the numbers mean for the item on screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(not(feature = "video"), allow(dead_code))]
enum Range {
    /// Zero while the length is not known.
    Time(Duration),
    Pages(u32),
    Items(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Time(f64),
    /// Both counted from 0.
    Page(u32),
    Item(usize),
}

impl Range {
    fn of(window: &WindowState, engine: &Engine) -> Option<Self> {
        if window.mode == Mode::Browser {
            return None;
        }
        #[cfg(feature = "video")]
        {
            let film = &window.viewer.film;
            if matches!(film.kind(), Some(MediaKind::Video | MediaKind::Audio))
                && let Some(playback) = film.playback()
            {
                return Some(Self::Time(playback.duration.unwrap_or_default()));
            }
        }
        let pages = window
            .focus
            .map_or(0, |item| window.viewer.pages.count(item));
        if pages > 1 {
            return Some(Self::Pages(pages));
        }
        let set = window.set.and_then(|set| engine.snapshot(set))?;
        Some(Self::Items(set.len()))
    }

    fn title(self) -> String {
        match self {
            Self::Time(Duration::ZERO) => t!("cmd-playback-seek-to"),
            Self::Time(length) => t!("viewer-go-time", length = duration(length)),
            Self::Pages(total) => t!("viewer-go-page", total = total.to_string()),
            Self::Items(total) => t!("viewer-go-item", total = total.to_string()),
        }
    }

    /// The error is a text for the user.
    fn read(self, text: &str) -> Result<Target, String> {
        let number = |total: usize| {
            let number = text.trim().parse::<usize>();
            let number = number.map_err(|_| t!("viewer-go-no-number"))?;
            if (1..=total).contains(&number) {
                Ok(number - 1)
            } else {
                Err(t!("viewer-go-outside", total = total.to_string()))
            }
        };
        match self {
            Self::Time(length) => {
                let seconds = seconds(text).ok_or_else(|| t!("viewer-go-no-time"))?;
                if !length.is_zero() && seconds > length.as_secs_f64() {
                    return Err(t!("viewer-go-too-late", length = duration(length)));
                }
                Ok(Target::Time(seconds))
            }
            Self::Pages(total) => Ok(Target::Page(number(total as usize)? as u32)),
            Self::Items(total) => Ok(Target::Item(number(total)?)),
        }
    }
}

/// `1:02:30`, `2:30`, `90` or `90.5`
fn seconds(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').map(str::trim).collect();
    let (last, before) = parts.split_last()?;
    if before.len() > 2 {
        return None;
    }
    let is_plain = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_digit())
            && part.chars().all(|c| c.is_ascii_digit() || c == '.')
    };
    let mut sum = 0.0;
    for part in before {
        sum = (sum + f64::from(part.parse::<u32>().ok()?)) * 60.0;
    }
    is_plain(last).then_some(())?;
    Some(sum + last.parse::<f64>().ok()?)
}

/// For `nav.ask`: opens the field, or goes to the place in the argument.
pub(crate) fn ask(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(range) = Range::of(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let Some(text) = cx.arg else {
        let state = &cx.window.viewer.parts.go_to;
        state.is_open.set(true);
        state.is_new.set(true);
        state.text.borrow_mut().clear();
        state.error.replace(None);
        cx.window.dirty |= Dirty::CHROME;
        return Outcome::Done;
    };
    let with = |name, arg: String| Command {
        arg: Some(arg.into()),
        ..Command::new(name)
    };
    match range.read(text) {
        Ok(Target::Time(seconds)) => {
            let to = format!("{seconds:.3}");
            cx.commands.push(with("playback.seek_to", to));
        }
        Ok(Target::Item(index)) => cx.commands.push(with("nav.go_to", index.to_string())),
        Ok(Target::Page(page)) => {
            let viewer = &mut cx.window.viewer;
            if let Some(item) = cx.window.focus
                && viewer.pages.go_to(item, page)
            {
                // As in `ViewerState::turn_page`.
                viewer.focused = None;
                viewer.shown = None;
                viewer.name_shown(cx.now);
                cx.window.dirty |= Dirty::CHROME | Dirty::MEDIA;
            }
        }
        Err(_) => return Outcome::Ignored,
    }
    Outcome::Done
}

/// In each pass of egui, over the picture.
pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let state = &cx.window.viewer.parts.go_to;
    if !state.is_open.get() {
        return;
    }
    let Some(range) = Range::of(cx.window, cx.engine) else {
        state.is_open.set(false);
        return;
    };
    let ctx = ui.ctx().clone();
    let size = ctx.content_rect().size() * cx.scale;
    let region = canvas_region(cx.window, [size.x, size.y], cx.scale);
    let top = pos2(region.x + region.width / 2.0, region.y) / cx.scale;
    let id = Id::unique("viewer go to");
    let title = range.title();
    let hint = match range {
        Range::Time(_) => t!("viewer-go-time-hint"),
        _ => String::new(),
    };
    let mut text = state.text.borrow_mut();
    let before = text.clone();
    let error = state.error.borrow().clone();
    let field = egui::Area::new(id)
        .order(Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(top + vec2(0.0, space::S24))
        .fade_in(false)
        .show(&ctx, |ui| {
            let frame = cx.theme.raised(space::S12);
            let shown = frame.show(ui, |ui| {
                ui.set_width(WIDTH);
                TextField::new(id.with("field"), &title, &mut text)
                    .hint(&hint)
                    .error(error.as_deref())
                    .show(ui)
            });
            shown.inner
        })
        .inner;
    // `Response::has_focus` is false in a window that is not active, which should not close it.
    let has_focus = ctx.memory(|memory| memory.has_focus(field.id));
    if state.is_new.get() {
        // The first pass only measures, and nothing keeps the focus in it.
        state.is_new.set(!has_focus);
        field.request_focus();
        ctx.request_repaint();
        return;
    }
    if *text != before {
        state.error.replace(None);
    }
    if has_focus {
        return;
    }
    if !ui.input(|input| input.key_pressed(Key::Enter)) {
        // Esc, or a click elsewhere.
        state.is_open.set(false);
        ctx.request_repaint();
        return;
    }
    match range.read(&text) {
        Ok(_) => {
            state.is_open.set(false);
            out.commands.push(Command {
                arg: Some(text.trim().into()),
                ..Command::new("nav.ask")
            });
        }
        Err(error) => {
            state.error.replace(Some(error));
            field.request_focus();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_numbers_are_read_as_people_write_them() {
        assert_eq!(seconds("1:02:30"), Some(3750.0));
        assert_eq!(seconds(" 2:05.5 "), Some(125.5));
        assert_eq!(seconds("90"), Some(90.0));
        for wrong in ["", "a", "1:", ":5", "-5", "1:2:3:4", "inf"] {
            assert_eq!(seconds(wrong), None, "{wrong}");
        }
        assert_eq!(Range::Items(250).read("250"), Ok(Target::Item(249)));
        assert_eq!(Range::Pages(12).read(" 1 "), Ok(Target::Page(0)));
        assert!(Range::Items(250).read("251").is_err());
        assert!(Range::Pages(12).read("0").is_err());
        assert!(Range::Time(Duration::from_secs(60)).read("1:01").is_err());
        assert_eq!(
            Range::Time(Duration::ZERO).read("61"),
            Ok(Target::Time(61.0))
        );
    }
}
