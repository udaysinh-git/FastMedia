//! The palette: one key opens a field that finds every command, setting and place by name,
//! `docs/research/10-settings.md`, section 6. The keyboard alone is enough for all of it. No file
//! is read while the user types, and the servers are only asked for a text that begins with `?`.

mod files;
pub(crate) mod find;
mod index;
mod servers;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use egui::Context;
use fm_config::schema::{Kind, Setting};
use fm_config::{Protocol, SettingValue};
use fm_core::{GridSource as _, ItemId, SetSnapshot};
use fm_engine::{Engine, Servers};
use fm_ui::palette::{Palette, PaletteAct, PaletteRow, PaletteTexts, RowEnd};
use fm_ui::widgets::{Notice, key_name};
use fm_ui::{t, text};

use crate::commands::{
    self, Command, CommandCx, CommandState, Contexts, NOT_YET, Outcome, Request, StateCx, choices,
};
use crate::input::Keymap;
use crate::redraw::Dirty;
use crate::settings::{self, Change, Values, value_text};
use crate::state::{Mode, WindowState};
use crate::window::AppWindow;
use crate::{browser, keep, places};
use files::Files;
use find::{Rank, Typed};
use index::{Target, index, names};

pub(crate) use index::warm_up;

/// Commands that the file remembers.
const REMEMBERED: usize = 20;
/// Commands of an empty field: those that were used last, then those of the kind of media.
const RECENT: usize = 5;
const OF_MEDIA: usize = 5;
/// Nobody scrolls further.
const MOST: usize = 100;

/// The palette of one window.
#[derive(Default)]
pub struct WindowPalette {
    is_open: bool,
    field: Palette,
    level: Option<Level>,
    facts: Facts,
    /// What `hits` were found for.
    known: Option<(String, Contexts)>,
    hits: Vec<Hit>,
    files: Files,
    hunt: servers::Hunt,
    servers: Option<Servers>,
    chosen: Vec<Chosen>,
    requests: Vec<Request>,
}

/// Whose choices are listed.
#[derive(Clone, Copy)]
enum Level {
    Command(&'static str),
    Setting(&'static Setting),
}

/// What the rows need to know of the window, read before each pass.
#[derive(Default)]
struct Facts {
    contexts: Contexts,
    states: HashMap<&'static str, CommandState>,
    keymap: Option<Arc<Keymap>>,
    values: Values,
    set: Option<Arc<SetSnapshot>>,
}

#[derive(Clone, Debug)]
enum Aim {
    Command(Command),
    Parent(&'static str),
    Setting(&'static Setting),
    SetTo(&'static Setting, &'static str),
    Place(PathBuf),
    Item(ItemId),
    /// Counted from 0.
    Position(usize),
}

struct Hit {
    aim: Aim,
    title: String,
    lit: Vec<Range<usize>>,
    place: Option<String>,
    line: bool,
}

/// For the window, after the pass.
enum Chosen {
    Run(Command),
    Open(ItemId),
    GoTo(usize),
}

/// `app.palette`
pub(crate) fn command(cx: &mut CommandCx<'_>) -> Outcome {
    let palette = &mut cx.window.palette;
    if palette.is_open && cx.arg.is_none() {
        palette.close();
    } else {
        palette.open(cx.arg.unwrap_or_default());
    }
    cx.window.dirty |= Dirty::CHROME;
    Outcome::Done
}

impl WindowPalette {
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub(crate) fn open(&mut self, text: &str) {
        self.is_open = true;
        self.level = None;
        self.known = None;
        self.field.renew(text);
    }

    /// Returns whether it was open.
    pub(crate) fn close(&mut self) -> bool {
        self.known = None;
        self.hits.clear();
        self.hunt = servers::Hunt::default();
        self.facts = Facts::default();
        std::mem::take(&mut self.is_open)
    }

    fn go(&mut self, level: Option<Level>) {
        self.level = level;
        self.known = None;
        self.field.renew("");
    }

    /// Reads the window. The states of the commands are those of this moment.
    pub(crate) fn prepare(
        &mut self,
        window: &WindowState,
        engine: &Engine,
        contexts: Contexts,
        keymap: Arc<Keymap>,
    ) {
        if !self.is_open {
            return;
        }
        self.servers = Some(engine.servers());
        let cx = StateCx { engine, window };
        let set = match window.mode {
            Mode::Browser => browser::current(window, engine),
            _ => window.set.and_then(|set| engine.snapshot(set)),
        };
        self.facts = Facts {
            contexts: contexts | sounding(window),
            states: commands::all()
                .map(|def| (def.name, (def.state)(&cx)))
                .collect(),
            keymap: Some(keymap),
            values: settings::values(&window.settings),
            set,
        };
    }

    /// Runs inside a pass of egui, over everything else.
    pub(crate) fn draw(&mut self, ctx: &Context) {
        if !self.is_open {
            return;
        }
        let known = (self.field.text.clone(), self.facts.contexts);
        if self.known.as_ref() != Some(&known) {
            if let Some(hits) = self.find(&known.0, ctx) {
                self.hits = hits;
            }
            self.known = Some(known);
            match self.hunted() {
                Some(text) => {
                    let text = text.to_owned();
                    self.hunt.ask(&text, ctx);
                    self.hits = self.hunt.hits();
                }
                None => self.hunt = servers::Hunt::default(),
            }
        } else if self.is_naming()
            && let Some(names) = self.files.answer()
        {
            self.hits = names.into_iter().map(of_name).collect();
        }
        if self.hunted().is_some() && self.hunt.go_on(self.servers.as_ref(), ctx) {
            self.hits = self.hunt.hits();
        }
        let rows: Vec<_> = self.hits.iter().map(|hit| self.facts.row(hit)).collect();
        let parent = self.level.map(|level| match level {
            Level::Command(name) => text::format(&commands::title_id(name), &[]),
            Level::Setting(setting) => text::format(&setting.text_id(), &[]),
        });
        let typed = self.field.text.trim();
        let nothing = match typed {
            _ if self.hunt.is_going_on() => t!("palette-searching"),
            "?" => t!("palette-servers-hint"),
            "" | "@" | "/" => t!("palette-nothing-here"),
            _ if typed.starts_with(':') => t!("palette-no-number"),
            typed => t!("palette-nothing", text = typed),
        };
        let hint = if parent.is_some() {
            t!("palette-choices-hint")
        } else {
            t!("palette-hint")
        };
        let texts = PaletteTexts {
            name: &t!("palette-name"),
            hint: &hint,
            parent: parent.as_deref(),
            nothing: &nothing,
            count: &t!("palette-count", count = rows.len()),
        };
        let (act, changed) = self.field.show(ctx, texts, &rows);
        if changed {
            // The next pass of this frame shows the rows for the new text.
            ctx.request_discard("the palette has other rows");
        }
        if let Some(act) = act.filter(|_| !changed) {
            self.act(act);
            ctx.request_repaint();
        }
        if !self.is_open {
            ctx.memory_mut(|memory| memory.surrender_focus(Palette::field()));
        }
    }

    /// What to look for on all servers.
    fn hunted(&self) -> Option<&str> {
        let text = self.field.text.trim_start();
        text.strip_prefix('?').filter(|_| self.level.is_none())
    }

    fn is_naming(&self) -> bool {
        self.level.is_none() && self.field.text.starts_with('/')
    }

    fn act(&mut self, act: PaletteAct) {
        let (row, stays) = match act {
            PaletteAct::Run { row, stays } => (row, stays),
            PaletteAct::Into(row) => (row, true),
            PaletteAct::Out => {
                if self.level.is_some() {
                    self.go(None);
                }
                return;
            }
            PaletteAct::Close => {
                self.close();
                return;
            }
            PaletteAct::Keys(row) => {
                let command = match self.hits.get(row).map(|hit| &hit.aim) {
                    Some(Aim::Command(command)) => command.to_string(),
                    Some(Aim::Parent(name)) => (*name).to_owned(),
                    _ => return,
                };
                self.close();
                let keys = choices::with("app.keys", &command);
                self.chosen.push(Chosen::Run(keys));
                return;
            }
        };
        let Some(aim) = self.hits.get(row).map(|hit| hit.aim.clone()) else {
            return;
        };
        if self.facts.reason(&aim).is_some() {
            return;
        }
        let (chosen, keeps) = match aim {
            Aim::Parent(name) => return self.go(Some(Level::Command(name))),
            Aim::Setting(setting) if !names(setting).is_empty() && setting.wired => {
                return self.go(Some(Level::Setting(setting)));
            }
            Aim::Setting(setting) => match self.facts.values.get(setting.key) {
                // Whoever flips one wants to see it, and maybe back again.
                Some(SettingValue::On(on)) if setting.wired => {
                    let value = SettingValue::On(!on);
                    self.requests
                        .push(Request::Change(vec![Change { setting, value }]));
                    return;
                }
                // The page has the control for it.
                _ => (
                    Chosen::Run(choices::with("app.settings", setting.key)),
                    false,
                ),
            },
            Aim::SetTo(setting, name) => {
                let value = SettingValue::Text(name.to_owned());
                self.requests
                    .push(Request::Change(vec![Change { setting, value }]));
                if !stays {
                    self.close();
                }
                return;
            }
            Aim::Command(command) => {
                if self.facts.values.get("general.history") != Some(&SettingValue::On(false)) {
                    remember(&command);
                }
                (Chosen::Run(command), stays)
            }
            Aim::Place(path) => {
                let path = path.to_string_lossy();
                (Chosen::Run(choices::with("places.open", &path)), false)
            }
            Aim::Item(item) => (Chosen::Open(item), stays),
            Aim::Position(index) => (Chosen::GoTo(index), stays),
        };
        if !keeps {
            self.close();
        }
        self.chosen.push(chosen);
    }

    /// `None` when the answer comes later.
    fn find(&self, text: &str, ctx: &Context) -> Option<Vec<Hit>> {
        let text = text.trim_start();
        if let Some(level) = self.level {
            return Some(choices_of(level, &Typed::new(text)));
        }
        let mut signs = text.chars();
        match signs.next() {
            None => Some(self.facts.usual()),
            Some('@') => Some(find_places(&Typed::new(signs.as_str()), true)),
            Some('/') => {
                let Some(set) = &self.facts.set else {
                    return Some(Vec::new());
                };
                let names = self.files.ask(set, signs.as_str(), ctx)?;
                Some(names.into_iter().map(of_name).collect())
            }
            // `hunt` has them.
            Some('?') => Some(Vec::new()),
            Some(':') => Some(self.facts.position(signs.as_str()).into_iter().collect()),
            Some(_) => Some(self.facts.search(&Typed::new(text))),
        }
    }

    /// `closed`, or the title of the chosen row with what stands at its right.
    #[cfg(feature = "automation")]
    pub(crate) fn shown(&self) -> String {
        if !self.is_open {
            return "closed".into();
        }
        let Some(hit) = self.hits.get(self.field.chosen) else {
            return "nothing".into();
        };
        let row = self.facts.row(hit);
        match row.end {
            RowEnd::Key(end) | RowEnd::Value(end) | RowEnd::Reason(end) => {
                format!("{}, {end}", row.title)
            }
            RowEnd::Nothing => row.title,
        }
    }
}

impl Facts {
    /// Whether the command belongs to this screen.
    fn is_here(&self, command: &Command) -> bool {
        let def = commands::find(command.id.0);
        def.is_some_and(|def| def.contexts.intersects(self.contexts))
    }

    fn is_planned(&self, name: &str) -> bool {
        self.states.get(name) == Some(&CommandState::Disabled(NOT_YET))
    }

    /// Why it cannot run now.
    fn reason(&self, aim: &Aim) -> Option<String> {
        let name = match aim {
            Aim::Command(command) => command.id.0,
            Aim::Parent(name) => name,
            _ => return None,
        };
        match self.states.get(name) {
            Some(CommandState::Disabled(NOT_YET)) => return Some(t!("palette-planned")),
            Some(CommandState::Disabled(reason)) => return Some(reason.text()),
            _ => {}
        }
        if self.is_here(&Command::new(commands::find(name)?.name)) {
            return None;
        }
        let context = commands::find(name)?.contexts.iter().next()?;
        Some(only(context))
    }

    fn row(&self, hit: &Hit) -> PaletteRow {
        let reason = self.reason(&hit.aim);
        let is_off = reason.is_some();
        let end = match (&hit.aim, reason) {
            (_, Some(reason)) => RowEnd::Reason(reason),
            (Aim::Command(command), None) => {
                let keymap = self.keymap.as_ref();
                let key = keymap.and_then(|map| map.key_in(command, self.contexts));
                key.map_or(RowEnd::Nothing, |key| {
                    RowEnd::Key(key_name(&key.to_string()))
                })
            }
            (Aim::Setting(setting), None) => {
                let value = self.values.get(setting.key);
                value.map_or(RowEnd::Nothing, |value| {
                    RowEnd::Value(value_text(setting, value))
                })
            }
            (Aim::Position(_), None) => match &self.set {
                Some(set) => RowEnd::Value(t!("palette-of", total = set.len())),
                None => RowEnd::Nothing,
            },
            _ => RowEnd::Nothing,
        };
        let checked = match &hit.aim {
            Aim::Command(command) if command.arg.is_none() => {
                self.states.get(command.id.0) == Some(&CommandState::Checked(true))
            }
            Aim::SetTo(setting, name) => {
                let value = SettingValue::Text((*name).to_owned());
                self.values.get(setting.key) == Some(&value)
            }
            _ => false,
        };
        let opens = match &hit.aim {
            Aim::Parent(_) => !is_off,
            Aim::Setting(setting) => setting.wired && !names(setting).is_empty(),
            _ => false,
        };
        PaletteRow {
            opens,
            title: hit.title.clone(),
            lit: hit.lit.clone(),
            place: hit.place.clone(),
            end,
            checked,
            is_off,
            line: hit.line,
        }
    }

    /// For an empty field: what was used last, then what belongs to this screen.
    fn usual(&self) -> Vec<Hit> {
        let can_run = |command: &Command| self.reason(&Aim::Command(command.clone())).is_none();
        let recent = remembered().into_iter().filter(can_run).take(RECENT);
        let recent: Vec<Command> = recent.collect();
        let mut hits: Vec<Hit> = recent.iter().cloned().map(of_command).collect();
        let is_recent = |target: &Target| matches!(target, Target::Command(command) if recent.contains(command));
        // The specific contexts come first, and only a few of each kind of media.
        let screens = Contexts::VIEWER | Contexts::BROWSER;
        let rest = [
            (self.contexts - screens - Contexts::EVERYWHERE, OF_MEDIA),
            (self.contexts & screens, usize::MAX),
            (self.contexts & Contexts::EVERYWHERE, usize::MAX),
        ];
        let mut begins = !hits.is_empty();
        let mut seen: Vec<usize> = Vec::new();
        for (contexts, most) in rest {
            let entries = index().iter().enumerate();
            let entries = entries.filter(|(_, entry)| {
                let is_one = match &entry.target {
                    Target::Command(command) => command.arg.is_none(),
                    Target::Parent(_) => true,
                    Target::Setting(_) => false,
                };
                let def = entry.def;
                is_one && def.is_some_and(|def| def.contexts.intersects(contexts))
            });
            let mut left = most;
            for (at, entry) in entries {
                let hit = of_entry(entry, Vec::new());
                let is_off = self.reason(&hit.aim).is_some();
                if left == 0 || is_off || seen.contains(&at) || is_recent(&entry.target) {
                    continue;
                }
                seen.push(at);
                left -= 1;
                let line = std::mem::take(&mut begins);
                hits.push(Hit { line, ..hit });
            }
        }
        hits
    }

    /// Commands of this screen, settings, places, then commands of other screens, and those that
    /// are not built at the very end. Loose finds come after all others.
    fn search(&self, typed: &Typed) -> Vec<Hit> {
        if typed.is_empty() {
            return Vec::new();
        }
        let recent = remembered();
        let mut found = Vec::new();
        for (order, entry) in index().iter().enumerate() {
            // Its choices stand in the list themselves.
            if matches!(entry.target, Target::Parent(_)) {
                continue;
            }
            let Some(hit) = entry.folded.find(typed, Some(&entry.others)) else {
                continue;
            };
            let (group, is_off, is_planned, used) = match &entry.target {
                Target::Command(command) => {
                    let is_here = self.is_here(command);
                    let used = recent.iter().position(|one| one == command);
                    let reason = self.reason(&Aim::Command(command.clone()));
                    let group = if is_here { 0 } else { 3 };
                    (
                        group,
                        reason.is_some(),
                        self.is_planned(command.id.0),
                        used.unwrap_or(REMEMBERED),
                    )
                }
                _ => (1, false, false, REMEMBERED),
            };
            let is_loose = hit.rank.0 == Rank::Letters;
            // The whole title is what was meant, wherever it works.
            let is_part = hit.rank.0 != Rank::Whole;
            let key = (
                is_planned, is_loose, is_part, group, is_off, hit.rank, used, order,
            );
            found.push((key, of_entry(entry, hit.lit)));
        }
        for (order, (rank, hit)) in ranked_places(typed, false).into_iter().enumerate() {
            let is_loose = rank.0 == Rank::Letters;
            let is_part = rank.0 != Rank::Whole;
            let key = (false, is_loose, is_part, 2, false, rank, REMEMBERED, order);
            found.push((key, hit));
        }
        found.sort_by_key(|(key, _)| *key);
        found.into_iter().map(|(_, hit)| hit).take(MOST).collect()
    }

    fn position(&self, typed: &str) -> Option<Hit> {
        let number: usize = typed.trim().parse().ok()?;
        let len = self.set.as_ref()?.len();
        let index = number.checked_sub(1).filter(|index| *index < len)?;
        Some(Hit {
            aim: Aim::Position(index),
            title: t!("palette-go-to-item", number = number),
            lit: Vec::new(),
            place: None,
            line: false,
        })
    }
}

/// Music goes on while the browser is on screen, so its commands work there too.
fn sounding(window: &WindowState) -> Contexts {
    #[cfg(feature = "video")]
    if window.viewer.film.playing().any {
        return Contexts::PLAYBACK;
    }
    let _ = window;
    Contexts::empty()
}

/// Where a command works.
fn only(context: Contexts) -> String {
    let name = match context {
        Contexts::TOOL => "tool",
        Contexts::SLIDESHOW => "slideshow",
        Contexts::COMPARE => "compare",
        Contexts::MODEL => "model",
        Contexts::PANORAMA => "panorama",
        Contexts::PLAYBACK => "playback",
        Contexts::DOCUMENT => "document",
        Contexts::IMAGE => "image",
        Contexts::VIEWER => "viewer",
        Contexts::BROWSER => "browser",
        _ => "everywhere",
    };
    text::format(&format!("palette-only-{name}"), &[])
}

fn of_command(command: Command) -> Hit {
    Hit {
        title: choices::title(&command),
        aim: Aim::Command(command),
        lit: Vec::new(),
        place: None,
        line: false,
    }
}

fn of_entry(entry: &index::Entry, lit: Vec<Range<usize>>) -> Hit {
    let (aim, place) = match &entry.target {
        Target::Command(command) => (Aim::Command(command.clone()), None),
        Target::Parent(name) => (Aim::Parent(name), None),
        Target::Setting(setting) => (Aim::Setting(setting), Some(section_of(setting))),
    };
    Hit {
        aim,
        title: entry.title.clone(),
        lit,
        place,
        line: false,
    }
}

/// Where the setting stands on its page.
fn section_of(setting: &Setting) -> String {
    let mut sections = fm_config::schema::SECTIONS.iter();
    let section = sections.find(|section| section.settings.contains(setting));
    let section = section.map(|section| format!("set-section-{}", section.name));
    let name = section.map(|id| text::format(&id, &[]));
    let setting = t!("palette-setting");
    name.map_or(setting.clone(), |name| format!("{setting}, {name}"))
}

fn of_name(name: files::Name) -> Hit {
    Hit {
        aim: Aim::Item(name.item),
        title: name.name,
        lit: name.lit,
        place: None,
        line: false,
    }
}

fn choices_of(level: Level, typed: &Typed) -> Vec<Hit> {
    let all: Vec<(Aim, String)> = match level {
        Level::Command(name) => {
            let choices = choices::of(name).map_or(&[][..], |choices| choices.args);
            let commands = choices.iter().map(|arg| choices::with(name, arg));
            commands
                .map(|command| {
                    let title = choices::title(&command);
                    (Aim::Command(command), title)
                })
                .collect()
        }
        Level::Setting(setting) => {
            let names = match setting.kind {
                Kind::Choice(names, _) => names,
                _ => &[],
            };
            let titles = names.iter().map(|name| {
                let title = text::format(&setting.choice_id(name), &[]);
                (Aim::SetTo(setting, name), title)
            });
            titles.collect()
        }
    };
    all.into_iter()
        .filter_map(|(aim, title)| {
            let lit = if typed.is_empty() {
                Vec::new()
            } else {
                find::Folded::new(&title).find(typed, None)?.lit
            };
            Some(Hit {
                aim,
                title,
                lit,
                place: None,
                line: false,
            })
        })
        .collect()
}

fn find_places(typed: &Typed, all: bool) -> Vec<Hit> {
    let mut found = ranked_places(typed, all);
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, hit)| hit).collect()
}

/// Folders of this computer, servers, pinned folders and the last ones. `all` also lists them for
/// an empty text.
fn ranked_places(typed: &Typed, all: bool) -> Vec<((Rank, u32), Hit)> {
    let mut places: Vec<(String, PathBuf, Option<String>)> = Vec::new();
    for local in places::local().iter() {
        places.push((local.name(), local.path.clone(), None));
    }
    for saved in places::saved().iter() {
        let kind = protocol(saved.protocol).to_owned();
        places.push((saved.to_string(), places::first_folder(saved), Some(kind)));
    }
    let (pins, recent) = keep::read(|state| (state.pins.0.clone(), state.recent.0.clone()));
    for path in pins.into_iter().chain(recent).flatten() {
        let path = PathBuf::from(path);
        let trail = places::trail(&path);
        if let Some((name, _)) = trail.into_iter().next() {
            places.push((name, path.clone(), Some(shown_path(&path))));
        }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut hits = Vec::new();
    for (title, path, place) in places {
        if seen.contains(&path) {
            continue;
        }
        seen.push(path.clone());
        let others = find::Folded::new(place.as_deref().unwrap_or_default());
        let found = if typed.is_empty() {
            all.then(|| ((Rank::Start, 0), Vec::new()))
        } else {
            let found = find::Folded::new(&title).find(typed, Some(&others));
            found.map(|found| (found.rank, found.lit))
        };
        if let Some((rank, lit)) = found {
            let hit = Hit {
                aim: Aim::Place(path),
                title,
                lit,
                place,
                line: false,
            };
            hits.push((rank, hit));
        }
    }
    hits
}

fn protocol(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Copyparty | Protocol::Copypartys => "copyparty",
        Protocol::Sftp => "SFTP",
        Protocol::Webdav | Protocol::Webdavs => "WebDAV",
        Protocol::Smb => "SMB",
        Protocol::S3 | Protocol::S3s => "S3",
        Protocol::Rclone => "rclone",
        Protocol::Ftp | Protocol::Ftps => "FTP",
    }
}

/// The end of a long one says more than its start.
fn shown_path(path: &Path) -> String {
    const LONGEST: usize = 48;
    let text = path.to_string_lossy();
    let len = text.chars().count();
    if len <= LONGEST {
        return text.into_owned();
    }
    let end: String = text.chars().skip(len + 1 - LONGEST).collect();
    format!("\u{2026}{end}")
}

/// Those that still exist, the newest first.
fn remembered() -> Vec<Command> {
    let list = keep::read(|state| state.commands.0.clone()).unwrap_or_default();
    list.iter()
        .filter_map(|text| commands::parse(text))
        .collect()
}

fn remember(command: &Command) {
    let text = command.to_string();
    keep::change(|state| {
        let list = state.commands.0.get_or_insert_default();
        list.retain(|known| *known != text);
        list.insert(0, text);
        list.truncate(REMEMBERED);
    });
}

impl AppWindow {
    /// Does what was chosen in the last pass.
    pub(crate) fn serve_palette(&mut self, engine: &Engine, now: Instant) {
        let palette = &mut self.state.palette;
        self.requests.append(&mut palette.requests);
        for chosen in std::mem::take(&mut palette.chosen) {
            let command = match chosen {
                Chosen::Run(command) => command,
                Chosen::Open(item) => {
                    if self.state.mode != Mode::Browser {
                        let set = self.state.set.and_then(|set| engine.snapshot(set));
                        let Some(index) = set.and_then(|set| set.index_of(item)) else {
                            continue;
                        };
                        choices::with("nav.go_to", &index.to_string())
                    } else if select(&mut self.state, engine, item) {
                        Command::new("browse.open")
                    } else {
                        continue;
                    }
                }
                Chosen::GoTo(index) => {
                    if self.state.mode == Mode::Browser {
                        let set = browser::current(&self.state, engine);
                        if let Some(item) = set.and_then(|set| set.item_at(index)) {
                            select(&mut self.state, engine, item);
                        }
                        continue;
                    }
                    choices::with("nav.go_to", &index.to_string())
                }
            };
            let outcome = self.run(engine, vec![command.clone()], now);
            if outcome == Outcome::Ignored {
                let name = choices::title(&command);
                let notice = Notice::new(t!("palette-does-nothing", name = name));
                self.state.viewer.say(notice);
            }
            self.state.dirty |= Dirty::CHROME;
        }
    }
}

/// Chooses an item of the grid and brings it on screen.
fn select(window: &mut WindowState, engine: &Engine, item: ItemId) -> bool {
    let set = browser::current(window, engine);
    let Some(index) = set.and_then(|set| set.index_of(item)) else {
        return false;
    };
    window.focus = Some(item);
    window.browser.moved();
    window.browser.grid.selection.only(item);
    window.browser.grid.reveal(index);
    window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    true
}
