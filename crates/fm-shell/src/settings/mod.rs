//! The settings page. It lies over the browser or the viewer, which stay as they are below it, and
//! is made from the tables of `fm_config::schema`: a new setting appears without a line of code
//! here.
//!
//! A change goes through [`Request::Change`] to the event loop, which hands the new settings to
//! every window and to the file.

mod control;
mod gone;
mod keys;
mod page;
mod search;
mod storage;
pub(crate) mod usual;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use egui::Context;
use fm_config::schema::{self, SECTIONS, Setting, Store};
use fm_config::{Motion, Paths, SettingValue, Settings};
use fm_motion::MotionMode;
use fm_ui::t;
use fm_ui::widgets::Notice;
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::commands::{self, Command, CommandCx, Outcome, Request};
use crate::input::Heard;
use crate::redraw::Dirty;
use crate::startup::{Mailbox, Message, spawn};

pub(crate) use control::value_text;
pub(crate) use page::draw;

/// Changes that can be taken back while the page is open.
const UNDO: usize = 50;
/// The argument of `app.settings` that takes back the last change.
const TAKE_BACK: &str = "@undo";
const CHANGED: &str = "@changed";
const RESTART: &str = "@restart";
/// The page after those of the schema.
const ABOUT: usize = SECTIONS.len();

/// A new value for a setting.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub setting: &'static Setting,
    pub value: SettingValue,
}

pub(crate) type Values = HashMap<&'static str, SettingValue>;

/// The page of one window.
#[derive(Default)]
pub struct SettingsPage {
    is_open: bool,
    /// The place in the list at the left. Stays when the page closes.
    section: usize,
    search: String,
    /// The page was drawn since it was opened.
    is_shown: bool,
    /// The setting that a command has asked for, and since when it is on screen.
    target: Option<(&'static str, Option<Instant>)>,
    /// What each change has replaced, the newest last.
    undo: Vec<Request>,
    /// The slider that is being moved. Its way is one step for the undo.
    moving: Option<&'static str>,
    /// Texts that are being typed.
    drafts: HashMap<&'static str, String>,
    /// The entry of a list that is being typed, with its place when it was there before.
    entry: Option<(&'static str, Option<usize>, String)>,
    asks_reset: bool,
    keys: keys::KeyList,
    storage: storage::Storage,
    /// The disk was asked since the section was opened.
    is_counted: bool,
    picked: Picked,
    gone: gone::Gone,
    index: Option<search::Index>,
    /// For the event loop, after the pass.
    pub(crate) requests: Vec<Request>,
    /// Notices with what their button does, after the pass.
    pub(crate) said: Vec<(Notice, Command)>,
    #[cfg(feature = "automation")]
    script: Script,
}

/// What a script knows and wants of the page.
#[cfg(feature = "automation")]
#[derive(Default)]
struct Script {
    typed: std::cell::RefCell<Option<String>>,
    /// The middle of the controls on screen, in physical pixels.
    controls: HashMap<&'static str, [f32; 2]>,
    rows: usize,
}

impl SettingsPage {
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// At the section that was open last.
    pub fn open(&mut self) {
        self.is_open = true;
        self.is_shown = false;
    }

    /// Opens a section or shows a single setting. False when there is none with this name.
    fn open_at(&mut self, name: &str) -> bool {
        let at = SECTIONS.iter().position(|section| section.name == name);
        let place = at.map(|at| (at, None)).or_else(|| {
            let setting = schema::find(name)?;
            let mut sections = SECTIONS.iter();
            let at = sections.position(|section| section.settings.contains(setting))?;
            Some((at, Some((setting.key, None))))
        });
        let Some((section, target)) = place else {
            return false;
        };
        self.open();
        self.search.clear();
        self.section = section;
        self.target = target;
        true
    }

    pub fn close(&mut self) {
        // The section and the answer of an open dialog stay.
        *self = Self {
            section: self.section,
            picked: self.picked.clone(),
            requests: std::mem::take(&mut self.requests),
            said: std::mem::take(&mut self.said),
            ..Self::default()
        };
    }

    /// Asks for a new value and remembers the present one. `done` is false while a slider moves.
    fn change(
        &mut self,
        values: &Values,
        setting: &'static Setting,
        value: SettingValue,
        done: bool,
    ) {
        let goes_on = self.moving == Some(setting.key);
        self.moving = (!done).then_some(setting.key);
        let old = values.get(setting.key);
        if old == Some(&value) {
            return;
        }
        if !goes_on && let Some(old) = old {
            let value = old.clone();
            self.remember(Request::Change(vec![Change { setting, value }]));
        }
        self.requests
            .push(Request::Change(vec![Change { setting, value }]));
    }

    fn remember(&mut self, old: Request) {
        self.undo.push(old);
        if self.undo.len() > UNDO {
            self.undo.remove(0);
        }
    }

    /// Brings back the defaults and offers to undo it. `name` is what the notice calls them.
    fn reset(&mut self, values: &Values, settings: &[&'static Setting], name: &str) {
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for &setting in settings {
            let default = setting.default.value();
            if let Some(value) = values.get(setting.key).filter(|value| **value != default) {
                let value = value.clone();
                old.push(Change { setting, value });
                let value = default;
                new.push(Change { setting, value });
            }
        }
        if new.is_empty() {
            return;
        }
        let text = t!("settings-was-reset", name = name, count = new.len());
        let undo = Command {
            arg: Some(TAKE_BACK.into()),
            ..Command::new("app.settings")
        };
        self.drafts.clear();
        self.moving = None;
        self.said
            .push((Notice::new(text).action(t!("settings-undo")), undo));
        self.requests.push(Request::Change(new));
        self.remember(Request::Change(old));
    }

    /// Takes back the last change. The request goes to the loop with the next frame.
    fn take_back(&mut self) -> Option<Request> {
        self.drafts.clear();
        self.moving = None;
        self.undo.pop()
    }

    /// A key or a mouse button is waited for. It must not do anything else.
    pub(crate) fn listens(&self) -> bool {
        self.is_open && self.keys.listens()
    }

    /// The same for a mouse button anywhere in the window.
    pub(crate) fn hears_mouse(&self) -> bool {
        self.is_open && self.keys.is_waiting()
    }

    pub(crate) fn hear(&mut self, heard: Heard) {
        self.keys.hear(heard);
    }

    /// Types into the search.
    #[cfg(feature = "automation")]
    pub(crate) fn fill(&self, field: &str, text: &str) -> bool {
        let is_search = self.is_open && field == "search";
        if is_search {
            let text = text.trim_matches('"').to_owned();
            self.script.typed.replace(Some(text));
        }
        is_search
    }

    /// The middle of the control of a setting on screen, in physical pixels.
    #[cfg(feature = "automation")]
    pub(crate) fn control(&self, key: &str) -> Option<[f32; 2]> {
        self.script.controls.get(key).copied()
    }

    /// The button for another key of a command.
    #[cfg(feature = "automation")]
    pub(crate) fn key_button(&self, command: &str) -> Option<[f32; 2]> {
        self.keys.button(command)
    }

    /// Presses a button of the dialog about a key.
    #[cfg(feature = "automation")]
    pub(crate) fn press(&self, button: &str) -> bool {
        self.keys.press(button)
    }

    #[cfg(feature = "automation")]
    pub(crate) fn key_shown(&self) -> String {
        self.keys.shown()
    }

    /// The name of the open section, `search` or `closed`.
    #[cfg(feature = "automation")]
    pub(crate) fn name(&self) -> &'static str {
        if !self.is_open {
            return "closed";
        }
        if !self.search.is_empty() {
            return "search";
        }
        SECTIONS
            .get(self.section)
            .map_or("about", |section| section.name)
    }

    /// How many settings are listed.
    #[cfg(feature = "automation")]
    pub(crate) fn rows(&self) -> usize {
        self.script.rows
    }
}

/// `app.settings`: opens and closes the page. With the name of a section or the key of a setting it
/// opens there.
pub(crate) fn command(cx: &mut CommandCx<'_>) -> Outcome {
    cx.window.palette.close();
    let page = &mut cx.window.page;
    match cx.arg {
        Some(TAKE_BACK) => match page.take_back() {
            Some(request) => cx.requests.push(request),
            None => return Outcome::Ignored,
        },
        Some(name) => {
            if !page.open_at(name) {
                tracing::warn!(name, "there is no such setting");
                return Outcome::Ignored;
            }
        }
        None if page.is_open() => page.close(),
        None => page.open(),
    }
    #[cfg(feature = "video")]
    if cx.window.page.is_open() {
        // Music goes on, a film would run on unseen.
        let now = cx.window.viewer.film.playing();
        if now.runs && !now.is_sound {
            cx.commands.push(Command::new("playback.pause"));
        }
    }
    cx.window.dirty |= Dirty::all();
    Outcome::Done
}

/// `app.keys`: the list of keys. With a command it looks for this one.
pub(crate) fn show_keys(cx: &mut CommandCx<'_>) -> Outcome {
    let is_known = |name: &str| commands::parse(name).is_some();
    if cx.arg.is_some_and(|name| !is_known(name)) {
        return Outcome::Ignored;
    }
    let name = cx.arg.replace("input");
    let outcome = command(cx);
    cx.arg = name;
    cx.window.page.target = None;
    cx.window.page.keys.want(name);
    outcome
}

/// Whether a key belongs to the page and not to the commands.
pub(crate) fn takes_key(key: &Key, held: ModifiersState) -> bool {
    match key {
        Key::Named(
            NamedKey::Tab
            | NamedKey::Enter
            | NamedKey::Space
            | NamedKey::Escape
            | NamedKey::Backspace
            | NamedKey::Delete
            | NamedKey::Home
            | NamedKey::End
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::ArrowUp
            | NamedKey::ArrowDown
            | NamedKey::ArrowLeft
            | NamedKey::ArrowRight,
        ) => true,
        Key::Named(_) => false,
        // With AltGr people type.
        _ if held.alt_key() => true,
        _ if !held.control_key() && !held.super_key() => true,
        Key::Character(sign) => {
            let edits = ["a", "c", "f", "v", "x", "y", "z"];
            edits.contains(&&*sign.to_lowercase())
        }
        _ => true,
    }
}

/// The values on the page: those of `settings.toml` and those that the browser keeps.
pub(crate) fn values(settings: &Settings) -> Values {
    let mut values = settings.values();
    values.extend(usual::values());
    values
}

/// How things move, by the settings and the system.
pub(crate) fn motion(settings: &Settings) -> MotionMode {
    match settings.appearance.motion {
        Motion::System if fm_platform::reduces_motion() => MotionMode::Reduced,
        Motion::System | Motion::On => MotionMode::On,
        Motion::Reduced => MotionMode::Reduced,
        Motion::Off => MotionMode::Off,
    }
}

/// Writes the numbers of [`fm_core::tune`], for the code that does not see the settings.
pub(crate) fn tune(settings: &Settings) {
    let values = settings.values();
    for tune in fm_core::tune::ALL {
        let value = schema::find(tune.key).zip(values.get(tune.key));
        if let Some(number) = value.and_then(|(setting, value)| as_number(setting, value)) {
            tune.set(number);
        }
    }
}

fn as_number(setting: &Setting, value: &SettingValue) -> Option<f64> {
    match (setting.kind, value) {
        (_, SettingValue::On(on)) => Some(f64::from(u8::from(*on))),
        (_, SettingValue::Number(number)) => Some(*number),
        (schema::Kind::Choice(names, _), SettingValue::Text(name)) => {
            let at = names.iter().position(|one| one == name)?;
            Some(at as f64)
        }
        _ => None,
    }
}

/// Whether the program lets the user change it now.
fn is_free(setting: &Setting) -> bool {
    setting.wired || setting.store == Store::Settings
}

/// Files and folders from the dialog of the system.
#[derive(Clone, Default)]
struct Picked(Arc<Mutex<Vec<(&'static str, PathBuf)>>>);

impl Picked {
    fn ask(&self, ctx: &Context, key: &'static str, folder: bool) {
        let title = if folder {
            t!("settings-choose-folder")
        } else {
            t!("settings-choose-file")
        };
        let dialog = crate::dialog::file_dialog().set_title(title);
        // macOS wants the dialog to be made on this thread.
        let folders = folder.then(|| dialog.clone().pick_folder());
        let files = (!folder).then(|| dialog.pick_file());
        let (to, ctx) = (self.clone(), ctx.clone());
        let started = spawn("file dialog", move || {
            let answer = match (folders, files) {
                (Some(answer), _) => pollster::block_on(answer),
                (_, Some(answer)) => pollster::block_on(answer),
                _ => None,
            };
            if let Some(chosen) = answer {
                let mut to = to.0.lock().unwrap_or_else(PoisonError::into_inner);
                to.push((key, chosen.path().to_owned()));
                drop(to);
                ctx.request_repaint();
            }
        });
        if let Err(error) = started {
            tracing::error!(%error, "cannot wait for the file dialog");
        }
    }

    fn take(&self) -> Vec<(&'static str, PathBuf)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Opens `settings.toml` in the editor of the system, and makes it first when there is none.
pub(crate) fn show_file(paths: &Paths, mailbox: &Arc<Mailbox>) {
    let (paths, mailbox) = (paths.clone(), Arc::clone(mailbox));
    let started = spawn("settings file", move || {
        let shown = Settings::create_file(&paths).and_then(|file| {
            fm_platform::open_with::open(&file)
                .or_else(|_| fm_platform::open_with::reveal(&file, false))
        });
        if let Err(error) = shown {
            tracing::warn!(%error, "cannot open the settings file");
            let file = paths.config.join("settings.toml");
            let path = file.to_string_lossy().into_owned();
            mailbox.send(Message::Settings(vec![t!(
                "settings-not-opened",
                path = path
            )]));
        }
    });
    if let Err(error) = started {
        tracing::error!(%error, "cannot open the settings file");
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tune_tests {
    use super::*;

    /// The program begins with the numbers of `fm_core::tune`, before the file is read.
    #[test]
    fn the_tuned_numbers_are_those_of_the_schema() {
        for tune in fm_core::tune::ALL {
            let setting = schema::find(tune.key).unwrap();
            let usual = as_number(setting, &setting.default.value());
            assert_eq!(Some(tune.get()), usual, "{}", tune.key);
            assert!(setting.wired, "{} is in use", tune.key);
        }
    }

    #[test]
    fn a_changed_setting_reaches_the_code_below() {
        let mut settings = Settings::default();
        let setting = schema::find("browser.video_frame_at").unwrap();
        assert!(settings.set(setting, &SettingValue::Number(35.0)));
        tune(&settings);
        assert_eq!(fm_core::tune::VIDEO_FRAME_AT.get(), 35.0);
        tune(&Settings::default());
        assert_eq!(fm_core::tune::VIDEO_FRAME_AT.get(), 10.0);
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;
    use crate::commands::tests::Bench;
    use crate::state::Mode;

    fn command(arg: Option<&str>) -> Command {
        Command {
            arg: arg.map(Into::into),
            ..Command::new("app.settings")
        }
    }

    #[test]
    fn the_command_opens_closes_and_finds_a_place() {
        let mut bench = Bench::new(Mode::Browser);
        assert_eq!(bench.run(&command(None)), Outcome::Done);
        assert!(bench.window.page.is_open());
        assert_eq!(bench.run(&command(None)), Outcome::Done);
        assert!(!bench.window.page.is_open());
        assert_eq!(bench.run(&command(Some("viewer.fit"))), Outcome::Done);
        let page = &bench.window.page;
        assert_eq!(SECTIONS[page.section].name, "viewer");
        assert_eq!(page.target, Some(("viewer.fit", None)));
        assert_eq!(bench.run(&command(Some("viewer.no"))), Outcome::Ignored);
        assert_eq!(bench.run(&Command::new("window.back")), Outcome::Done);
        assert!(!bench.window.page.is_open());
    }

    #[test]
    fn a_change_and_a_reset_can_be_taken_back() {
        let mut page = SettingsPage::default();
        let mut values = values(&Settings::default());
        let names = schema::find("browser.names").unwrap();
        let ratings = schema::find("browser.ratings").unwrap();
        let off = SettingValue::On(false);
        page.change(&values, names, off.clone(), true);
        values.insert(names.key, off.clone());
        values.insert(ratings.key, off.clone());
        page.reset(&values, &[names, ratings], "Browser");
        assert_eq!((page.requests.len(), page.said.len()), (2, 1));
        let both = [names, ratings].map(|setting| Change {
            setting,
            value: off.clone(),
        });
        assert_eq!(page.take_back(), Some(Request::Change(both.to_vec())));
        let first = Change {
            setting: names,
            value: SettingValue::On(true),
        };
        assert_eq!(page.take_back(), Some(Request::Change(vec![first])));
        assert_eq!(page.take_back(), None);
        page.reset(&super::values(&Settings::default()), &[names], "Browser");
        assert_eq!(page.requests.len(), 2);
    }

    #[test]
    fn the_way_of_a_slider_is_one_step() {
        let mut page = SettingsPage::default();
        let mut values = values(&Settings::default());
        let step = schema::find("viewer.zoom_step").unwrap();
        for (value, done) in [(30.0, false), (40.0, false), (50.0, true)] {
            page.change(&values, step, SettingValue::Number(value), done);
            values.insert(step.key, SettingValue::Number(value));
        }
        assert_eq!((page.requests.len(), page.undo.len()), (3, 1));
    }

    #[test]
    fn keys_of_commands_stay_with_the_commands() {
        let sign = |sign: &str| Key::Character(sign.into());
        let (none, control) = (ModifiersState::empty(), ModifiersState::CONTROL);
        assert!(takes_key(&sign("a"), none));
        assert!(takes_key(&sign("z"), control));
        assert!(!takes_key(&sign(","), control));
        assert!(!takes_key(&Key::Named(NamedKey::F12), none));
        assert!(takes_key(&Key::Named(NamedKey::Escape), none));
    }
}
