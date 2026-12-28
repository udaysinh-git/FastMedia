//! The list of keys below the rows of "Keyboard and mouse", and the dialog that waits for a new
//! one. `docs/research/10-settings.md`, section 5.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Context, Id, Key, Layout, Modifiers, Rect, Role, Sense, Stroke, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use fm_config::Keys;
use fm_ui::theme::{ControlKind, TextStyle, icon, size, space};
use fm_ui::widgets::{
    Button, Captured, Dialog, DialogButton, IconButton, KeyCap, KeyCapAction, KeyCapture, Menu,
    MenuEntry, Notice, SearchField, Select, Text, check, key_name,
};
use fm_ui::{t, text};

use super::{SettingsPage, TAKE_BACK};
use crate::commands::{self, Command, Contexts, Request, choices};
use crate::input::{Chord, Heard, Keymap, Mods, Trigger, edit, keymap};
use crate::palette::find::{Folded, Typed};
use crate::screen::ScreenCx;

const ROW: f32 = 32.0;
const CAP: f32 = 24.0;
/// The name of the context, when there is room for it.
const WHERE: f32 = 128.0;
const WHERE_FROM: f32 = 560.0;
/// Of both icons at the end of a row.
const ENDS: f32 = 2.0 * size::STRIP_BUTTON;
/// Rows beyond the visible ones, so that Tab can go on.
const MORE: f32 = 2.0 * ROW;
/// The system has kept a key for itself when none has come for this long.
const NO_KEY: Duration = Duration::from_secs(3);
/// Whoever takes the last key of one of these has to know another way.
const NEEDED: [&str; 3] = ["app.settings", "app.palette", "window.back"];

/// What the menu above the list shows, before the contexts.
const ALL: usize = 0;
const OWN: usize = 1;
const CONFLICTS: usize = 2;
const WITHOUT: usize = 3;
const FILTERS: usize = 4;

/// The list of one page.
#[derive(Default)]
pub(super) struct KeyList {
    typed: String,
    filter: usize,
    /// "Press a key" waits.
    is_listening: bool,
    /// What the key that was pressed can mean.
    pressed: Option<Heard>,
    /// From the router, for the next pass.
    heard: Option<Heard>,
    capture: Option<Capture>,
    rows: Vec<Row>,
    /// Lines of the file that do nothing.
    lost: Vec<edit::Lost>,
    /// What the rows were made from.
    known: Option<Arc<Keymap>>,
    /// A command has asked for the list.
    is_wanted: bool,
    #[cfg(feature = "automation")]
    script: Script,
}

#[cfg(feature = "automation")]
#[derive(Default)]
struct Script {
    /// The middle of the last thing in each row on screen, in physical pixels.
    buttons: std::collections::HashMap<String, [f32; 2]>,
    pressed: std::cell::RefCell<Option<String>>,
}

/// A command in one context.
struct Row {
    command: Command,
    context: Contexts,
    title: String,
    caps: Vec<Cap>,
    /// Its keys are not the default ones.
    is_changed: bool,
    folded: Folded,
    others: Folded,
}

struct Cap {
    chord: Chord,
    text: String,
    is_own: bool,
    /// The same key has another command in this context.
    is_wrong: bool,
}

/// The open dialog.
struct Capture {
    command: Command,
    context: Contexts,
    title: String,
    /// The key that is replaced.
    old: Option<Chord>,
    got: Option<Heard>,
    by_place: bool,
    /// Passes that may still give the focus to the box. The press that opens the dialog takes it
    /// away again after the first one.
    tries: u8,
    listens: bool,
    since: Instant,
    /// The box that waits.
    field: Option<Id>,
}

/// What the new key would do to others.
#[derive(Default)]
struct Trouble {
    /// `The key already does this in the same context.`
    same: Vec<(Contexts, Chord, Vec<String>)>,
    others: Vec<(Contexts, Chord, Vec<String>)>,
    /// Both commands on the key, when that works.
    both: Option<(Chord, Vec<String>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Set,
    Replace,
    Both,
    Cancel,
}

#[derive(Clone, Copy, PartialEq)]
enum Other {
    Esc,
    Click,
}

impl KeyList {
    /// Every key belongs to the list, whatever it means elsewhere.
    pub fn listens(&self) -> bool {
        self.is_listening || self.capture.as_ref().is_some_and(|capture| capture.listens)
    }

    /// Esc and the letters do not belong to the page.
    pub fn is_busy(&self) -> bool {
        self.is_listening || self.capture.is_some()
    }

    pub fn hear(&mut self, heard: Heard) {
        self.heard = Some(heard);
    }

    /// "Press a key" waits, and not the dialog.
    pub fn is_waiting(&self) -> bool {
        self.is_listening
    }

    pub fn stop(&mut self) {
        self.is_listening = false;
    }

    /// With the name of a command it shows this one.
    pub fn want(&mut self, command: Option<&str>) {
        let command = command.and_then(commands::parse);
        self.typed = command
            .map(|command| choices::title(&command))
            .unwrap_or_default();
        self.filter = ALL;
        self.pressed = None;
        self.is_wanted = true;
    }

    pub fn is_wanted(&self) -> bool {
        self.is_wanted
    }

    fn refresh(&mut self) -> Arc<Keymap> {
        let map = Keymap::current();
        let is_known = |known: &Arc<Keymap>| Arc::ptr_eq(known, &map);
        if !self.known.as_ref().is_some_and(is_known) {
            self.rows = rows(&map);
            self.lost = edit::lost(map.keys());
            self.known = Some(Arc::clone(&map));
        }
        map
    }

    /// The rows for the text, the menu and the pressed key, by their index.
    fn found(&self) -> Vec<usize> {
        let context = keymap::CONTEXTS.get(self.filter.wrapping_sub(FILTERS));
        let is_shown = |row: &Row| match self.filter {
            ALL => true,
            OWN => row.is_changed || row.caps.iter().any(|cap| cap.is_own),
            CONFLICTS => row.caps.iter().any(|cap| cap.is_wrong),
            WITHOUT => row.caps.is_empty(),
            _ => context.is_some_and(|(_, context)| row.context == *context),
        };
        let rows = self.rows.iter().enumerate();
        let rows = rows.filter(|(_, row)| is_shown(row));
        if let Some(heard) = &self.pressed {
            let has = |row: &Row| row.caps.iter().any(|cap| heard.chords.contains(&cap.chord));
            let mut found: Vec<_> = rows.filter(|(_, row)| has(row)).collect();
            // In the order in which they are tried.
            found.sort_by_key(|(_, row)| {
                let mut contexts = keymap::CONTEXTS.iter();
                contexts.position(|(_, context)| *context == row.context)
            });
            return found.into_iter().map(|(at, _)| at).collect();
        }
        let typed = Typed::new(&self.typed);
        if typed.is_empty() {
            return rows.map(|(at, _)| at).collect();
        }
        let key = self.typed.trim().to_lowercase();
        let mut found: Vec<_> = rows
            .filter_map(|(at, row)| {
                let is_key = |cap: &Cap| {
                    cap.text.to_lowercase() == key || cap.chord.to_string().to_lowercase() == key
                };
                if row.caps.iter().any(is_key) {
                    return Some((None, at));
                }
                let found = row.folded.find(&typed, Some(&row.others))?;
                Some((Some(found.rank), at))
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, at)| at).collect()
    }

    /// Where to click for another key of a command, in physical pixels.
    #[cfg(feature = "automation")]
    pub fn button(&self, command: &str) -> Option<[f32; 2]> {
        self.script.buttons.get(command).copied()
    }

    /// Presses a button of the dialog: `set`, `replace`, `both` or `cancel`.
    #[cfg(feature = "automation")]
    pub fn press(&self, button: &str) -> bool {
        if self.capture.is_some() {
            self.script.pressed.replace(Some(button.to_owned()));
        }
        self.capture.is_some()
    }

    /// The first row as `title: keys`, or in the dialog what the key would do to others.
    #[cfg(feature = "automation")]
    pub fn shown(&self) -> String {
        if let Some(capture) = &self.capture {
            let Some(chord) = capture.chord() else {
                return "waits".into();
            };
            let trouble = trouble(&Keymap::current(), capture, chord);
            return if !trouble.same.is_empty() {
                "conflict".into()
            } else if !trouble.others.is_empty() {
                "elsewhere".into()
            } else {
                "free".into()
            };
        }
        let found = self.found();
        let row = found.first().and_then(|at| self.rows.get(*at));
        row.map_or_else(
            || "nothing".into(),
            |row| {
                let caps: Vec<_> = row.caps.iter().map(|cap| cap.chord.to_string()).collect();
                format!("{}: {}", row.title, caps.join(", "))
            },
        )
    }
}

impl Capture {
    /// The key to store.
    fn chord(&self) -> Option<Chord> {
        let got = self.got.as_ref()?;
        Some(got.place.filter(|_| self.by_place).unwrap_or(got.best))
    }
}

/// All commands in the order of the registry, each once for every context in which it has a key.
fn rows(map: &Keymap) -> Vec<Row> {
    let lines: Vec<_> = map.lines().collect();
    let standard = Keymap::standard();
    let defaults: Vec<_> = standard.lines().collect();
    let has = |line: &keymap::Line<'_>, command: &Command| {
        line.commands.iter().any(|bound| bound.command == *command)
    };
    let mut rows = Vec::new();
    for def in commands::all() {
        let mut each: Vec<Command> = Vec::new();
        let known = choices::of(def.name);
        if known.is_none_or(|choices| !choices.is_needed) {
            each.push(Command::new(def.name));
        }
        let args = known.map_or(&[][..], |choices| choices.args);
        each.extend(args.iter().map(|arg| choices::with(def.name, arg)));
        // The file of the user can have other arguments.
        for bound in lines.iter().flat_map(|line| line.commands) {
            if bound.command.id.0 == def.name && !each.contains(&bound.command) {
                each.push(bound.command.clone());
            }
        }
        for command in each {
            let mut contexts: Vec<Contexts> = keymap::CONTEXTS
                .iter()
                .map(|(_, context)| *context)
                .filter(|context| {
                    let is_there =
                        |line: &&keymap::Line<'_>| line.context == *context && has(line, &command);
                    lines.iter().chain(&defaults).any(|line| is_there(&line))
                })
                .collect();
            if contexts.is_empty() {
                // The widest one that the command knows.
                contexts.extend(def.contexts.iter().last());
            }
            for context in contexts {
                rows.push(row(&command, context, &lines, &defaults));
            }
        }
    }
    rows
}

fn row(
    command: &Command,
    context: Contexts,
    lines: &[keymap::Line<'_>],
    defaults: &[keymap::Line<'_>],
) -> Row {
    let of = |lines: &[keymap::Line<'_>]| -> Vec<(Chord, bool)> {
        let lines = lines.iter().filter(|line| {
            line.context == context && line.commands.iter().any(|bound| bound.command == *command)
        });
        lines.map(|line| (line.chord, line.is_own)).collect()
    };
    let caps: Vec<Cap> = of(lines)
        .into_iter()
        .map(|(chord, is_own)| Cap {
            text: key_name(&chord.to_string()),
            chord,
            is_own,
            is_wrong: lines.iter().any(|line| {
                line.context == context && line.chord != chord && line.chord.overlaps(chord)
            }),
        })
        .collect();
    let chords = |list: Vec<(Chord, bool)>| {
        let mut names: Vec<_> = list.iter().map(|(chord, _)| chord.to_string()).collect();
        names.sort();
        names
    };
    let title = choices::title(command);
    let mut others = command.to_string();
    let words = format!("{}-words", commands::title_id(command.id.0));
    for more in [
        text::lookup(&words, &[]).unwrap_or_default(),
        of_context(context),
    ] {
        others.push(' ');
        others.push_str(&more);
    }
    for cap in &caps {
        others.push(' ');
        others.push_str(&cap.text.replace('+', " "));
    }
    Row {
        is_changed: chords(of(lines)) != chords(of(defaults)),
        folded: Folded::new(&title),
        others: Folded::new(&others),
        command: command.clone(),
        context,
        title,
        caps,
    }
}

fn of_context(context: Contexts) -> String {
    let name = edit::context_name(context).unwrap_or("everywhere");
    text::format(&format!("context-{name}"), &[])
}

fn titles(commands: &[String]) -> String {
    let titles = commands.iter().filter_map(|text| commands::parse(text));
    let titles: Vec<_> = titles.map(|command| choices::title(&command)).collect();
    titles.join(", ")
}

fn undo() -> Command {
    choices::with("app.settings", TAKE_BACK)
}

/// Uses new keys and remembers the present ones.
fn apply(page: &mut SettingsPage, map: &Keymap, keys: Keys) {
    if keys != *map.keys() {
        page.remember(Request::Keys(map.keys().clone()));
        page.requests.push(Request::Keys(keys));
    }
}

/// Draws the list and returns where it ends.
pub(super) fn draw(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    page: &mut SettingsPage,
    left: f32,
    top: f32,
    width: f32,
) -> f32 {
    let map = page.keys.refresh();
    let theme = cx.theme;
    let color = &theme.color;
    let height = theme.control_height();

    let title = t!("keys-title");
    let galley = TextStyle::BodyStrong.line(&*title, color.text, width / 2.0);
    let galley = ui.painter().layout_job(galley);
    let middle = top + space::S24 + height / 2.0;
    let area = Rect::from_min_size(pos2(left, middle - galley.size().y / 2.0), galley.size());
    ui.painter().galley(area.min, galley, color.text);
    let heading = ui.interact(area, ui.scope_id().with("keys title"), Sense::hover());
    heading.widget_info(|| WidgetInfo::labeled(Role::Heading, true, &title));
    let line = Rect::from_min_max(
        pos2(left, middle - height / 2.0),
        pos2(left + width, middle + height / 2.0),
    );
    if page.keys.is_wanted {
        ui.scroll_to_rect(line.expand(space::S8), Some(Align::Min));
    }
    if !map.keys().bindings.is_empty() {
        let mut child = child(ui, line, "reset keys", Layout::right_to_left(Align::Center));
        let name = t!("keys-reset-all");
        if child
            .add(Button::new(&name).kind(ControlKind::Quiet))
            .clicked()
        {
            let count = map.keys().bindings.len();
            let keys = Keys {
                preset: map.keys().preset.clone(),
                bindings: Vec::new(),
            };
            apply(page, &map, keys);
            let notice = Notice::new(t!("keys-were-reset", count = count));
            page.said.push((notice.action(t!("settings-undo")), undo()));
        }
    }
    let y = line.bottom() + space::S8;
    let line = Rect::from_min_size(pos2(left, y), vec2(width, height));
    head(ui, &mut page.keys, line);

    #[cfg(feature = "automation")]
    page.keys.script.buttons.clear();
    let mut y = show_lost(
        ui,
        page,
        &map,
        line.translate(vec2(0.0, height + space::S8)),
    );
    // A short list keeps the place of a long one, so that the search stays where it is while the
    // user types.
    let least = top + ui.clip_rect().height();
    let found = page.keys.found();
    if found.is_empty() {
        let text = if page.keys.filter == CONFLICTS && page.keys.typed.is_empty() {
            t!("keys-no-conflicts")
        } else {
            t!("keys-nothing")
        };
        let job = TextStyle::Body.line(text, color.text_muted, width);
        let galley = ui.painter().layout_job(job);
        let at = pos2(left, y + space::S8);
        ui.painter().galley(at, galley, color.text_muted);
        return least.max(y + theme.size(ROW));
    }
    let seen = ui.clip_rect().y_range().expand(MORE);
    // The rows leave the page while it changes by what they say.
    let rows = std::mem::take(&mut page.keys.rows);
    for row in found.iter().filter_map(|at| rows.get(*at)) {
        let places = places(ui, cx, row, width);
        let height = theme.size(ROW) + places.1 * CAP;
        let place = Rect::from_min_size(pos2(left, y), vec2(width, height));
        y += height;
        if place.y_range().intersects(seen) {
            show_row(ui, cx, page, &map, row, place, &places.0);
        }
    }
    page.keys.rows = rows;
    least.max(y)
}

/// The lines of the file that do nothing, each with a button that removes it. Returns where they
/// end. `place` is that of the first one.
fn show_lost(ui: &mut Ui, page: &mut SettingsPage, map: &Keymap, mut place: Rect) -> f32 {
    let mut gone = None;
    for (at, lost) in page.keys.lost.iter().enumerate() {
        let (key, context) = (key_name(&lost.key), lost.context.as_str());
        let text = match &lost.command {
            Some(command) => t!("keys-lost-command", key = key, command = command.as_str()),
            None => t!("keys-lost-line", key = key, context = context),
        };
        let right = Layout::right_to_left(Align::Center);
        let mut row = child(ui, place, &format!("lost {at}"), right);
        if row.add(Button::new(&t!("keys-lost-remove"))).clicked() {
            gone = Some(lost.clone());
        }
        row.add_space(space::S8);
        let rest = Layout::left_to_right(Align::Center);
        row.with_layout(rest, |ui| ui.add(Text::new(text)));
        place = place.translate(vec2(0.0, place.height() + space::S8));
    }
    if let Some(lost) = gone {
        let mut keys = map.keys().clone();
        edit::drop_lost(&mut keys, &lost);
        apply(page, map, keys);
    }
    place.top()
}

fn child(ui: &mut Ui, place: Rect, id: &str, layout: Layout) -> Ui {
    ui.new_child(UiBuilder::new().max_rect(place).id_salt(id).layout(layout))
}

/// The search, "Press a key" and the menu.
fn head(ui: &mut Ui, list: &mut KeyList, place: Rect) {
    let middle = Layout::left_to_right(Align::Center);
    let wide = (place.width() * 0.26).min(176.0);
    let menu = Rect::from_min_max(pos2(place.right() - wide, place.top()), place.max);
    let button = Rect::from_min_max(
        pos2(menu.left() - space::S8 - wide, place.top()),
        pos2(menu.left() - space::S8, place.bottom()),
    );
    let field = Rect::from_min_max(place.min, pos2(button.left() - space::S8, place.bottom()));
    let id = Id::unique("keys search");
    let name = t!("keys-search");
    let before = list.typed.clone();
    let search = SearchField::new(id, &name, &mut list.typed);
    let _ = search.show(&mut child(ui, field, "keys search", middle));
    if std::mem::take(&mut list.is_wanted) {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    if before != list.typed {
        list.pressed = None;
        list.is_listening = false;
    }

    // A click somewhere else ends the wait. The button does it by itself.
    let is_elsewhere = ui.input(|input| {
        let at = input.pointer.interact_pos();
        input.pointer.primary_pressed() && !at.is_some_and(|at| button.contains(at))
    });
    if is_elsewhere {
        list.stop();
    }
    if list.is_listening
        && let Some(heard) = list.heard.take()
    {
        list.is_listening = false;
        if heard.best != Chord::new(Mods::empty(), Trigger::ESC) {
            list.typed.clear();
            list.pressed = Some(heard);
        }
    }
    let text = match &list.pressed {
        _ if list.is_listening => t!("keys-press-now"),
        Some(heard) => {
            let name = key_name(&heard.best.to_string());
            t!("keys-pressed", key = name)
        }
        None => t!("keys-press"),
    };
    let mut at = child(ui, button, "press a key", middle);
    let pressed = at.add(Button::new(&text).min_width(button.width()));
    if pressed.clicked() {
        // A second click takes the key out of the search.
        let was_set = list.pressed.take().is_some();
        list.is_listening = !was_set && !list.is_listening;
        list.heard = None;
    }

    let mut names = vec![
        t!("keys-all"),
        t!("keys-own"),
        t!("keys-conflicts"),
        t!("keys-without"),
    ];
    names.extend(keymap::CONTEXTS.iter().map(|(_, one)| of_context(*one)));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let name = t!("keys-show");
    let select = Select::new(&name, &names, list.filter).without_label();
    let mut at = child(ui, menu, "show keys", middle);
    if let Some(filter) = select.width(menu.width()).show(&mut at) {
        list.filter = filter;
    }
}

/// Where the keys of a row stand from its left edge, and the number of lines after the first.
fn places(ui: &Ui, cx: &ScreenCx<'_>, row: &Row, width: f32) -> (Vec<Rect>, f32) {
    let start = keys_from(width);
    let end = width - ENDS - space::S8;
    let height = cx.theme.size(CAP);
    let top = (cx.theme.size(ROW) - height) / 2.0;
    let (mut x, mut line) = (start, 0.0);
    let mut places = Vec::with_capacity(row.caps.len());
    for cap in &row.caps {
        let job = TextStyle::Figure.line(&*cap.text, cx.theme.color.text, end - start);
        let text = ui.painter().layout_job(job).size().x;
        let wide = (text + space::S12).ceil().max(CAP).min(end - start);
        if x > start && x + wide > end {
            x = start;
            line += 1.0;
        }
        let at = pos2(x, top + line * CAP);
        places.push(Rect::from_min_size(at, vec2(wide, height)));
        x += wide + space::S4;
    }
    (places, line)
}

fn keys_from(width: f32) -> f32 {
    if width < WHERE_FROM {
        (width * 0.45).round()
    } else {
        (width * 0.36).round() + WHERE
    }
}

fn show_row(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    page: &mut SettingsPage,
    map: &Keymap,
    row: &Row,
    place: Rect,
    places: &[Rect],
) {
    let theme = cx.theme;
    let color = &theme.color;
    let line = theme.line_width();
    let stroke = Stroke::new(line, color.line);
    ui.painter()
        .hline(place.x_range(), place.top() + line / 2.0, stroke);
    let middle = place.top() + theme.size(ROW) / 2.0;
    let start = keys_from(place.width());
    let has_where = place.width() >= WHERE_FROM;
    let name_width = if has_where { start - WHERE } else { start } - space::S8;
    let write = |text: &str, x: f32, style: TextStyle, ink, width| {
        let galley = ui.painter().layout_job(style.line(text, ink, width));
        let at = pos2(place.left() + x, middle - galley.size().y / 2.0);
        ui.painter().galley(at, galley, ink);
    };
    write(&row.title, 0.0, TextStyle::Body, color.text, name_width);
    let context = of_context(row.context);
    if has_where {
        let x = start - WHERE;
        let width = WHERE - space::S8;
        write(&context, x, TextStyle::Small, color.text_secondary, width);
    }
    let id = (row.command.to_string(), row.context.bits());
    ui.push_id(id, |ui| {
        let label = Rect::from_min_size(place.min, vec2(start - space::S8, theme.size(ROW)));
        let label = ui.interact(label, ui.scope_id().with("title"), Sense::hover());
        label.widget_info(|| {
            WidgetInfo::labeled(Role::Label, true, format!("{}, {context}", row.title))
        });
        let middle = Layout::left_to_right(Align::Center);
        for (at, (cap, area)) in row.caps.iter().zip(places).enumerate() {
            let area = area.translate(place.min.to_vec2());
            let mut child = child(ui, area, &format!("cap {at}"), middle);
            let shown = KeyCap::new(&cap.text).own(cap.is_own).wrong(cap.is_wrong);
            let shown = shown.show(&mut child);
            if shown.response.gained_focus() {
                ui.scroll_to_rect(place, None);
            }
            match shown.value {
                Some(KeyCapAction::Change) => ask(page, cx, row, Some(cap.chord)),
                Some(KeyCapAction::Remove) => remove(page, map, row, cap.chord),
                None => {}
            }
        }
        let button = size::STRIP_BUTTON;
        let top = place.top() + (theme.size(ROW) - button) / 2.0;
        let right = place.right() - button;
        let at = |x| Rect::from_min_size(pos2(x, top), vec2(button, button));
        let name = t!("keys-add", name = row.title.as_str());
        let add =
            child(ui, at(right), "add", middle).add(IconButton::new(icon::PLUS, &name).small());
        if add.clicked() {
            ask(page, cx, row, None);
        }
        if row.is_changed {
            let name = t!("keys-reset", name = row.title.as_str());
            let reset = IconButton::new(icon::ARROW_COUNTER_CLOCKWISE, &name).small();
            let reset = child(ui, at(right - button), "reset", middle).add(reset);
            if reset.clicked() {
                let mut keys = map.keys().clone();
                edit::reset(&mut keys, map, row.context, &row.command);
                apply(page, map, keys);
            }
        }
        #[cfg(feature = "automation")]
        {
            let center = add.rect.center();
            if ui.clip_rect().contains(center) {
                let at = [center.x * cx.scale, center.y * cx.scale];
                let buttons = &mut page.keys.script.buttons;
                buttons.entry(row.command.to_string()).or_insert(at);
            }
        }
    });
}

fn ask(page: &mut SettingsPage, cx: &ScreenCx<'_>, row: &Row, old: Option<Chord>) {
    page.keys.stop();
    page.keys.heard = None;
    page.keys.capture = Some(Capture {
        command: row.command.clone(),
        context: row.context,
        title: row.title.clone(),
        old,
        got: None,
        by_place: false,
        tries: 10,
        listens: false,
        since: cx.now,
        field: None,
    });
}

fn remove(page: &mut SettingsPage, map: &Keymap, row: &Row, chord: Chord) {
    let mut keys = map.keys().clone();
    let is_it = |line: &keymap::Line<'_>| line.context == row.context && line.chord == chord;
    let Some(line) = map.lines().find(is_it) else {
        return;
    };
    edit::take(&mut keys, &line, &row.command);
    apply(page, map, keys);
    let is_last = map.keys_of(&row.command).count() < 2;
    let key = key_name(&chord.to_string());
    let mut text = t!("keys-removed", key = key, name = row.title.as_str());
    if is_last && NEEDED.contains(&row.command.id.0) {
        text = t!("keys-needed", name = row.title.as_str());
    }
    let notice = Notice::new(text).action(t!("settings-undo"));
    page.said.push((notice, undo()));
}

fn trouble(map: &Keymap, capture: &Capture, chord: Chord) -> Trouble {
    let own = capture.command.to_string();
    let mut trouble = Trouble::default();
    for line in map.lines().filter(|line| line.chord.overlaps(chord)) {
        let texts = edit::texts(&line);
        if line.context == capture.context {
            // Its own keys are no conflict, and neither is the one that goes away.
            if !texts.contains(&own) {
                trouble.both = edit::both(&texts, &own).map(|both| (line.chord, both));
                trouble.same.push((line.context, line.chord, texts));
            }
        } else if edit::can_meet(line.context, capture.context) && !texts.contains(&own) {
            trouble.others.push((line.context, line.chord, texts));
        }
    }
    if trouble.same.len() > 1 {
        trouble.both = None;
    }
    trouble
}

/// The grid cannot be used without them.
fn is_fixed(context: Contexts, chord: Chord) -> bool {
    context == Contexts::BROWSER
        && chord.mods.is_empty()
        && matches!(
            chord.trigger,
            Trigger::Mouse(1) | Trigger::WheelUp | Trigger::WheelDown
        )
}

/// The dialog that waits for a key, over the page.
pub(super) fn ask_key(ctx: &Context, cx: &ScreenCx<'_>, page: &mut SettingsPage) {
    let Some(mut capture) = page.keys.capture.take() else {
        return;
    };
    let map = Keymap::current();
    let heard = page.keys.heard.take();
    if capture.listens
        && let Some(heard) = &heard
    {
        // The place is known here and not to the box.
        capture.got = Some(heard.clone());
    }
    let chord = capture.chord();
    let trouble = chord.map(|chord| trouble(&map, &capture, chord));
    let trouble = trouble.unwrap_or_default();
    let is_fixed = chord.is_some_and(|chord| is_fixed(capture.context, chord));
    let is_ready = chord.is_some() && !is_fixed && !capture.listens;

    let cancel = t!("settings-cancel");
    let (set, replace) = (t!("keys-set"), t!("keys-replace"));
    let (both, keep) = (t!("keys-both"), t!("keys-keep-both"));
    let mut buttons = vec![(&cancel, Answer::Cancel, ControlKind::Plain)];
    if !trouble.same.is_empty() {
        if trouble.both.is_some() {
            buttons.push((&both, Answer::Both, ControlKind::Plain));
        }
        buttons.push((&replace, Answer::Replace, ControlKind::Primary));
    } else if !trouble.others.is_empty() {
        buttons.push((&replace, Answer::Replace, ControlKind::Plain));
        buttons.push((&keep, Answer::Set, ControlKind::Primary));
    } else {
        buttons.push((&set, Answer::Set, ControlKind::Primary));
    }
    let shown: Vec<_> = buttons
        .iter()
        .map(|(text, answer, kind)| {
            let is_on = is_ready || *answer == Answer::Cancel;
            DialogButton::new(text, *kind).enabled(is_on)
        })
        .collect();
    let place = of_context(capture.context);
    let title = t!("keys-ask", name = capture.title.as_str(), context = place);

    // Enter in the box would wait for another key. With one there it takes this one.
    let in_box = capture
        .field
        .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)));
    if in_box {
        capture.tries = 0;
    }
    let mut answer = None;
    if is_ready
        && in_box
        && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter))
        && let Some((_, last, _)) = buttons.last()
    {
        answer = Some(*last);
    }

    let dialog = Dialog::new(Id::unique("ask for a key"), &title, &shown, 0).form();
    let pressed = dialog.show(ctx, |ui| {
        body(ui, cx, &mut capture, heard, &trouble, is_fixed);
    });
    answer = answer.or_else(|| buttons.get(pressed?).map(|(_, answer, _)| *answer));
    #[cfg(feature = "automation")]
    if let Some(pressed) = page.keys.script.pressed.take() {
        answer = Some(match pressed.as_str() {
            "set" => Answer::Set,
            "replace" => Answer::Replace,
            "both" => Answer::Both,
            _ => Answer::Cancel,
        });
    }
    match (answer, capture.chord()) {
        (Some(Answer::Cancel), _) => {}
        (Some(answer), Some(chord)) => {
            let keys = changed(&map, &capture, chord, &trouble, answer);
            apply(page, &map, keys);
        }
        _ => page.keys.capture = Some(capture),
    }
}

/// The keys after the answer.
fn changed(
    map: &Keymap,
    capture: &Capture,
    chord: Chord,
    trouble: &Trouble,
    answer: Answer,
) -> Keys {
    let mut keys = map.keys().clone();
    if let Some(old) = capture.old.filter(|old| *old != chord) {
        let is_old = |line: &keymap::Line<'_>| line.context == capture.context && line.chord == old;
        if let Some(line) = map.lines().find(is_old) {
            edit::take(&mut keys, &line, &capture.command);
        }
    }
    if answer == Answer::Both
        && let Some((chord, both)) = &trouble.both
    {
        edit::put(&mut keys, capture.context, *chord, both.clone());
        return keys;
    }
    let own = capture.command.to_string();
    let mut lines = map.lines();
    if lines.any(|line| {
        line.context == capture.context && line.chord == chord && edit::texts(&line).contains(&own)
    }) {
        // It has this key already, maybe behind another command.
        return keys;
    }
    let is_all = answer == Answer::Replace && trouble.same.is_empty();
    let others = trouble.others.iter().filter(|_| is_all);
    for (context, other, _) in trouble.same.iter().chain(others) {
        edit::put(&mut keys, *context, *other, Vec::new());
    }
    edit::put(&mut keys, capture.context, chord, vec![own]);
    keys
}

fn body(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    capture: &mut Capture,
    heard: Option<Heard>,
    trouble: &Trouble,
    is_fixed: bool,
) {
    let say = |ui: &mut Ui, text: String| {
        ui.add(
            fm_ui::widgets::Text::new(text)
                .style(TextStyle::Small)
                .wrap(),
        );
    };
    let chord = capture.chord();
    let text = chord.map(|chord| key_name(&chord.to_string()));
    let text = text.unwrap_or_default();
    let heard = heard.map(|heard| heard.best.to_string());
    let name = t!("keys-box");
    let field = KeyCapture::new(&name, &text)
        .start(capture.tries > 0)
        .heard(heard.as_deref())
        .wrong(is_fixed || !trouble.same.is_empty())
        .show(ui);
    if capture.tries > 0 {
        capture.tries -= 1;
        ui.ctx().request_repaint();
    }
    match field.value {
        Some(Captured::Cancel) => {
            capture.got = None;
            capture.since = cx.now;
        }
        // From the router, with more than the box knows.
        Some(Captured::Binding { .. }) if heard.is_some() => {}
        Some(Captured::Binding { text, place }) => {
            capture.got = text.parse().ok().map(|best| Heard {
                chords: vec![best],
                best,
                place: place.and_then(|place| place.parse().ok()),
            });
        }
        None => {}
    }
    capture.field = Some(field.response.id);
    let listens = KeyCapture::listens(ui.ctx(), field.response.id);
    if listens && !capture.listens {
        capture.since = cx.now;
    }
    capture.listens = listens;

    if let Some(chord) = chord {
        let key = key_name(&chord.to_string());
        if is_fixed {
            say(ui, t!("keys-fixed"));
        }
        for (context, _, commands) in &trouble.same {
            let (context, name) = (of_context(*context), titles(commands));
            let key = key.as_str();
            say(
                ui,
                t!("keys-taken", key = key, name = name, context = context),
            );
        }
        if trouble.same.is_empty() {
            for (context, _, commands) in &trouble.others {
                let (place, name) = (of_context(*context), titles(commands));
                say(
                    ui,
                    if edit::is_before(*context, capture.context) {
                        t!("keys-over", name = name, context = place)
                    } else {
                        t!("keys-under", name = name, context = place)
                    },
                );
            }
        }
        if chord.mods.is_empty() && matches!(chord.trigger, Trigger::ESC | Trigger::Mouse(1)) {
            say(ui, t!("keys-careful"));
        }
    } else {
        let waited = cx.now.saturating_duration_since(capture.since);
        if capture.listens && waited < NO_KEY {
            ui.ctx().request_repaint_after(NO_KEY - waited);
        }
        if capture.listens && waited >= NO_KEY {
            say(ui, t!("keys-no-key"));
        } else {
            say(ui, t!("keys-help"));
        }
    }
    if capture.got.as_ref().is_some_and(|got| got.place.is_some()) {
        let _ = check(ui, &mut capture.by_place, &t!("keys-by-place"));
    }
    let name = t!("keys-others");
    let button = ui.add(Button::new(&name).kind(ControlKind::Quiet));
    let entries = [
        MenuEntry::item(Other::Esc, key_name("Esc")),
        MenuEntry::item(Other::Click, t!("keys-left-click")),
    ];
    let other = Menu::button(&button).name(&name).show(&entries);
    if let Some(other) = other {
        let trigger = match other {
            Other::Esc => Trigger::ESC,
            Other::Click => Trigger::Mouse(1),
        };
        let best = Chord::new(Mods::empty(), trigger);
        capture.got = Some(Heard {
            chords: vec![best],
            best,
            place: None,
        });
    }
}
