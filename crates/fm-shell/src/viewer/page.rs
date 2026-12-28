//! The message in place of a picture that cannot be shown.

use egui::{Align2, Context, Id, Order, Ui, vec2};
use fm_core::{DecodeError, ListState, MediaKind, Retry, SetSnapshot, VfsErrorKind};
use fm_engine::ItemView;
use fm_gpu::Rect;
use fm_ui::t;
use fm_ui::text::file_size;
use fm_ui::theme::{Icon, ThemeKind, icon, size, space};
use fm_ui::widgets::{Message, Text, plate};

use super::{Facts, is_light};
use crate::commands::Command;
use crate::screen::{ScreenCx, ScreenOut};

/// Room for one line, in points.
const SHORT: f32 = 240.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    /// Lists the folder again and tries the file again.
    Reload,
    Copy,
    /// In the program that the system has for it.
    OpenElsewhere,
    Reveal,
}

struct Page {
    message: Message,
    actions: Vec<Action>,
}

pub fn show(
    ctx: &Context,
    cx: &ScreenCx<'_>,
    item: &ItemView,
    facts: &Facts,
    region: Rect,
    out: &mut ScreenOut,
) {
    let viewer = &cx.window.viewer;
    #[cfg(feature = "video")]
    if viewer.film.kind() == Some(fm_core::MediaKind::Audio) && item.error.is_none() {
        super::audio::show(ctx, cx, facts, region, out);
        return;
    }
    let page = match &item.error {
        Some(error) if item.surface.is_none() => page(error, item, facts, is_local(cx)),
        _ if viewer.look.loading => {
            centred(ctx, cx, region, SHORT, |ui| {
                ui.add(Text::new(t!("view-loading")));
            });
            return;
        }
        _ => match &viewer.failed {
            Some(text) if cx.window.set.is_none() => Page {
                message: Message {
                    icon: Some(icon::WARNING),
                    title: text.clone(),
                    text: None,
                    detail: None,
                    actions: Vec::new(),
                },
                actions: Vec::new(),
            },
            _ if is_empty(cx) => {
                centred(ctx, cx, region, SHORT, |ui| {
                    ui.add(Text::new(t!("view-empty")))
                });
                return;
            }
            _ => return,
        },
    };
    let pressed = centred(ctx, cx, region, size::MESSAGE + space::S32, |ui| {
        page.message.show(ui)
    })
    .flatten();
    match pressed.and_then(|index| page.actions.get(index)) {
        Some(Action::Reload) => out.commands.push(Command::new(match item.error.as_deref() {
            // The place answers nothing else until somebody connects again.
            Some(DecodeError::Source(error)) if error.kind.retry() == Retry::AfterUser => {
                "places.retry"
            }
            _ => "view.reload",
        })),
        Some(Action::Copy) => {
            let message = &page.message;
            let parts = [
                Some(&message.title),
                message.text.as_ref(),
                message.detail.as_ref(),
            ];
            let parts: Vec<&str> = parts.into_iter().flatten().map(String::as_str).collect();
            ctx.copy_text(parts.join("\n"));
        }
        Some(Action::OpenElsewhere) => out.commands.push(Command::new("files.open_external")),
        Some(Action::Reveal) => out.commands.push(Command::new("files.reveal")),
        None => {}
    }
}

/// Whether another program can open the file.
fn is_local(cx: &ScreenCx<'_>) -> bool {
    let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
    let at = set.zip(cx.window.focus);
    let at = at.and_then(|(set, item)| set.store.location(item.slot));
    at.is_some_and(|at| at.path.as_local().is_some())
}

/// A folder that is listed to its end without anything to show.
fn is_empty(cx: &ScreenCx<'_>) -> bool {
    let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
    let listing = |set: &SetSnapshot| matches!(set.state, ListState::Listing { .. });
    cx.window.focus.is_none() && set.is_some_and(|set| !listing(&set))
}

/// Draws into the middle of the picture area. The area is as large as its contents, so the wheel
/// and the pointer work everywhere else.
fn centred<R>(
    ctx: &Context,
    cx: &ScreenCx<'_>,
    region: Rect,
    width: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let middle = egui::pos2(
        region.x + region.width / 2.0,
        region.y + region.height / 2.0,
    ) / cx.scale;
    let id = Id::unique("viewer message");
    let height: f32 = ctx.data(|data| data.get_temp(id)).unwrap_or(0.0);
    let width = width.min(region.width / cx.scale);
    let canvas = cx.window.viewer.options.canvas.color(cx.theme);
    // The colours of the message are those of the theme, which may not suit the canvas.
    let on_plate =
        is_light(canvas) != (cx.theme.kind == ThemeKind::Light) && !cx.window.full_screen;
    let area = egui::Area::new(id)
        .order(Order::Middle)
        .pivot(Align2::CENTER_CENTER)
        .fixed_pos(middle)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            let show = |ui: &mut Ui| {
                let place = egui::Rect::from_min_size(ui.cursor().min, vec2(width, height));
                let builder = egui::UiBuilder::new()
                    .max_rect(place)
                    .layout(egui::Layout::top_down(egui::Align::Center));
                let shown = ui.scope_builder(builder, |ui| {
                    // Otherwise the area ends where the text does, and is not centred.
                    ui.set_min_width(width);
                    contents(ui)
                });
                (shown.response.rect.height(), shown.inner)
            };
            if on_plate {
                plate(ui, space::S16, show).inner
            } else {
                show(ui)
            }
        });
    let (used, result) = area.inner;
    if (used - height).abs() > 0.5 {
        ctx.data_mut(|data| data.insert_temp(id, used));
        ctx.request_discard("the height of a message");
    }
    Some(result)
}

fn page(error: &DecodeError, item: &ItemView, facts: &Facts, is_local: bool) -> Page {
    let name = facts.name.as_str();
    let about = |detail: Option<String>| {
        let size = facts.bytes.map(file_size);
        let parts: Vec<String> = [Some(name.to_owned()), size]
            .into_iter()
            .flatten()
            .collect();
        (Some(parts.join(", ")), detail)
    };
    let page = |icon: Icon, title: String, (text, detail), actions: &[Action]| Page {
        message: Message {
            icon: Some(icon),
            title,
            text,
            detail,
            actions: actions
                .iter()
                .map(|action| match action {
                    Action::Copy => t!("view-copy-details"),
                    Action::Reload if facts.gone => t!("view-refresh-folder"),
                    Action::Reload => t!("view-try-again"),
                    Action::OpenElsewhere => t!("cmd-files-open-external"),
                    Action::Reveal => t!("cmd-files-reveal"),
                })
                .collect(),
        },
        actions: actions.to_vec(),
    };
    let elsewhere: &[Action] = if is_local {
        &[Action::OpenElsewhere, Action::Reveal]
    } else {
        &[]
    };
    let gone = |facts: &Facts| facts.gone;
    if gone(facts) {
        let title = t!("view-gone", name = name);
        return page(icon::FILE_X, title, (None, None), &[Action::Reload]);
    }
    match error {
        DecodeError::Source(error) => match error.kind {
            VfsErrorKind::NotFound => {
                let title = t!("view-gone", name = name);
                page(icon::FILE_X, title, (None, None), &[Action::Reload])
            }
            VfsErrorKind::PermissionDenied => {
                let title = t!("view-no-permission", name = name);
                page(icon::LOCK, title, (None, None), &[Action::Reload])
            }
            _ => {
                let title = t!("view-unreadable", name = name);
                let detail = error.source.as_ref().map(ToString::to_string);
                page(
                    icon::WARNING,
                    title,
                    (None, detail),
                    &[Action::Reload, Action::Copy],
                )
            }
        },
        DecodeError::NeedsPassword => {
            let title = t!("view-needs-password", name = name);
            page(
                icon::LOCK,
                title,
                about(Some(t!("view-no-password"))),
                elsewhere,
            )
        }
        DecodeError::Unsupported { detail, .. } => {
            let title = match extension(name) {
                Some(extension) => t!("view-unsupported", extension = extension),
                None => t!("view-unknown-file"),
            };
            page(
                icon::FILE,
                title,
                about(Some(detail.to_string())),
                elsewhere,
            )
        }
        DecodeError::NeedsCodec(_) => {
            let title = t!("view-needs-codec");
            page(icon::FILE, title, about(Some(error.to_string())), elsewhere)
        }
        DecodeError::TooWide { .. } => {
            let detail = Some(error.to_string());
            page(icon::WARNING, t!("view-too-wide"), about(detail), elsewhere)
        }
        DecodeError::Gpu(error) => page(
            icon::WARNING,
            t!("view-gpu-refused"),
            about(Some(error.to_string())),
            &[Action::Reload, Action::Copy],
        ),
        DecodeError::TooLarge { .. } | DecodeError::OutOfMemory(_) => {
            // The sizes help when they differ in the text, too.
            let sizes = match error {
                DecodeError::TooLarge { needed, allowed } => {
                    Some((file_size(*needed), file_size(*allowed)))
                }
                _ => None,
            };
            let dimensions = item
                .full_size
                .map(|size| fm_ui::text::dimensions(size.width, size.height));
            let title = match sizes.filter(|(needed, allowed)| needed != allowed) {
                Some((needed, free)) => t!("view-needs-memory", needed = needed, free = free),
                None => t!("view-too-large"),
            };
            page(icon::WARNING, title, about(dimensions), &[Action::Reload])
        }
        _ => {
            let reason = match error {
                DecodeError::Damaged { detail, .. } => detail.to_string(),
                other => other.to_string(),
            };
            page(
                icon::WARNING,
                if MediaKind::from_name(name) == MediaKind::Model {
                    t!("model-damaged")
                } else {
                    t!("view-damaged")
                },
                about(Some(reason)),
                &[Action::Reload, Action::Copy],
            )
        }
    }
}

/// `.psb`, without a stem that is all of the name.
fn extension(name: &str) -> Option<String> {
    let (stem, extension) = name.rsplit_once('.')?;
    let is_plain = !stem.is_empty() && !extension.is_empty() && extension.len() <= 10;
    is_plain.then(|| format!(".{}", extension.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use fm_core::FormatId;

    use super::*;

    fn title(error: &DecodeError, name: &str, gone: bool) -> (String, usize) {
        let facts = Facts {
            name: name.into(),
            gone,
            ..Facts::default()
        };
        let page = page(error, &ItemView::default(), &facts, false);
        assert_eq!(page.message.actions.len(), page.actions.len());
        (page.message.title, page.actions.len())
    }

    #[test]
    fn a_file_on_this_computer_can_go_to_another_program() {
        let facts = Facts {
            name: "a.psb".into(),
            ..Facts::default()
        };
        let error = DecodeError::unsupported(FormatId::Unknown, "no decoder");
        let page = page(&error, &ItemView::default(), &facts, true);
        assert_eq!(page.actions, [Action::OpenElsewhere, Action::Reveal]);
    }

    #[test]
    fn every_error_says_what_happened() {
        let source = |kind: VfsErrorKind| DecodeError::Source(kind.into());
        let unsupported = DecodeError::unsupported(FormatId::Unknown, "no decoder");
        assert_eq!(
            title(&unsupported, "Poster.PSB", false),
            ("FastMedia can't open .psb files".into(), 0)
        );
        assert_eq!(
            title(&unsupported, "README", false),
            ("FastMedia can't open this file".into(), 0)
        );
        let wide = fm_core::Limits::for_open().check_side(fm_core::Size::new(2_000_000, 1));
        assert_eq!(
            title(&wide.unwrap_err(), "a.png", false),
            (
                "This picture has more pixels in a row than FastMedia can show".into(),
                0
            )
        );
        assert_eq!(
            title(&DecodeError::Gpu("no room".into()), "a.png", false),
            ("The graphics card can't take this picture".into(), 2)
        );
        let damaged = DecodeError::damaged("the file ends too early");
        assert_eq!(
            title(&damaged, "a.jpg", false),
            ("This picture is damaged".into(), 2)
        );
        assert_eq!(
            title(&DecodeError::NeedsPassword, "a.pdf", false),
            ("a.pdf is protected by a password".into(), 0)
        );
        let gone = ("a.jpg was moved or deleted".into(), 1);
        assert_eq!(title(&source(VfsErrorKind::NotFound), "a.jpg", false), gone);
        assert_eq!(title(&damaged, "a.jpg", true), gone);
        assert_eq!(
            title(&source(VfsErrorKind::PermissionDenied), "a.jpg", false),
            ("You don't have permission to read a.jpg".into(), 1)
        );
    }
}
