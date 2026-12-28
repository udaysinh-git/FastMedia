//! The dialog for a name that exists: both files side by side.

use std::cell::RefCell;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use egui::{ColorImage, Context, Id, TextureHandle, TextureOptions, Ui, vec2};
use fm_core::{Location, PixelBuf};
use fm_engine::{Answer, Choice, Command, Conflict, Engine, OpId};
use fm_ui::t;
use fm_ui::text::file_size;
use fm_ui::theme::{ControlKind, TextRole, TextStyle};
use fm_ui::widgets::{Dialog, DialogButton, Text, check};

use super::done::name_of;
use crate::info::date;
use crate::places::wake;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::startup::spawn;
use crate::state::WindowState;

/// Longest side of a picture in points.
const PICTURE: f32 = 160.0;
/// The same in pixels, enough for a screen with two pixels per point.
const EDGE: u32 = 320;

#[derive(Default)]
pub(super) struct State {
    open: RefCell<Option<Question>>,
}

struct Question {
    op: OpId,
    name: String,
    for_all: bool,
    /// The file that is there and the new one.
    sides: [Side; 2],
    found: Arc<Mutex<[Found; 2]>>,
    /// The file that is replaced cannot come back.
    no_trash: Arc<AtomicBool>,
}

#[derive(Default)]
struct Side {
    texture: Option<TextureHandle>,
}

/// What a thread has read about a file.
#[derive(Default)]
struct Found {
    lines: Vec<String>,
    picture: Option<Arc<PixelBuf>>,
}

impl State {
    pub(super) fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }
}

pub(super) fn asked(window: &mut WindowState, engine: &Engine, op: OpId, conflict: &Arc<Conflict>) {
    let found = Arc::new(Mutex::new(Default::default()));
    let no_trash = Arc::new(AtomicBool::new(false));
    let question = Question {
        no_trash: Arc::clone(&no_trash),
        op,
        name: name_of(&conflict.to),
        for_all: false,
        sides: Default::default(),
        found: Arc::clone(&found),
    };
    *window.files.parts.conflict.open.get_mut() = Some(question);
    window.dirty = Dirty::all();
    let (engine, conflict) = (engine.clone(), Arc::clone(conflict));
    let look = move || {
        let files = [&conflict.to, &conflict.from];
        no_trash.store(has_no_trash(&conflict.to), Ordering::Relaxed);
        for (index, file) in files.into_iter().enumerate() {
            set(&found, index, |found| found.lines = facts(file));
        }
        for (index, file) in files.into_iter().enumerate() {
            let picture = engine.small_picture(file, EDGE);
            set(&found, index, |found| found.picture = picture);
        }
    };
    if let Err(error) = spawn("conflict", look) {
        tracing::warn!(%error, "cannot look at the files");
    }
}

/// Only disks that stay in the computer have a trash on Windows. The other systems say nothing
/// before a file goes there.
fn has_no_trash(file: &Location) -> bool {
    let path = file.path.as_local();
    cfg!(windows) && path.is_some_and(|path| !fm_platform::is_fixed_disk(path))
}

fn set(found: &Mutex<[Found; 2]>, index: usize, change: impl FnOnce(&mut Found)) {
    let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut found[index]);
    drop(found);
    wake();
}

/// The size and the date.
fn facts(file: &Location) -> Vec<String> {
    let about = file
        .path
        .as_local()
        .and_then(|path| fs::metadata(path).ok());
    let Some(about) = about else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    if about.is_file() {
        lines.push(file_size(about.len()));
    }
    let since = about.modified().ok();
    let since = since.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let time = since.and_then(|since| fm_platform::local_time(since.as_secs() as i64));
    lines.extend(time.map(date));
    lines
}

/// The operation is over, for example because the user has stopped it.
pub(super) fn ended(window: &mut WindowState, op: OpId) {
    let open = window.files.parts.conflict.open.get_mut();
    if open.take_if(|question| question.op == op).is_some() {
        window.dirty = Dirty::all();
    }
}

pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, _out: &mut ScreenOut) {
    let mut open = cx.window.files.parts.conflict.open.borrow_mut();
    let Some(question) = &mut *open else {
        return;
    };
    let title = t!("conflict-title", name = question.name.as_str());
    let (cancel, skip) = (t!("transfer-cancel"), t!("conflict-skip"));
    let (keep_both, replace) = (t!("conflict-keep-both"), t!("conflict-replace"));
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&skip, ControlKind::Plain),
        DialogButton::new(&replace, ControlKind::Danger),
        DialogButton::new(&keep_both, ControlKind::Primary),
    ];
    // The focus is on the answer that loses nothing.
    let window = Dialog::new(Id::unique("files conflict"), &title, &buttons, 0)
        .form()
        .focus(3);
    let pressed = window.show(ui.ctx(), |ui| {
        let found = question
            .found
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ui.columns(2, |columns| {
            let labels = [t!("conflict-old"), t!("conflict-new")];
            let sides = question.sides.iter_mut().zip(found.iter());
            for ((ui, label), (side, found)) in columns.iter_mut().zip(labels).zip(sides) {
                ui.add(Text::new(label).style(TextStyle::BodyStrong));
                side.show(ui, found);
            }
        });
        drop(found);
        check(ui, &mut question.for_all, &t!("conflict-for-all"));
        if question.no_trash.load(Ordering::Relaxed) {
            let text = Text::new(t!("conflict-no-trash"));
            ui.add(text.role(TextRole::Secondary).wrap());
        }
    });
    let choice = match pressed {
        None => return,
        Some(0) => None,
        Some(1) => Some(Choice::Skip),
        Some(2) => Some(Choice::Replace),
        Some(_) => Some(Choice::KeepBoth),
    };
    let (op, for_all) = (question.op, question.for_all);
    cx.engine.send(match choice {
        Some(choice) => {
            let answer = Answer { choice, for_all };
            Command::AnswerConflict { op, answer }
        }
        None => Command::CancelOp(op),
    });
    *open = None;
    ui.ctx().request_repaint();
}

impl Side {
    fn show(&mut self, ui: &mut Ui, found: &Found) {
        if self.texture.is_none()
            && let Some(picture) = &found.picture
        {
            self.texture = Some(texture(ui.ctx(), picture));
        }
        // The room is there from the start, so that no button moves below the pointer.
        let room = vec2(ui.available_width(), PICTURE);
        let (rect, _) = ui.allocate_exact_size(room, egui::Sense::hover());
        if let Some(texture) = &self.texture {
            let size = texture.resolution_vec2();
            let scale = (rect.size() / size).min_elem().min(1.0);
            let at = egui::Align2::LEFT_CENTER.align_size_within_rect(size * scale, rect);
            egui::Image::new((texture.id(), size)).paint_at(ui, at);
        }
        for line in 0..2 {
            let text = found.lines.get(line).map_or(" ", String::as_str);
            ui.add(Text::new(text).role(TextRole::Secondary));
        }
    }
}

fn texture(ctx: &Context, picture: &PixelBuf) -> TextureHandle {
    let size = [picture.width as usize, picture.height as usize];
    let rows = (0..picture.height).flat_map(|y| picture.row(y));
    let bytes: Vec<u8> = rows.copied().collect();
    let image = match picture.alpha {
        fm_core::Alpha::Straight => ColorImage::from_rgba_unmultiplied(size, &bytes),
        _ => ColorImage::from_rgba_premultiplied(size, &bytes),
    };
    ctx.load_texture("conflict", image, TextureOptions::LINEAR)
}

#[cfg(all(test, windows))]
mod tests {
    use fm_core::VPath;

    use super::*;

    #[test]
    fn a_share_has_no_trash() {
        let at = |path: &str| Location {
            place: fm_core::PlaceId::LOCAL,
            path: VPath::local(path),
            member: None,
        };
        assert!(has_no_trash(&at(r"\\server\photos\a.jpg")));
    }
}
