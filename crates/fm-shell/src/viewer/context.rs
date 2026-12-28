//! The menu of a right click in the viewer.

use std::cell::Cell;

use egui::{Id, Ui, pos2};
use fm_core::MediaKind;
use fm_gpu::Rect;
use fm_ui::controller::{Control, ControlAction};
use fm_ui::widgets::{Menu, MenuEntry};
use fm_ui::{TextId, t, text};

use super::{ViewerState, anim_bar, canvas_region};
use crate::commands::{self, Command, CommandState, NOT_YET, Outcome, StateCx, title_id};
use crate::input::Keymap;
use crate::screen::{ScreenCx, ScreenOut};

/// Its own, in `viewer.parts.context`.
#[derive(Default)]
pub(crate) struct State {
    at: Cell<Option<Place>>,
}

#[derive(Clone, Copy, Debug)]
enum Place {
    /// Physical pixels of the window.
    Pointer([f32; 2]),
    /// After a key.
    Middle,
}

impl State {
    pub fn is_open(&self) -> bool {
        self.at.get().is_some()
    }
}

/// One line of the lists below.
enum Line {
    /// A command as in the key file. One that this program does not have is left out.
    Do(&'static str),
    /// The same with another title, for a command with an argument.
    Named(&'static str, TextId),
    Sub(TextId, &'static [Line]),
    /// The menus of the controller: tracks, chapters, speed.
    Bar,
    Rule,
}

use Line::{Bar, Do, Named, Rule, Sub};

const FIT: Line = Sub(
    TextId("viewer-menu-fit"),
    &[
        Do("view.fit.actual"),
        Do("view.fit.shrink"),
        Do("view.fit.all"),
        Do("view.fit.fill"),
        Do("view.fit.width"),
        Do("view.fit.height"),
        Rule,
        Do("view.zoom_in"),
        Do("view.zoom_out"),
        Do("view.zoom_lock"),
    ],
);

const PICTURE: &[Line] = &[
    FIT,
    Do("image.rotate_left"),
    Do("image.rotate_right"),
    Do("image.flip_horizontal"),
    Do("image.flip_vertical"),
    Sub(
        TextId("viewer-menu-edit"),
        &[
            Do("edit.crop"),
            Do("edit.resize"),
            Do("edit.adjust"),
            Do("edit.draw"),
            Rule,
            Do("edit.save"),
            Do("edit.save_as"),
            Do("edit.discard"),
        ],
    ),
    Rule,
    Do("view.slideshow"),
    Do("view.compare"),
    Sub(
        TextId("viewer-menu-tools"),
        &[
            Do("image.inspect"),
            Do("image.warnings"),
            Do("image.pixel_grid"),
            Do("image.transparency"),
            Do("image.raw_source"),
            Rule,
            Do("image.copy_frame"),
            Do("image.paste"),
        ],
    ),
    WALLPAPER,
];

const WALLPAPER: Line = Sub(
    TextId("cmd-image-wallpaper"),
    &[
        Named("image.wallpaper fill", TextId("wallpaper-fill")),
        Named("image.wallpaper fit", TextId("wallpaper-fit")),
        Named("image.wallpaper centre", TextId("wallpaper-centre")),
    ],
);

const ANIMATION: Line = Sub(
    TextId("viewer-menu-animation"),
    &[
        Do("image.pause_animation"),
        Do("image.previous_frame"),
        Do("image.next_frame"),
        Rule,
        Do("image.slower"),
        Do("image.faster"),
    ],
);

const DOCUMENT: &[Line] = &[
    Do("image.next_page"),
    Do("image.previous_page"),
    Do("nav.ask"),
    Do("view.document_find"),
    Do("view.document_outline"),
    Rule,
    FIT,
    Do("image.rotate_left"),
    Do("image.rotate_right"),
    Do("view.document_margins"),
    Do("view.document_dark"),
];

const FILM: &[Line] = &[
    Do("playback.toggle"),
    Bar,
    Rule,
    FIT,
    Sub(
        TextId("viewer-menu-film"),
        &[
            Do("playback.load_subtitle"),
            Do("playback.second_subtitle"),
            Rule,
            Do("playback.crop_bars"),
            Do("playback.aspect"),
            Do("playback.turn_left"),
            Do("playback.turn_right"),
            Do("playback.mirror"),
            Do("playback.deinterlace"),
            Do("playback.adjust"),
            Rule,
            Do("playback.sound_panel"),
            Do("playback.night_mode"),
            Rule,
            Do("playback.loop_file"),
            Do("playback.loop_point"),
            Do("playback.bookmark"),
            Do("playback.statistics"),
        ],
    ),
    Do("playback.save_frame"),
    Do("playback.copy_frame"),
];

const SONG: &[Line] = &[
    Do("playback.toggle"),
    Bar,
    Rule,
    Do("playback.repeat"),
    Do("playback.shuffle"),
    Do("playback.lyrics"),
    Sub(
        TextId("viewer-menu-song"),
        &[
            Do("playback.sound_panel"),
            Do("playback.night_mode"),
            Rule,
            Do("playback.loop_file"),
            Do("playback.loop_point"),
            Do("playback.bookmark"),
        ],
    ),
];

const MODEL: &[Line] = &[
    Sub(
        TextId("viewer-menu-look"),
        &[
            Named("model.view front", TextId("viewer-menu-front")),
            Named("model.view back", TextId("viewer-menu-back")),
            Named("model.view right", TextId("viewer-menu-right")),
            Named("model.view left", TextId("viewer-menu-left")),
            Named("model.view top", TextId("viewer-menu-top")),
            Named("model.view bottom", TextId("viewer-menu-bottom")),
            Rule,
            Do("model.perspective"),
            Do("model.up_axis"),
        ],
    ),
    Do("model.reset"),
    Do("model.shading"),
    Do("model.environment"),
    Do("model.wireframe"),
    Do("model.ground_grid"),
    Bar,
    Rule,
    Do("model.play"),
    Do("model.turntable"),
    Do("model.parts"),
    Sub(
        TextId("viewer-menu-tools"),
        &[
            Do("model.measure"),
            Do("model.section"),
            Do("model.channel"),
            Do("model.faces"),
            Do("model.check"),
            Do("model.explode"),
            Rule,
            Do("model.shadow"),
            Do("model.background"),
        ],
    ),
    Do("model.save_view"),
    Do("model.copy_view"),
];

/// For every item, also for one that cannot be shown.
const FILES: &[Line] = &[
    Do("files.open_with"),
    Do("files.copy"),
    Do("files.trash"),
    Sub(
        TextId("viewer-menu-file"),
        &[
            Do("files.open_external"),
            Do("files.reveal"),
            Do("files.copy_path"),
            Rule,
            Do("files.rename"),
            Do("files.copy_to"),
            Do("files.save_copy"),
            Do("files.share"),
            Do("files.move_to"),
            Rule,
            Do("files.print"),
        ],
    ),
];

const WINDOW: &[Line] = &[
    Sub(
        TextId("viewer-menu-panels"),
        &[
            Do("view.info"),
            Do("view.filmstrip"),
            Do("view.tools"),
            Do("view.controller"),
            Do("view.strip"),
            Rule,
            Do("view.canvas_color"),
            Do("view.reload"),
        ],
    ),
    Do("window.full_screen"),
    Do("view.browser"),
];

const GO: &[Line] = &[Do("nav.ask")];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Picture,
    Animated,
    Document,
    Film,
    Song,
    Model,
    /// A message stands in the place of the item.
    Nothing,
}

impl Kind {
    fn of(cx: &ScreenCx<'_>) -> Self {
        let viewer = &cx.window.viewer;
        match viewer.view.as_ref().map(|view| view.kind()) {
            Some(MediaKind::Video) => Self::Film,
            Some(MediaKind::Audio) => Self::Song,
            Some(MediaKind::Model | MediaKind::Splat) => Self::Model,
            Some(_) if viewer.has_picture() => {
                let pages = cx.window.focus.map_or(0, |item| viewer.pages.count(item));
                if pages > 1 {
                    Self::Document
                } else if anim_bar::animation(&viewer.stage.borrow()).is_some() {
                    Self::Animated
                } else {
                    Self::Picture
                }
            }
            _ => Self::Nothing,
        }
    }

    fn lines(self) -> Vec<&'static Line> {
        const ANIMATED: &[Line] = &[ANIMATION];
        let own: &[&'static [Line]] = match self {
            Self::Picture => &[PICTURE],
            Self::Animated => &[ANIMATED, PICTURE],
            Self::Document => &[DOCUMENT],
            Self::Film => &[FILM],
            Self::Song => &[SONG],
            Self::Model => &[MODEL],
            Self::Nothing => &[],
        };
        let mut lines: Vec<&'static Line> = own.iter().copied().flatten().collect();
        lines.push(&Rule);
        lines.extend(FILES);
        lines.push(&Rule);
        if self != Self::Document {
            lines.extend(GO);
        }
        lines.extend(WINDOW);
        lines
    }
}

/// For `view.context_menu`, from a right click, Shift+F10 and the Menu key. After a click
/// `viewer.anchor` has the place of the pointer, in physical pixels.
pub(crate) fn open(viewer: &mut ViewerState) -> Outcome {
    let place = viewer.anchor.map_or(Place::Middle, Place::Pointer);
    viewer.parts.context.at.set(Some(place));
    Outcome::Done
}

/// In each pass of egui, over everything else.
pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let state = &cx.window.viewer.parts.context;
    let Some(place) = state.at.get() else {
        return;
    };
    let size = ui.ctx().content_rect().size() * cx.scale;
    let region = canvas_region(cx.window, [size.x, size.y], cx.scale);
    let [x, y] = match place {
        Place::Pointer(at) => at,
        Place::Middle => [
            region.x + region.width / 2.0,
            region.y + region.height / 2.0,
        ],
    };
    let entries = entries(&Kind::of(cx).lines(), cx);
    let mut is_open = true;
    let id = Id::unique("viewer menu");
    let chosen = Menu::at(ui, id, pos2(x, y) / cx.scale, &mut is_open)
        .name(&t!("cmd-view-context-menu"))
        .show(&entries);
    if let Some(command) = chosen {
        out.commands.push(command.clone());
        is_open = false;
    }
    if !is_open {
        // A right click beside the menu moves it there.
        let again = chosen
            .is_none()
            .then(|| clicked_again(ui, region, cx.scale));
        state.at.set(again.flatten().map(Place::Pointer));
        // Without this the picture would keep the last sight of the menu.
        ui.ctx().request_repaint();
    }
}

fn clicked_again(ui: &Ui, region: Rect, scale: f32) -> Option<[f32; 2]> {
    let at = ui.input(|input| {
        let pointer = &input.pointer;
        let at = pointer.interact_pos();
        at.filter(|_| pointer.secondary_clicked())
    })?;
    let [x, y] = [at.x * scale, at.y * scale];
    let is_inside = (region.x..region.x + region.width).contains(&x)
        && (region.y..region.y + region.height).contains(&y);
    is_inside.then_some([x, y])
}

fn entries(lines: &[&Line], cx: &ScreenCx<'_>) -> Vec<MenuEntry<Command>> {
    let mut entries = Vec::new();
    for line in lines {
        match line {
            Do(command) => entries.extend(entry(command, None, cx)),
            Named(command, title) => entries.extend(entry(command, Some(*title), cx)),
            Sub(title, inside) => {
                let inside: Vec<&Line> = inside.iter().collect();
                entries.push(MenuEntry::SubMenu {
                    title: title.text(),
                    entries: self::entries(&inside, cx),
                });
            }
            Bar => {
                let bar = cx.window.viewer.view.as_ref().map(|view| view.controller());
                let controls = bar.map(|bar| bar.controls).unwrap_or_default();
                entries.extend(controls.into_iter().filter_map(|control| match control {
                    Control::Menu(menu) => Some(MenuEntry::SubMenu {
                        title: menu.title,
                        entries: menu.entries.into_iter().map(translated).collect(),
                    }),
                    _ => None,
                }));
            }
            // Not at the start and not twice.
            Rule => {
                if !matches!(entries.last(), None | Some(MenuEntry::Line)) {
                    entries.push(MenuEntry::Line);
                }
            }
        }
    }
    if entries.last() == Some(&MenuEntry::Line) {
        entries.pop();
    }
    entries
}

/// An entry of the controller, which knows nothing of commands.
fn translated(entry: MenuEntry<ControlAction>) -> MenuEntry<Command> {
    match entry {
        MenuEntry::Item(item) => MenuEntry::Item(fm_ui::widgets::MenuItem {
            action: Command {
                arg: item.action.arg.map(Into::into),
                ..Command::new(item.action.command)
            },
            title: item.title,
            key: item.key,
            icon: item.icon,
            state: item.state,
        }),
        MenuEntry::Line => MenuEntry::Line,
        MenuEntry::SubMenu { title, entries } => MenuEntry::SubMenu {
            title,
            entries: entries.into_iter().map(translated).collect(),
        },
    }
}

fn entry(name: &str, title: Option<TextId>, cx: &ScreenCx<'_>) -> Option<MenuEntry<Command>> {
    let command = commands::parse(name)?;
    let def = commands::find(command.id.0)?;
    let state = (def.state)(&StateCx {
        engine: cx.engine,
        window: cx.window,
    });
    let running = running(def.name, cx);
    let title = match (title, running) {
        (Some(title), _) => title.text(),
        (None, Some(title)) => title.text(),
        (None, None) => text::format(&title_id(def.name), &[]),
    };
    let key = Keymap::current().keys_of(&command).next();
    let key = key.map(|key| key.to_string());
    let mut entry = MenuEntry::item(command, title);
    if let Some(key) = key {
        entry = entry.key(key);
    }
    Some(match state {
        // It comes with another batch and keeps its key until then.
        CommandState::Disabled(NOT_YET) => entry.disabled(""),
        CommandState::Disabled(reason) => entry.disabled(reason.text()),
        CommandState::Checked(on) if running.is_none() => entry.checked(on),
        CommandState::Checked(_) | CommandState::Enabled => entry,
    })
}

/// The title of a command that plays or pauses, by what it does next. It has no check mark.
fn running(name: &str, cx: &ScreenCx<'_>) -> Option<TextId> {
    let viewer = &cx.window.viewer;
    let (runs, pause, play) = match name {
        "image.pause_animation" => {
            let stage = viewer.stage.borrow();
            let runs = anim_bar::animation(&stage).is_some_and(|player| !player.is_paused());
            (runs, "viewer-pause-animation", "viewer-play-animation")
        }
        #[cfg(feature = "video")]
        "playback.toggle" => {
            let runs = viewer.film.is_playing();
            (runs, "cmd-playback-pause", "cmd-playback-play")
        }
        _ => return None,
    };
    Some(TextId(if runs { pause } else { play }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(lines: &[&Line]) {
        for line in lines {
            match line {
                Do(name) | Named(name, _) => {
                    // Without films or models their commands do not exist.
                    let area = name.split('.').next().unwrap_or_default();
                    let is_left_out = area == "playback" && !cfg!(feature = "video")
                        || area == "model" && !cfg!(feature = "model3d");
                    assert!(is_left_out || commands::parse(name).is_some(), "{name}");
                }
                Sub(title, inside) => {
                    assert_ne!(title.text(), title.0, "no text");
                    check(&inside.iter().collect::<Vec<_>>());
                }
                Bar | Rule => {}
            }
        }
    }

    #[test]
    fn every_entry_is_a_command() {
        for kind in [
            Kind::Picture,
            Kind::Animated,
            Kind::Document,
            Kind::Film,
            Kind::Song,
            Kind::Model,
            Kind::Nothing,
        ] {
            check(&kind.lines());
        }
    }
}
