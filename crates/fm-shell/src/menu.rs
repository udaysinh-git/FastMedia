//! The menu bar of macOS, made from the registry of commands.

use fm_platform::MenuItem;
use fm_ui::{TextId, text};

use crate::commands::{self, Command, CommandDef, CommandState, StateCx, menus, title_id};
use crate::input::Keymap;

const QUIT: &str = "app.quit";
const SETTINGS: &str = "app.settings";

const ABOUT: TextId = TextId("menu-about-app");
const SERVICES: TextId = TextId("menu-services");
const HIDE: TextId = TextId("menu-hide-app");
const HIDE_OTHERS: TextId = TextId("menu-hide-others");
const SHOW_ALL: TextId = TextId("menu-show-all");
const MINIMIZE: TextId = TextId("menu-minimize");
const ZOOM: TextId = TextId("menu-zoom");

/// All menus, with the states of the commands in one window.
pub(crate) fn items(cx: &StateCx<'_>, keymap: &Keymap) -> Vec<MenuItem> {
    let entry = |def: &CommandDef| entry(def, cx, keymap);
    let mut all = vec![program(
        [SETTINGS, QUIT].map(|name| commands::find(name).map(entry)),
    )];
    for top in menus::ALL {
        let mut items = submenu(&[top], &entry);
        if top == menus::WINDOW {
            let mut first = vec![
                system("system.minimize", MINIMIZE, Some("Ctrl+M")),
                system("system.zoom", ZOOM, None),
            ];
            if !items.is_empty() {
                first.push(MenuItem::Separator);
            }
            items.splice(0..0, first);
        }
        if !items.is_empty() {
            all.push(MenuItem::Submenu {
                title: top.text(),
                items,
            });
        }
    }
    all
}

/// The menu with the name of the program. macOS shows the name of the bundle in place of the title.
fn program([settings, quit]: [Option<MenuItem>; 2]) -> MenuItem {
    let mut items = vec![system("system.about", ABOUT, None), MenuItem::Separator];
    if let Some(settings) = settings {
        items.extend([settings, MenuItem::Separator]);
    }
    items.extend([
        system("system.services", SERVICES, None),
        MenuItem::Separator,
        system("system.hide", HIDE, Some("Ctrl+H")),
        system("system.hide_others", HIDE_OTHERS, Some("Ctrl+Alt+H")),
        system("system.show_all", SHOW_ALL, None),
    ]);
    if let Some(quit) = quit {
        items.extend([MenuItem::Separator, quit]);
    }
    MenuItem::Submenu {
        title: "FastMedia".into(),
        items,
    }
}

/// Everything below `path`: the entries by group, then the menus inside.
fn submenu(path: &[TextId], entry: &dyn Fn(&CommandDef) -> MenuItem) -> Vec<MenuItem> {
    let below = commands::all()
        .filter(|def| ![QUIT, SETTINGS].contains(&def.name))
        .filter_map(|def| Some((def, def.menu?)))
        .filter(|(_, menu)| menu.path.starts_with(path));
    let mut entries = Vec::new();
    let mut inside: Vec<TextId> = Vec::new();
    for (def, menu) in below {
        match menu.path.get(path.len()) {
            None => entries.push((menu.group, def)),
            Some(title) if inside.contains(title) => {}
            Some(title) => inside.push(*title),
        }
    }
    entries.sort_by_key(|(group, _)| *group);
    let mut items = Vec::new();
    let mut last = None;
    for (group, def) in entries {
        if last.is_some_and(|last| last != group) {
            items.push(MenuItem::Separator);
        }
        last = Some(group);
        items.push(entry(def));
    }
    if !items.is_empty() && !inside.is_empty() {
        items.push(MenuItem::Separator);
    }
    for title in inside {
        let path = [path, &[title]].concat();
        items.push(MenuItem::Submenu {
            title: title.text(),
            items: submenu(&path, entry),
        });
    }
    items
}

fn entry(def: &CommandDef, cx: &StateCx<'_>, keymap: &Keymap) -> MenuItem {
    let state = (def.state)(cx);
    let key = keymap.keys_of(&Command::new(def.name)).next();
    MenuItem::Command {
        command: def.name.into(),
        title: text::format(&title_id(def.name), &[]),
        key: key.map(|key| key.to_string()),
        enabled: !matches!(state, CommandState::Disabled(_)),
        checked: state == CommandState::Checked(true),
    }
}

fn system(command: &str, title: TextId, key: Option<&str>) -> MenuItem {
    MenuItem::Command {
        command: command.into(),
        title: title.text(),
        key: key.map(str::to_owned),
        enabled: true,
        checked: false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use fm_core::{Size, ViewId};
    use fm_engine::{Engine, EngineConfig};

    use super::*;
    use crate::state::{Mode, WindowState};

    fn collect(items: &[MenuItem], found: &mut Vec<MenuItem>) {
        for item in items {
            match item {
                MenuItem::Submenu { items, .. } => {
                    assert!(!items.is_empty());
                    assert_ne!(items.first(), Some(&MenuItem::Separator));
                    assert_ne!(items.last(), Some(&MenuItem::Separator));
                    collect(items, found);
                }
                item => found.push(item.clone()),
            }
        }
    }

    #[test]
    fn every_command_with_a_place_is_in_the_menu_bar_once() {
        let config = EngineConfig {
            canvas: Size::new(100, 100),
            cache_bytes: Some(1 << 20),
        };
        let engine = Engine::start(config, Arc::new(|| ()));
        let mut window = WindowState::new(ViewId(0), Mode::Browser);
        window.on_top = true;
        let cx = StateCx {
            engine: &engine,
            window: &window,
        };
        let items = items(&cx, &Keymap::standard());
        let mut found = Vec::new();
        collect(&items, &mut found);
        for def in commands::all() {
            let is_it = |item: &&MenuItem| matches!(item, MenuItem::Command { command, .. } if command == def.name);
            let count = found.iter().filter(is_it).count();
            assert_eq!(count, usize::from(def.menu.is_some()), "{}", def.name);
        }
        assert!(found.contains(&MenuItem::Command {
            command: "window.close".into(),
            title: "Close window".into(),
            key: Some("Ctrl+W".into()),
            enabled: true,
            checked: false,
        }));
        let on_top = |item: &MenuItem| matches!(item, MenuItem::Command { command, checked: true, .. } if command == "window.on_top");
        assert!(found.iter().any(on_top));
    }
}
