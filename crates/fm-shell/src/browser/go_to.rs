//! A field that finds places, pins and the last folders.

use std::path::Path;

use egui::{
    Area, FocusDirection, Id, Key, Modifiers, Order, Response, Role, ScrollArea, Sense, StrokeKind,
    Ui, WidgetInfo, pos2, vec2,
};
use fm_ui::t;
use fm_ui::text::fit_name;
use fm_ui::theme::{
    ControlKind, ControlState, Icon, Surface, TextRole, TextStyle, icon, radius, size, space,
};
use fm_ui::widgets::{SearchField, Text};

use super::header::command;
use super::{BrowserState, HEADER};
use crate::args::remote_url;
use crate::commands::{
    Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, go,
};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::WindowState;
use crate::{keep, places};

pub(crate) const COMMANDS: &[CommandDef] = &[CommandDef {
    name: "places.go",
    contexts: Contexts::BROWSER,
    repeat: Repeat::Ignored,
    menu: None,
    palette: true,
    run: open,
    state: |_| CommandState::Enabled,
}];

/// The last folders that are remembered.
const LAST: usize = 30;
const WIDTH: f32 = 520.0;
/// Of the rows together.
const HEIGHT: f32 = 400.0;

#[derive(Default)]
pub(crate) struct State {
    field: Option<Field>,
    /// Opened before `state.toml` was read, which would take its place.
    early: Vec<String>,
}

#[derive(Default)]
struct Field {
    text: String,
    /// The row that Enter takes.
    at: usize,
    is_typing: bool,
    is_old: bool,
}

/// A folder in the list.
struct Goal {
    icon: Icon,
    name: String,
    path: String,
    is_recent: bool,
    command: Command,
}

fn open(cx: &mut CommandCx<'_>) -> Outcome {
    let field = &mut cx.window.browser.parts.go_to.field;
    *field = match field {
        Some(_) => None,
        None => Some(Field::default()),
    };
    cx.window.dirty |= Dirty::BROWSER;
    Outcome::Done
}

/// The window shows a new folder.
pub(super) fn visited(window: &mut WindowState) {
    if !window.settings.history.0 {
        return;
    }
    let browser = &mut window.browser;
    // A path that is no text could not be written.
    let Some(folder) = browser.folder().and_then(Path::to_str) else {
        return;
    };
    let folder = folder.to_owned();
    if keep::is_loaded() {
        remember(vec![folder]);
    } else {
        browser.parts.go_to.early.push(folder);
    }
}

fn remember(folders: Vec<String>) {
    keep::change(|state| {
        let list = state.recent.0.get_or_insert_default();
        for folder in folders {
            add(list, folder);
        }
    });
}

/// The newest comes first, and each folder only once.
fn add(list: &mut Vec<String>, folder: String) {
    list.retain(|known| *known != folder);
    list.insert(0, folder);
    list.truncate(LAST);
}

/// Esc.
pub(super) fn dismiss(browser: &mut BrowserState) -> bool {
    browser.parts.go_to.field.take().is_some()
}

/// Everything that there is to choose from. The open folder is left out of the last ones.
fn goals(here: Option<&Path>, with_recent: bool) -> Vec<Goal> {
    let mut goals: Vec<Goal> = Vec::new();
    let goal = |icon, name, path: String, is_recent| Goal {
        icon,
        name,
        command: command("places.open", &path),
        path,
        is_recent,
    };
    let (pins, recent) = keep::read(|state| {
        let recent = state.recent.0.clone().filter(|_| with_recent);
        (state.pins.0.clone(), recent)
    });
    for path in pins.unwrap_or_default() {
        let name = go::name_of(Path::new(&path));
        goals.push(goal(icon::PUSH_PIN, name, path, false));
    }
    for place in &*places::local() {
        let path = place.path.to_string_lossy().into_owned();
        goals.push(goal(place.icon(), place.name(), path, false));
    }
    for connection in &*places::saved() {
        let path = places::first_folder(connection);
        let path = path.to_string_lossy().into_owned();
        goals.push(goal(icon::CLOUD, connection.to_string(), path, false));
    }
    for path in recent.unwrap_or_default() {
        let folder = Path::new(&path);
        if here == Some(folder) || goals.iter().any(|goal| goal.path == path) {
            continue;
        }
        let icon = if remote_url(folder).is_some() {
            icon::CLOUD
        } else {
            icon::FOLDER
        };
        goals.push(goal(icon, go::name_of(folder), path, true));
    }
    goals
}

/// Keeps what has every typed word in its name or path. A typed path is the first choice.
fn narrow(goals: &mut Vec<Goal>, text: &str) {
    let small = text.to_lowercase();
    let words: Vec<_> = small.split_whitespace().collect();
    goals.retain(|goal| {
        let about = format!("{} {}", goal.name, goal.path).to_lowercase();
        words.iter().all(|word| about.contains(word))
    });
    if go::read_path(text, None).is_some() {
        goals.insert(
            0,
            Goal {
                icon: icon::ARROW_RIGHT,
                name: text.trim().to_owned(),
                path: String::new(),
                is_recent: false,
                command: command("browse.edit_path", text),
            },
        );
    }
}

pub(super) fn show(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    browser: &mut BrowserState,
    out: &mut ScreenOut,
) {
    out.commands.extend(browser.parts.path.search.poll());
    let state = &mut browser.parts.go_to;
    if !state.early.is_empty() && keep::is_loaded() {
        remember(std::mem::take(&mut state.early));
    }
    let Some(mut field) = state.field.take() else {
        return;
    };
    // A dialog about a server gets the keys.
    if cx.window.places.asks() {
        return;
    }
    let was_typing = std::mem::take(&mut field.is_typing);
    let pressed = |key| was_typing && ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    if pressed(Key::Escape) {
        return leave(ui);
    }
    let steps = [(Key::ArrowDown, 1), (Key::ArrowUp, -1)];
    let step: isize = steps.map(|(key, step)| if pressed(key) { step } else { 0 })[..]
        .iter()
        .sum();
    let window = ui.ctx().content_rect();
    let width = WIDTH.min(window.width() - space::S48);
    let at = pos2(
        window.center().x - width / 2.0,
        window.top() + HEADER + space::S8,
    );
    let rows = HEIGHT.min(window.bottom() - at.y - 3.0 * space::S48);
    let id = Id::unique("go to");
    let mut goals = goals(browser.folder(), cx.window.settings.history.0);
    let area = Area::new(id)
        .order(Order::Middle)
        .fixed_pos(at)
        .constrain(false)
        .fade_in(false);
    let mut chosen = None;
    let shown = area.show(ui.ctx(), |ui| {
        cx.theme.raised(space::S8).show(ui, |ui| {
            ui.set_width(width - 2.0 * space::S8);
            ui.spacing_mut().item_spacing.y = space::S4;
            let name = t!("goto-field");
            let response = SearchField::new(id.with("field"), &name, &mut field.text).show(ui);
            if response.changed() {
                field.at = 0;
            }
            narrow(&mut goals, &field.text);
            let last = goals.len().saturating_sub(1);
            field.at = field.at.saturating_add_signed(step).min(last);
            let entered = response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            if entered {
                chosen = goals.get(field.at).map(|goal| goal.command.clone());
            }
            if chosen.is_none() && !response.has_focus() {
                response.request_focus();
                ui.ctx().request_repaint();
            }
            field.is_typing = chosen.is_none();
            if goals.is_empty() {
                ui.add(Text::new(t!("goto-nothing")).role(TextRole::Secondary));
            }
            ScrollArea::vertical().max_height(rows).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut had_recent = false;
                for (index, goal) in goals.iter().enumerate() {
                    if goal.is_recent && !std::mem::replace(&mut had_recent, true) {
                        ui.add_space(space::S8);
                        let title = Text::new(t!("goto-recent")).style(TextStyle::Small);
                        ui.add(title.role(TextRole::Secondary));
                    }
                    let response = row(ui, cx, goal, index == field.at);
                    if index == field.at && step != 0 {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() {
                        chosen = Some(goal.command.clone());
                    }
                    if response.middle_clicked() && !goal.path.is_empty() {
                        chosen = Some(command("browse.open_in_window", &goal.path));
                    }
                }
            });
        });
    });
    let outside = ui.input(|input| {
        let at = input.pointer.interact_pos();
        let area = shown.response.rect;
        input.pointer.any_pressed() && at.is_some_and(|at| !area.contains(at))
    });
    let was_open = std::mem::replace(&mut field.is_old, true);
    if chosen.is_some() || outside && was_open {
        out.commands.extend(chosen);
        return leave(ui);
    }
    browser.parts.go_to.field = Some(field);
}

/// The keys belong to the grid again.
fn leave(ui: &Ui) {
    ui.memory_mut(|memory| {
        memory.stop_text_input();
        memory.move_focus(FocusDirection::None);
    });
    ui.ctx().request_repaint();
}

/// The name, and the path in the space that is left.
fn row(ui: &mut Ui, cx: &ScreenCx<'_>, goal: &Goal, is_chosen: bool) -> Response {
    let theme = cx.theme;
    let size = vec2(ui.available_width(), theme.row_height());
    let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK);
    let spoken = format!("{} {}", goal.name, goal.path);
    let spoken = spoken.trim_end();
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_chosen, spoken));
    let state = if is_chosen || response.is_pointer_button_down_on() {
        ControlState::Pressed
    } else if response.hovered() {
        ControlState::Hover
    } else {
        ControlState::Rest
    };
    let look = theme.control(Surface::Overlay, ControlKind::Quiet, state);
    let painter = ui.painter();
    painter.rect(
        rect,
        radius::CONTROL,
        look.fill,
        look.border,
        StrokeKind::Inside,
    );
    let middle = rect.center().y;
    let left = rect.left() + space::S8;
    let at = pos2(left + size::ICON_ROW / 2.0, middle);
    goal.icon.paint(painter, at, size::ICON_ROW, look.icon);
    let mut left = left + size::ICON_ROW + space::S8;
    let right = rect.right() - space::S8;
    let muted = theme.on(Surface::Overlay).text_muted;
    let texts = [
        (&goal.name, TextStyle::Body, look.text),
        (&goal.path, TextStyle::Small, muted),
    ];
    for (text, style, ink) in texts {
        // Too little of a path says nothing.
        if text.is_empty() || right - left < space::S48 {
            break;
        }
        let text = fit_name(ui.ctx(), text, style, right - left).text;
        let galley = painter.layout_job(style.line(&*text, ink, f32::INFINITY));
        let width = galley.size().x;
        painter.galley(pos2(left, middle - galley.size().y / 2.0), galley, ink);
        left += width + space::S12;
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_folders_come_once_and_the_oldest_go() {
        let mut list = Vec::new();
        for number in 0..40 {
            add(&mut list, number.to_string());
        }
        add(&mut list, "20".into());
        assert_eq!(list.len(), LAST);
        assert_eq!(list[..3], ["20", "39", "38"]);
        assert_eq!(list.iter().filter(|folder| *folder == "20").count(), 1);
    }

    #[test]
    fn words_find_a_folder_and_a_path_is_a_choice_itself() {
        let goal = |name: &str, path: &str| Goal {
            icon: icon::FOLDER,
            name: name.into(),
            path: path.into(),
            is_recent: true,
            command: command("places.open", path),
        };
        let all = || {
            vec![
                goal("Lisbon", "/photos/2024/Lisbon"),
                goal("Rome", "/photos/2023/Rome"),
            ]
        };
        let names = |text: &str| {
            let mut goals = all();
            narrow(&mut goals, text);
            goals.into_iter().map(|goal| goal.name).collect::<Vec<_>>()
        };
        assert_eq!(names("PHO lis"), ["Lisbon"]);
        assert_eq!(names(""), ["Lisbon", "Rome"]);
        assert!(names("paris").is_empty());
        assert_eq!(names("sftp://host/a"), ["sftp://host/a"]);
        assert_eq!(names("~"), ["~"]);
    }
}
