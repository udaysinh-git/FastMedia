//! Changes that are not in the file yet: the strip with Save and Discard, and the work of saving.

use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::{Align2, Id, Order, Rect, Ui, vec2};
use fm_core::{ItemId, Location, Orientation, PlaceId, SourceKey, VPath};
use fm_engine::{Crop, Edit, Engine, SaveOptions};
use fm_ui::theme::{ControlKind, space};
use fm_ui::widgets::{Button, Text, plate};
use fm_ui::{TextId, t, text_id};
use rfd::AsyncFileDialog;

use crate::commands::media::clip;
use crate::commands::{Command, Outcome};
use crate::redraw::Dirty;
use crate::screen::ScreenOut;
use crate::startup::spawn;
use crate::state::WindowState;
use crate::system::Reply;
use crate::viewer::{SyncCx, ViewerState, Wake};
use crate::window::AppWindow;

const NO_PICTURE: TextId = text_id!("edit-no-picture");
const NOTHING: TextId = text_id!("edit-nothing");
/// After the last turn, so that three presses are one save.
const AUTO_AFTER: Duration = Duration::from_millis(700);
/// The engine lists the folder again after a save. When it finds nothing new until then, the
/// picture on screen is still the old one, and so are its turns.
const LISTED_AFTER: Duration = Duration::from_secs(5);
const JPEG: [&str; 2] = ["jpg", "jpeg"];
const PNG: [&str; 1] = ["png"];

#[derive(Default)]
pub(super) struct State {
    jobs: HashMap<ItemId, Job>,
    /// Files that are written and that the engine has not heard of.
    written: Vec<PathBuf>,
    /// The last picture that was turned.
    turned: Option<Turned>,
    /// What another file has got, so it is not offered again.
    kept: HashMap<ItemId, Edit>,
    /// This kind of file cannot be written, so the user has to choose another name.
    asks: Cell<bool>,
}

struct Job {
    /// The picture before the save.
    old: SourceKey,
    /// When its file was complete.
    done: Option<Instant>,
}

struct Turned {
    item: ItemId,
    /// Known when it was turned, since the window can show another folder by the time it is saved.
    file_at: Option<Location>,
    /// In the file.
    file: Orientation,
    old: SourceKey,
    at: Instant,
}

impl State {
    /// A picture must not change while it is written.
    pub fn is_busy(&self, item: ItemId) -> bool {
        self.jobs.contains_key(&item)
    }

    /// The picture on screen comes from the saved file, so nothing is left to change.
    pub fn is_new(&mut self, item: ItemId, shown: SourceKey) -> bool {
        let is_new = self
            .jobs
            .get(&item)
            .is_some_and(|job| job.done.is_some() && job.old != shown);
        if is_new {
            self.jobs.remove(&item);
            self.kept.remove(&item);
        }
        is_new
    }

    pub fn turned(&mut self, item: ItemId, file: Orientation, old: SourceKey) {
        self.turned = Some(Turned {
            item,
            file_at: None,
            file,
            old,
            at: Instant::now(),
        });
    }

    pub fn discard(&mut self, item: ItemId) {
        self.kept.remove(&item);
        self.turned = None;
    }
}

/// The picture on screen with what was changed, and how its file is stored.
fn present(viewer: &ViewerState) -> Option<(ItemId, Edit, Orientation, SourceKey)> {
    let item = viewer.shown.filter(|_| viewer.has_picture())?;
    #[cfg(feature = "video")]
    if viewer.film.kind().is_some() {
        return None;
    }
    let stage = viewer.stage.borrow();
    let picture = stage.picture.as_ref()?;
    let edit = Edit {
        orient: stage.camera.view().orient,
        crop: viewer.parts.tools.crops.get(&item).copied(),
    };
    Some((item, edit, picture.orientation, picture.key.source))
}

/// The turn that leads from one orientation to the other.
fn turn_between(file: Orientation, now: Orientation) -> Orientation {
    let corners = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let leads = |turn: &Orientation| {
        let same = |&at: &[f32; 2]| file.to_stored(turn.to_stored(at)) == now.to_stored(at);
        corners.iter().all(same)
    };
    let mut all = (1..=8).map(Orientation::from_exif);
    all.find(leads).unwrap_or_default()
}

/// What was done, for the strip. `None` when the file has it already.
fn change(viewer: &ViewerState) -> Option<String> {
    let (item, edit, file, _) = present(viewer)?;
    let save = &viewer.parts.tools.save;
    if save.is_busy(item) || save.kept.get(&item) == Some(&edit) {
        return None;
    }
    if let Some(crop) = edit.crop {
        let size = crop.size();
        return Some(t!(
            "edit-cropped",
            width = size.width.to_string(),
            height = size.height.to_string()
        ));
    }
    Some(match turn_between(file, edit.orient) {
        Orientation::Normal => return None,
        Orientation::Rotate90 => t!("edit-turned-right"),
        Orientation::Rotate270 => t!("edit-turned-left"),
        Orientation::Rotate180 => t!("edit-turned-over"),
        Orientation::FlipH => t!("edit-flipped-across"),
        Orientation::FlipV => t!("edit-flipped-down"),
        Orientation::Transpose | Orientation::Transverse => t!("edit-turned-and-flipped"),
    })
}

/// In the set of the item. The window may have gone on to another one, where the same slot is
/// another file.
fn location(engine: &Engine, item: ItemId) -> Option<Location> {
    engine.snapshot(item.set)?.store.location(item.slot)
}

/// After a turn, so that it finds its file later.
pub(crate) fn turned(window: &mut WindowState, engine: &Engine) {
    if let Some(turned) = &mut window.viewer.parts.tools.save.turned {
        turned.file_at = location(engine, turned.item);
    }
}

/// Whether something would be lost with the picture on screen or with one before it.
pub(crate) fn is_unsaved(window: &WindowState) -> bool {
    let tools = &window.viewer.parts.tools;
    let is_kept = |(item, crop): (&ItemId, &Crop)| {
        let kept = tools.save.kept.get(item);
        kept.is_some_and(|edit| edit.crop == Some(*crop))
    };
    tools.crop.is_some()
        || !tools.crops.iter().all(is_kept)
        || !window.settings.image.auto_save_rotation && change(&window.viewer).is_some()
}

fn options(window: &WindowState) -> SaveOptions {
    let settings = &window.settings;
    SaveOptions {
        jpeg_quality: settings.image.jpeg_quality.clamp(1, 100) as u8,
        backup: settings.is_on("image.backup"),
        keep_date: settings.is_on("image.keep_dates"),
    }
}

/// `Ctrl+S`.
pub(crate) fn save(window: &mut WindowState, engine: &Engine) -> Outcome {
    let Some((item, edit, _, old)) = present(&window.viewer) else {
        return Outcome::Refused(NO_PICTURE);
    };
    if window.viewer.parts.tools.save.is_busy(item) {
        return Outcome::Done;
    }
    let Some(location) = location(engine, item) else {
        return Outcome::Refused(NO_PICTURE);
    };
    let is_plain = location.place == PlaceId::LOCAL && location.member.is_none();
    let own = location.path.as_local().filter(|_| is_plain);
    let is_pasted = own.is_some_and(clip::is_pasted);
    if change(&window.viewer).is_none() && !is_pasted {
        return Outcome::Refused(NOTHING);
    }
    match own.filter(|_| !is_pasted).map(Path::to_owned) {
        Some(file) => write_own(window, engine, (item, edit, old), location, file, false),
        None => save_as(window, engine),
    }
}

/// Into the file of the picture itself. `quietly` when nobody has asked for it.
fn write_own(
    window: &mut WindowState,
    engine: &Engine,
    (item, edit, old): (ItemId, Edit, SourceKey),
    location: Location,
    file: PathBuf,
    quietly: bool,
) -> Outcome {
    let page = window.viewer.pages.page_of(item);
    let original = engine.original(location, page);
    let options = options(window);
    let done = move |window: &mut AppWindow, result: io::Result<()>, file: PathBuf| {
        let state = &mut window.state;
        let save = &mut state.viewer.parts.tools.save;
        match result {
            Ok(()) => {
                if let Some(job) = save.jobs.get_mut(&item) {
                    job.done = Some(Instant::now());
                }
                save.written.push(file);
                state.viewer.controls.tell(t!("edit-saved"), Instant::now());
            }
            Err(error) => {
                save.jobs.remove(&item);
                if error.kind() == ErrorKind::Unsupported {
                    save.asks.set(!quietly);
                } else {
                    say_failed(&mut state.viewer, &error);
                }
            }
        }
    };
    let reply = Reply::to(window);
    let started = write(
        move || original.save(&edit, &file, &options).map(|()| file.clone()),
        move |result| {
            let (result, file) = match result {
                Ok(file) => (Ok(()), file),
                Err(error) => (Err(error), PathBuf::new()),
            };
            reply.send(move |window| done(window, result, file));
        },
    );
    if started {
        let save = &mut window.viewer.parts.tools.save;
        save.jobs.insert(item, Job { old, done: None });
        save.turned = None;
        window.dirty |= Dirty::CHROME;
        Outcome::Done
    } else {
        Outcome::Ignored
    }
}

fn say_failed(viewer: &mut ViewerState, error: &io::Error) {
    tracing::warn!(%error, "a picture was not saved");
    let text = match error.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => t!("edit-not-allowed"),
        ErrorKind::StorageFull => t!("edit-disk-full"),
        _ => t!("edit-save-failed"),
    };
    viewer.say(fm_ui::widgets::Notice::new(text));
}

fn has_extension(file: &Path, known: &[&str]) -> bool {
    let extension = file.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|name| known.iter().any(|one| name.eq_ignore_ascii_case(one)))
}

/// `Ctrl+Shift+S`: asks for a name with the dialog of the system, which also asks before another
/// file is replaced. The picture on screen stays as it is.
pub(crate) fn save_as(window: &mut WindowState, engine: &Engine) -> Outcome {
    let Some((item, edit, ..)) = present(&window.viewer) else {
        return Outcome::Refused(NO_PICTURE);
    };
    let Some(location) = location(engine, item) else {
        return Outcome::Refused(NO_PICTURE);
    };
    let old = PathBuf::from(location.path.to_string_lossy().into_owned());
    let old = location.path.as_local().map_or(old, Path::to_owned);
    let is_png = has_extension(&old, &PNG);
    let extension = if is_png { "png" } else { "jpg" };
    let stem = old.file_stem().unwrap_or_default().to_string_lossy();
    let mut dialog = AsyncFileDialog::new()
        .set_title(t!("cmd-edit-save-as"))
        .set_file_name(format!("{stem}.{extension}"));
    let is_here = location.place == PlaceId::LOCAL && location.member.is_none();
    if is_here
        && !clip::is_pasted(&old)
        && let Some(folder) = old.parent()
    {
        dialog = dialog.set_directory(folder);
    }
    dialog = if is_png {
        dialog.add_filter("PNG", &PNG).add_filter("JPEG", &JPEG)
    } else {
        dialog.add_filter("JPEG", &JPEG).add_filter("PNG", &PNG)
    };
    let answer = dialog.save_file();
    let page = window.viewer.pages.page_of(item);
    let original = engine.original(location, page);
    let options = options(window);
    let reply = Reply::to(window);
    let work = move || {
        let Some(chosen) = pollster::block_on(answer) else {
            return Ok(None);
        };
        // Quitting waits for this and does not wait for a dialog.
        let _busy = Busy::new();
        let mut file = chosen.path().to_owned();
        if !has_extension(&file, &JPEG) && !has_extension(&file, &PNG) {
            let mut name = file.file_name().unwrap_or_default().to_owned();
            name.push(format!(".{extension}"));
            file.set_file_name(name);
            // The dialog has asked about another name.
            if file.exists() {
                return Err(ErrorKind::AlreadyExists.into());
            }
        }
        original.save(&edit, &file, &options)?;
        Ok(Some(file))
    };
    let finish = move |result: io::Result<Option<PathBuf>>| {
        reply.send(move |window| {
            let viewer = &mut window.state.viewer;
            match result {
                Ok(None) => {}
                Ok(Some(file)) => {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    let text = t!("edit-saved-as", name = name.into_owned());
                    viewer.controls.tell(text, Instant::now());
                    let save = &mut viewer.parts.tools.save;
                    save.kept.insert(item, edit);
                    save.written.push(file);
                }
                Err(error) => say_failed(viewer, &error),
            }
        });
    };
    match spawn("save picture", move || finish(work())) {
        Ok(_) => Outcome::Done,
        Err(error) => {
            tracing::warn!(%error, "cannot save");
            Outcome::Ignored
        }
    }
}

/// Runs both on another thread. Quitting waits for the first.
fn write<T: 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
    then: impl FnOnce(io::Result<T>) + Send + 'static,
) -> bool {
    let busy = Busy::new();
    let started = spawn("save picture", move || {
        let result = work();
        drop(busy);
        then(result);
    });
    if let Err(error) = &started {
        tracing::warn!(%error, "cannot save");
    }
    started.is_ok()
}

static WRITING: Mutex<u32> = Mutex::new(0);
static WRITTEN: Condvar = Condvar::new();

/// A picture is being written as long as this lives, and the end of the program waits for it.
pub(crate) struct Busy(());

impl Busy {
    pub(crate) fn new() -> Self {
        *WRITING.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self(())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        *WRITING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        WRITTEN.notify_all();
    }
}

pub(crate) fn is_writing() -> bool {
    *WRITING.lock().unwrap_or_else(PoisonError::into_inner) > 0
}

/// At the end of the program. A file that takes longer keeps its old contents.
pub(crate) fn finish(wait: Duration) {
    let writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let result = WRITTEN.wait_timeout_while(writing, wait, |count| *count > 0);
    let (count, _) = result.unwrap_or_else(PoisonError::into_inner);
    if *count > 0 {
        tracing::warn!("a picture was not saved before the end");
    }
}

/// Once per frame.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    let save = &mut window.viewer.parts.tools.save;
    for file in save.written.drain(..) {
        cx.engine.file_saved(&Location {
            place: PlaceId::LOCAL,
            path: VPath::local(file),
            member: None,
        });
    }
    save.jobs.retain(|_, job| {
        job.done
            .is_none_or(|done| !wake.over(done, LISTED_AFTER, cx.now))
    });
    let Some(turned) = &save.turned else { return };
    if !window.settings.image.auto_save_rotation {
        return;
    }
    let is_here = window.focus == Some(turned.item);
    if is_here && !wake.over(turned.at, AUTO_AFTER, cx.now) || save.is_busy(turned.item) {
        return;
    }
    write_turn(window, cx.engine);
}

/// The window closes and does not wait for another turn.
pub(crate) fn closing(window: &mut WindowState, engine: &Engine) {
    if window.settings.image.auto_save_rotation {
        write_turn(window, engine);
    }
}

fn write_turn(window: &mut WindowState, engine: &Engine) {
    let viewer = &mut window.viewer;
    let Some(turned) = viewer.parts.tools.save.turned.take() else {
        return;
    };
    let orient = viewer.turns.get(&turned.item).copied();
    let has_crop =
        viewer.parts.tools.crops.contains_key(&turned.item) || viewer.parts.tools.crop.is_some();
    let Some(orient) = orient.filter(|orient| *orient != turned.file && !has_crop) else {
        return;
    };
    let Some(location) = turned.file_at else {
        return;
    };
    let is_plain = location.place == PlaceId::LOCAL && location.member.is_none();
    let file = location.path.as_local().filter(|_| is_plain);
    if let Some(file) = file
        .filter(|file| !clip::is_pasted(file))
        .map(Path::to_owned)
    {
        let edit = Edit { orient, crop: None };
        let change = (turned.item, edit, turned.old);
        write_own(window, engine, change, location, file, true);
    }
}

pub(super) fn show(ui: &Ui, area: Rect, viewer: &ViewerState, out: &mut ScreenOut) {
    if viewer.parts.tools.save.asks.replace(false) {
        out.commands.push(Command::new("edit.save_as"));
    }
    let Some(text) = change(viewer) else { return };
    egui::Area::new(Id::unique("unsaved changes"))
        .order(Order::Middle)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(area.center_top() + vec2(0.0, space::S12))
        .constrain_to(area)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            // The area remembers its width, and the next text may be longer.
            ui.set_max_width(area.width());
            plate(ui, space::S8, |ui| {
                ui.horizontal(|ui| {
                    ui.add(Text::new(&text));
                    ui.add_space(space::S8);
                    let save = t!("cmd-edit-save");
                    if ui
                        .add(Button::new(&save).kind(ControlKind::Primary))
                        .clicked()
                    {
                        out.commands.push(Command::new("edit.save"));
                    }
                    if ui.add(Button::new(&t!("edit-discard"))).clicked() {
                        out.commands.push(Command::new("edit.discard"));
                    }
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_named_after_what_the_user_did() {
        for file in (1..=8).map(Orientation::from_exif) {
            for turn in (1..=8).map(Orientation::from_exif) {
                let window = fm_gpu::Rect::new(0.0, 0.0, 9.0, 9.0);
                let size = fm_core::Size::new(3, 2);
                let mut view = fm_canvas::ViewTransform::fit(fm_canvas::FitMode::All, size, window);
                view.orient = file;
                view.turn(turn);
                assert_eq!(turn_between(file, view.orient), turn);
            }
        }
    }

    #[test]
    fn a_turn_reaches_its_own_file_after_the_folder_has_changed() {
        let folder = tempfile::tempdir().unwrap();
        let corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus/a.jpg");
        let file = folder.path().join("a.jpg");
        std::fs::copy(corpus, &file).unwrap();
        let config = fm_engine::EngineConfig {
            canvas: fm_core::Size::new(9, 9),
            cache_bytes: Some(1 << 20),
        };
        let engine = Engine::start(config, std::sync::Arc::new(|| ()));
        let mut window = WindowState::new(fm_core::ViewId(0), crate::state::Mode::Browser);
        let mut settings = fm_config::Settings::default();
        settings.image.auto_save_rotation = true;
        window.settings = settings.into();
        // The set of the item is closed, and the window shows another one.
        let item = ItemId {
            set: fm_core::SetId(1),
            slot: 0,
        };
        window.set = Some(fm_core::SetId(2));
        let at = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(&file),
            member: None,
        };
        let old = SourceKey::new(b"", &at, &fm_core::Version::default());
        let save = &mut window.viewer.parts.tools.save;
        save.turned(item, Orientation::Normal, old);
        save.turned.as_mut().unwrap().file_at = Some(at);
        window.viewer.turns.insert(item, Orientation::Rotate90);
        closing(&mut window, &engine);
        assert!(is_writing());
        finish(Duration::from_secs(60));
        assert!(!is_writing());
        assert_ne!(
            std::fs::read(&file).unwrap(),
            std::fs::read(corpus).unwrap()
        );
    }
}
