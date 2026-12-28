//! What FastMedia keeps on the disk, below the rows of "Storage", and the servers that the user has
//! trusted, below those of "Servers". `docs/research/10-settings.md`, section 3.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use egui::{
    Align, Context, Layout, Rect, Role, Sense, Stroke, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use fm_config::Connection;
use fm_core::{Location, tune};
use fm_engine::Engine;
use fm_ui::t;
use fm_ui::text::{file_size, fit_name};
use fm_ui::theme::{TextStyle, space};
use fm_ui::widgets::Button;

use super::SettingsPage;
use crate::places;
use crate::screen::ScreenCx;
use crate::startup::spawn;

/// For the buttons at the right end of a row.
const BUTTONS: f32 = 200.0;

/// What the disk has said last. Shared with the thread that asks it.
#[derive(Clone, Default)]
pub(super) struct Storage(Arc<Mutex<Option<Counted>>>);

#[derive(Clone)]
struct Counted {
    thumbnails: u64,
    /// 0 for none.
    thumbnails_limit: u64,
    servers: Vec<Server>,
}

#[derive(Clone)]
struct Server {
    connection: Connection,
    /// Files that make room for others.
    files: u64,
    offline: u64,
    folders: Vec<Location>,
}

enum Act {
    Count,
    ClearThumbnails,
    /// Of all servers or of one. Folders that stay are not touched.
    ClearFiles(Option<Connection>),
    DropFolder(Location),
}

impl Storage {
    fn counted(&self) -> MutexGuard<'_, Option<Counted>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does something on a thread, and counts again.
    fn start(&self, ctx: &Context, engine: &Engine, act: Act) {
        let (own, ctx) = (self.clone(), ctx.clone());
        let (servers, thumbs) = (engine.servers(), engine.thumb_store());
        let work = move || {
            let saved = servers.list().unwrap_or_default();
            let mut errors = Vec::new();
            match act {
                Act::Count => {}
                Act::ClearThumbnails => {
                    if thumbs.as_ref().is_some_and(|thumbs| !thumbs.clear()) {
                        errors.push("the thumbnails are being cleaned up already".to_owned());
                    }
                }
                Act::ClearFiles(which) => {
                    let id = which.map(|connection| connection.id());
                    let chosen = |c: &&Connection| id.as_ref().is_none_or(|id| c.id() == *id);
                    let cleared = saved.iter().filter(chosen);
                    errors.extend(cleared.filter_map(|c| servers.forget_files(c).err()));
                }
                Act::DropFolder(folder) => errors.extend(servers.drop_offline(&folder).err()),
            }
            for error in errors {
                tracing::warn!(error, "not everything is removed");
            }
            let all = saved.into_iter().map(|connection| Server {
                files: servers.kept(&connection),
                offline: servers.kept_offline(&connection),
                folders: servers.offline_folders(&connection),
                connection,
            });
            let counted = Counted {
                servers: all.collect(),
                thumbnails_limit: thumbs
                    .as_ref()
                    .map(|thumbs| thumbs.limit())
                    .filter(|limit| *limit < u64::MAX / 2)
                    .unwrap_or_default(),
                thumbnails: thumbs.map_or(0, |thumbs| thumbs.size()),
            };
            *own.counted() = Some(counted);
            ctx.request_repaint();
        };
        if let Err(error) = spawn("storage", work) {
            tracing::error!(%error, "cannot count what is on the disk");
        }
    }
}

/// `300 MB of 4 GB`.
fn of(bytes: u64, limit: u64) -> String {
    let size = file_size(bytes);
    if limit == 0 {
        return size;
    }
    t!("storage-of", size = size, limit = file_size(limit))
}

/// Returns where the next item begins.
pub(super) fn draw(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    page: &mut SettingsPage,
    [left, top, width]: [f32; 3],
) -> f32 {
    let storage = page.storage.clone();
    if !page.is_shown || !page.is_counted {
        page.is_counted = true;
        storage.start(ui.ctx(), cx.engine, Act::Count);
    }
    let counted = storage.counted().clone();
    let mut acts = Vec::new();
    let mut y = title(ui, cx, &t!("storage-in-use"), [left, top, width]);
    let counting = || t!("storage-counting");
    let thumbnails = counted.as_ref();
    let text = thumbnails.map_or_else(counting, |all| of(all.thumbnails, all.thumbnails_limit));
    let clear = [t!("storage-clear")];
    if row(
        ui,
        cx,
        &t!("storage-thumbnails"),
        &text,
        &clear,
        [left, y, width],
    )
    .is_some()
    {
        acts.push(Act::ClearThumbnails);
    }
    y += height(cx);

    let servers = counted.map(|all| all.servers);
    let sum = servers
        .as_ref()
        .map(|all| all.iter().map(|server| server.files).sum::<u64>());
    let text = sum.map_or_else(counting, |sum| of(sum, tune::ORIGINALS_MB.bytes()));
    let name = t!("storage-files");
    if row(
        ui,
        cx,
        &name,
        &text,
        &[t!("storage-clear-all")],
        [left, y, width],
    )
    .is_some()
    {
        acts.push(Act::ClearFiles(None));
    }
    y += height(cx);
    for server in servers.iter().flatten() {
        let name = server.connection.to_string();
        let mut text = file_size(server.files);
        if server.offline > 0 {
            let more = t!("storage-offline", size = file_size(server.offline));
            text = format!("{text}. {more}");
        }
        if row(ui, cx, &name, &text, &clear, [left, y, width]).is_some() {
            acts.push(Act::ClearFiles(Some(server.connection.clone())));
        }
        y += height(cx);
        for folder in &server.folders {
            let path = folder.path.to_string_lossy();
            let text = t!("storage-offline-folder", server = name.as_str());
            if row(
                ui,
                cx,
                &path,
                &text,
                &[t!("storage-remove")],
                [left, y, width],
            )
            .is_some()
            {
                acts.push(Act::DropFolder(folder.clone()));
            }
            y += height(cx);
        }
    }
    for act in acts {
        storage.start(ui.ctx(), cx.engine, act);
    }
    y
}

/// Servers with a host key or a certificate that the user has approved.
pub(super) fn trusted(ui: &mut Ui, cx: &ScreenCx<'_>, [left, top, width]: [f32; 3]) -> f32 {
    let saved = places::saved();
    let trusted = saved.iter().filter_map(|c| Some((c, c.approved()?)));
    let mut y = title(ui, cx, &t!("trusted-title"), [left, top, width]);
    let mut is_empty = true;
    for (connection, fingerprint) in trusted {
        is_empty = false;
        let name = connection.to_string();
        let forget = [t!("trusted-forget")];
        if row(ui, cx, &name, fingerprint, &forget, [left, y, width]).is_some() {
            places::distrust(cx.engine, connection.clone());
        }
        y += height(cx);
    }
    if is_empty {
        let color = cx.theme.color.text_secondary;
        let line = TextStyle::Small.line(t!("trusted-none"), color, width);
        let galley = ui.painter().layout_job(line);
        ui.painter().galley(pos2(left, y), galley, color);
        y += height(cx);
    }
    y
}

fn height(cx: &ScreenCx<'_>) -> f32 {
    cx.theme.size(60.0)
}

fn title(ui: &Ui, cx: &ScreenCx<'_>, text: &str, [left, top, width]: [f32; 3]) -> f32 {
    let color = cx.theme.color.text;
    let line = TextStyle::BodyStrong.line(text, color, width);
    let galley = ui.painter().layout_job(line);
    let area = Rect::from_min_size(pos2(left, top + space::S16), galley.size());
    ui.painter().galley(area.min, galley, color);
    let id = ui.scope_id().with(("title", text));
    let heading = ui.interact(area, id, Sense::hover());
    heading.widget_info(|| WidgetInfo::labeled(Role::Heading, true, text));
    area.bottom() + space::S8
}

/// Two lines of text and buttons. Returns the button that was pressed.
fn row(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    title: &str,
    about: &str,
    buttons: &[String],
    [left, top, width]: [f32; 3],
) -> Option<usize> {
    let theme = cx.theme;
    let color = &theme.color;
    let line = theme.line_width();
    let stroke = Stroke::new(line, color.line);
    ui.painter()
        .hline(left..=left + width, top + line / 2.0, stroke);
    let room = (width - BUTTONS).max(width / 2.0);
    let area = Rect::from_min_size(pos2(left, top), vec2(width, height(cx)));
    let mut y = top + space::S12;
    for (style, text, color) in [
        (TextStyle::Body, title, color.text),
        (TextStyle::Small, about, color.text_secondary),
    ] {
        let fitted = fit_name(ui.ctx(), text, style, room);
        let galley = style.line(&*fitted.text, color, f32::INFINITY);
        let galley = ui.painter().layout_job(galley);
        let end = y + galley.size().y;
        ui.painter().galley(pos2(left, y), galley, color);
        y = end;
    }
    let id = ui.scope_id().with(("row", title, about));
    let texts = Rect::from_min_size(area.min, vec2(room, area.height()));
    let both = format!("{title}, {about}");
    let spoken = ui.interact(texts, id, Sense::hover());
    spoken.widget_info(|| WidgetInfo::labeled(Role::Label, true, &both));
    let builder = UiBuilder::new()
        .max_rect(area)
        .id_salt((title, about))
        .layout(Layout::right_to_left(Align::Center));
    let mut child = ui.new_child(builder);
    buttons
        .iter()
        .position(|button| child.add(Button::new(button)).clicked())
}
