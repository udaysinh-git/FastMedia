//! Replays named commands from `--script <file>` for tests, 03 section 11.
//!
//! One step per line. `#` starts a comment. Paths count from the working folder.
//!
//! ```text
//! open pictures/a.jpg
//! wait idle
//! run nav.next
//! expect counter "2 / 5"
//! ```
//!
//! | step | meaning |
//! | --- | --- |
//! | `open <path>` | opens a file or a folder in the window |
//! | `wait idle` | until folder and picture are there and nothing moves |
//! | `wait <ms>` | a pause |
//! | `wait flight <percent>` | until a picture has come this far, 0 in the grid, 100 in the viewer |
//! | `speed <factor>` | of all movements, from 0.1 to 2 |
//! | `run <command>` | as in `keys.toml`, for instance `view.pan right` |
//! | `send <command>` | the same from another thread, a second later, as a system menu does |
//! | `move <x> <y>` | the pointer, in physical pixels |
//! | `move bottom` | near the lower edge, where the controller comes from |
//! | `move timeline <percent>`, `move play` | a part of the controller |
//! | `move menu <title>` | the button of a menu in the controller |
//! | `move edge <panel>` | where the pointer calls `filmstrip`, `tools` or `info` |
//! | `move frame <n>` | the item with this position in the filmstrip, counted from 1 |
//! | `wheel <notches> [ctrl]` | above zero is up |
//! | `press`, `release` | the left button, or with `right` the right one |
//! | `move server <name>` | a row in the list of places |
//! | `move setting <key>` | the control of a setting on screen |
//! | `type <text>` | into the field that has the focus |
//! | `key <name>` | a key for the interface, such as `Enter` or `ctrl+Enter` |
//! | `chord <key>` | runs what the key means now, as `keys.toml` writes it |
//! | `move binding <command>` | the button for another key of a command, in the list of keys |
//! | `expect keys "<text>"` | the first row of that list as `title: keys`, or in the dialog `waits`, `free`, `conflict` or `elsewhere` |
//! | `expect palette "<text>"` | the chosen row as `title, key`, or `closed` |
//! | `fill search <text>` | types into the search of the settings page |
//! | `expect section\|settings\|setting "<text>"` | what the settings page shows, how many rows it lists, a setting as `key = value` |
//! | `fill <field> <text>` | types into the open dialog about a server, `$NAME` is taken from the environment |
//! | `choose <button>` | presses a button of that dialog, for instance `test` or `save` |
//! | `expect dialog\|tested\|place\|folder "<text>"` | the open dialog, the last test, the state of the place, the address on screen |
//! | `expect name\|counter\|zoom\|size\|error\|mode\|selected\|playback\|time\|controller\|stats\|panels\|volume\|canvas\|device "<text>"` | asks again for a while |
//! | `drop <path>` | a file from another program falls on the window |
//! | `expect subtitles "<text>"` | the chosen track, or `off` |
//! | `expect slideshow "<text>"` | `on`, `paused` or `off` |
//! | `expect music "<name>"` | the song that plays while the browser is open |
//! | `keep`, `kept` | notes the place in the grid, and checks that it is the same |
//! | `shot <path>` | writes the frame as a PNG file |

use std::path::PathBuf;
use std::time::{Duration, Instant};

use fm_config::schema;
use fm_core::{DecodeError, GridSource as _, ItemId, ListState, Quality};
use fm_engine::Engine;
use fm_ui::edge::Side;
use fm_ui::grid::Selection;
use winit::dpi::PhysicalPosition;
use winit::event::{
    DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use winit::keyboard::ModifiersState;

use crate::commands::{self, Command, Outcome};
use crate::input::Chord;
use crate::places::{self, PlaceState};
use crate::state::{Mode, WindowState};
use crate::viewer::{Facts, edges, few, remember, slideshow};

/// No step takes longer, so a script always ends.
const PATIENCE: Duration = Duration::from_secs(20);
const LOOK_AGAIN: Duration = Duration::from_millis(20);
/// Nothing changes for this long at rest.
const QUIET: Duration = Duration::from_millis(200);

/// A script that runs in the first window. The loop asks it for the next step after each frame.
#[derive(Debug)]
pub struct Script {
    /// With their line numbers.
    steps: Vec<(usize, Step)>,
    next: usize,
    /// When the step was reached.
    since: Option<Instant>,
    /// The window has been at rest since then.
    quiet: Option<Instant>,
    /// Scroll position, focus and selection of the grid.
    kept: Option<(f64, Option<ItemId>, Selection)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Open(PathBuf),
    Idle,
    Pause(Duration),
    Flight(f32),
    Speed(f32),
    Run(Command),
    Send(String),
    Move(f64, f64),
    MoveTo(Place),
    Wheel(f32, bool),
    Button(ElementState, MouseButton),
    /// Text and keys for the interface.
    Type(Vec<egui::Event>),
    Chord(Chord),
    Fill(String, String),
    Choose(String),
    Expect(What, String),
    /// Key and value of a setting.
    ExpectSetting(String, String),
    Drop(PathBuf),
    Shot(PathBuf),
    Keep,
    Kept,
}

/// Parts of the window whose place depends on its size.
#[derive(Clone, Debug, PartialEq)]
enum Place {
    Server(String),
    Setting(String),
    Binding(String),
    Bottom,
    Timeline(f32),
    Play,
    Menu(String),
    Edge(Side),
    Frame(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum What {
    Name,
    Counter,
    Page,
    Zoom,
    Size,
    /// The kind of the error: `damaged`, `unsupported`, `source` or `other`.
    Error,
    /// `browser` or `viewer`.
    Mode,
    /// How many cells of the grid are chosen.
    Selected,
    /// `playing` or `paused`.
    Playback,
    /// The position as the timeline writes it: `0:03`.
    Time,
    /// Of an animated picture: `2 / 6`.
    Frame,
    /// The right click menu of the viewer, `open` or `closed`.
    Menu,
    /// `shown` or `hidden`.
    Controller,
    /// The name of the chosen track, or `off`.
    Subtitles,
    /// What the title strip says about a model.
    Stats,
    /// `form`, `login`, `trust`, `remove` or `none`.
    Dialog,
    /// `works` or `failed`.
    Tested,
    /// `idle`, `connecting`, `connected`, `offline`, `login` or `trust`.
    Place,
    /// The names from the disk or the server to the folder, with ` / ` between them.
    Folder,
    /// The list of keys on the settings page.
    Keys,
    /// The chosen row of the palette, or `closed`.
    Palette,
    /// The open section of the settings page, `search` or `closed`.
    Section,
    /// How many settings the page lists.
    Settings,
    /// The open panels at the edges: `filmstrip, tools, info` or `none`.
    Panels,
    /// In percent, without a decimal.
    Volume,
    /// The colour around the picture, such as `dark`.
    Canvas,
    /// The chosen sound device, as mpv names it.
    Device,
    /// `on`, `paused` or `off`.
    Slideshow,
    /// The file of the song that plays in the browser.
    Music,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScriptStep {
    /// Run it, then report through [`Script::ran`].
    Run(Command),
    /// From another thread, a second later. Do not ask again until a frame is drawn.
    Send(String),
    Open(PathBuf),
    /// Input as from the system.
    Input(Vec<WindowEvent>),
    /// The same for the interface alone.
    Type(Vec<egui::Event>),
    Chord(Chord),
    Shot(PathBuf),
    /// Of all movements.
    Speed(f32),
    /// Ask again after the next frame or at this time.
    Wait(Option<Instant>),
    /// End the program with this result.
    End(Result<(), String>),
}

impl Script {
    /// Reads the whole file. The error names the line.
    pub fn load(file: PathBuf) -> Result<Self, String> {
        let text = std::fs::read_to_string(&file);
        let text = text.map_err(|error| format!("{}: {error}", file.display()))?;
        Self::parse(&text)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let lines = (1..).zip(text.lines().map(str::trim));
        let lines = lines.filter(|(_, line)| !line.is_empty() && !line.starts_with('#'));
        let steps = lines.map(|(number, line)| match step(line) {
            Some(step) => Ok((number, step)),
            None => Err(format!("line {number} is no step: {line}")),
        });
        Ok(Self {
            steps: steps.collect::<Result<_, _>>()?,
            next: 0,
            since: None,
            quiet: None,
            kept: None,
        })
    }

    pub fn next(&mut self, window: &WindowState, engine: &Engine, now: Instant) -> ScriptStep {
        let Some((line, step)) = self.steps.get(self.next).cloned() else {
            return ScriptStep::End(Ok(()));
        };
        let since = *self.since.get_or_insert(now);
        let fail = |text: String| ScriptStep::End(Err(format!("line {line}: {text}")));
        let done = match step {
            Step::Idle => {
                let waits = awaited(window, engine);
                let quiet = waits.is_empty().then(|| *self.quiet.get_or_insert(now));
                self.quiet = quiet;
                if quiet.is_none() && now >= since + PATIENCE {
                    return fail(format!("waited too long for {}", waits.join(" and ")));
                }
                quiet.is_some_and(|quiet| now >= quiet + QUIET)
            }
            Step::Pause(length) if now < since + length => {
                return ScriptStep::Wait(Some(since + length));
            }
            Step::Pause(_) => true,
            Step::Flight(part) => window.flights.has_come(part),
            // The controller may still be on its way.
            Step::MoveTo(to) => match find_place(to, window, engine) {
                Some([x, y]) => {
                    self.advance();
                    return ScriptStep::Input(vec![pointer(x.into(), y.into())]);
                }
                None => false,
            },
            Step::Keep => {
                self.kept = Some(place(window));
                true
            }
            Step::Kept => {
                let now = Some(place(window));
                if self.kept != now {
                    return fail(format!("the grid was {:?} and is {now:?}", self.kept));
                }
                true
            }
            Step::Fill(field, text) => {
                // Never in a message: it can be a password.
                let text = match text.strip_prefix('$') {
                    Some(name) => match std::env::var(name) {
                        Ok(value) => value,
                        Err(_) => return fail(format!("{name} is not in the environment")),
                    },
                    None => text,
                };
                if !window.page.fill(&field, &text) && !window.places.fill(&field, &text) {
                    if now >= since + PATIENCE {
                        return fail(format!("no dialog has the field {field}"));
                    }
                    return ScriptStep::Wait(Some(now + LOOK_AGAIN));
                }
                self.advance();
                // The window draws the text with the next input.
                return ScriptStep::Input(vec![pointer(1.0, 1.0)]);
            }
            Step::Choose(button) => {
                if !window.page.press(&button) {
                    window.places.press(&button);
                }
                self.advance();
                return ScriptStep::Input(vec![pointer(2.0, 2.0)]);
            }
            Step::Expect(what, wanted) => {
                let found = find(what, window, engine);
                if found.as_deref() != Some(&*wanted) && now >= since + PATIENCE {
                    return fail(format!("{what:?} is {found:?} and not {wanted:?}"));
                }
                found.as_deref() == Some(&*wanted)
            }
            Step::ExpectSetting(key, wanted) => {
                let found = schema::find(&key);
                let found = found.map(|setting| window.settings.get(setting).to_string());
                if found.as_deref() != Some(&*wanted) && now >= since + PATIENCE {
                    return fail(format!("{key} is {found:?} and not {wanted:?}"));
                }
                found.as_deref() == Some(&*wanted)
            }
            step => {
                self.advance();
                return match step {
                    Step::Run(command) => ScriptStep::Run(command),
                    Step::Send(command) => ScriptStep::Send(command),
                    Step::Open(path) => ScriptStep::Open(path),
                    Step::Drop(path) => ScriptStep::Input(vec![WindowEvent::DroppedFile(path)]),
                    Step::Shot(path) => ScriptStep::Shot(path),
                    Step::Chord(chord) => ScriptStep::Chord(chord),
                    Step::Type(events) => ScriptStep::Type(events),
                    Step::Speed(speed) => ScriptStep::Speed(speed),
                    Step::Move(x, y) => ScriptStep::Input(vec![pointer(x, y)]),
                    Step::Wheel(notches, ctrl) => ScriptStep::Input(wheel(notches, ctrl)),
                    Step::Button(state, button) => {
                        ScriptStep::Input(vec![WindowEvent::MouseInput {
                            device_id: DeviceId::dummy(),
                            state,
                            button,
                        }])
                    }
                    _ => ScriptStep::Wait(Some(now)),
                };
            }
        };
        if done {
            self.advance();
            return ScriptStep::Wait(Some(now));
        }
        if now >= since + PATIENCE {
            return fail("waited too long".into());
        }
        ScriptStep::Wait(Some(now + LOOK_AGAIN))
    }

    fn advance(&mut self) {
        self.next += 1;
        self.since = None;
        self.quiet = None;
    }

    /// What the command of the last step has given. A command that did nothing is no error, since
    /// scripts also try the ends of a folder.
    pub fn ran(&mut self, outcome: Outcome) {
        tracing::debug!(step = self.next, ?outcome, "the script ran a command");
    }
}

fn pointer(x: f64, y: f64) -> WindowEvent {
    WindowEvent::CursorMoved {
        device_id: DeviceId::dummy(),
        position: PhysicalPosition::new(x, y),
    }
}

fn find_place(place: Place, window: &WindowState, engine: &Engine) -> Option<[f32; 2]> {
    let controls = &window.viewer.controls;
    let (rect, part) = match place {
        // A little above the bar, so that nothing is under the pointer.
        Place::Bottom => return controls.zone().map(|zone| [300.0, zone + 2.0]),
        Place::Server(name) => return window.places.row(&name),
        Place::Binding(command) => return window.page.key_button(&command),
        Place::Setting(key) => return window.page.control(&key),
        Place::Timeline(part) => (controls.parts().timeline?, part),
        Place::Play => (controls.parts().play?, 0.5),
        Place::Menu(title) => (controls.menu(&title)?, 0.5),
        Place::Edge(side) => return Some(window.viewer.panels.caller(side)),
        Place::Frame(position) => {
            let set = few::set(window, engine)?;
            let item = set.item_at(position.checked_sub(1)?)?;
            return window.viewer.panels.frame_of(item);
        }
    };
    Some([rect.x + rect.width * part, rect.y + rect.height / 2.0])
}

fn wheel(notches: f32, ctrl: bool) -> Vec<WindowEvent> {
    let modifiers = |state: ModifiersState| WindowEvent::ModifiersChanged(state.into());
    let turn = WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: MouseScrollDelta::LineDelta(0.0, notches),
        phase: TouchPhase::Moved,
    };
    if ctrl {
        let none = modifiers(ModifiersState::empty());
        vec![modifiers(ModifiersState::CONTROL), turn, none]
    } else {
        vec![turn]
    }
}

fn step(line: &str) -> Option<Step> {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    let mut words = rest.split_whitespace();
    let step = match verb {
        "open" if !rest.is_empty() => Step::Open(rest.into()),
        "drop" if !rest.is_empty() => Step::Drop(rest.into()),
        "shot" if !rest.is_empty() => Step::Shot(rest.into()),
        "wait" if rest == "idle" => Step::Idle,
        "wait" if let Some(part) = rest.strip_prefix("flight ") => {
            Step::Flight(part.trim().parse::<f32>().ok()? / 100.0)
        }
        "speed" => Step::Speed(rest.parse().ok()?),
        "wait" => Step::Pause(Duration::from_millis(rest.parse().ok()?)),
        "send" => {
            commands::parse(rest)?;
            Step::Send(rest.into())
        }
        "run" => Step::Run(commands::parse(rest)?),
        "move" if rest == "bottom" => Step::MoveTo(Place::Bottom),
        "move" if rest == "play" => Step::MoveTo(Place::Play),
        "move" if rest.starts_with("menu ") => {
            Step::MoveTo(Place::Menu(rest.strip_prefix("menu ")?.into()))
        }
        "move" if let Some(name) = rest.strip_prefix("server ") => {
            Step::MoveTo(Place::Server(name.trim().into()))
        }
        "move" if let Some(command) = rest.strip_prefix("binding ") => {
            Step::MoveTo(Place::Binding(command.trim().into()))
        }
        "move" if let Some(key) = rest.strip_prefix("setting ") => {
            Step::MoveTo(Place::Setting(key.trim().into()))
        }
        "move" if let Some(part) = rest.strip_prefix("timeline ") => {
            Step::MoveTo(Place::Timeline(part.trim().parse::<f32>().ok()? / 100.0))
        }
        "move" if let Some(name) = rest.strip_prefix("edge ") => {
            Step::MoveTo(Place::Edge(edges::parse(name.trim())?))
        }
        "move" if let Some(position) = rest.strip_prefix("frame ") => {
            Step::MoveTo(Place::Frame(position.trim().parse().ok()?))
        }
        "move" => Step::Move(words.next()?.parse().ok()?, words.next()?.parse().ok()?),
        "wheel" => {
            let notches = words.next()?.parse().ok()?;
            Step::Wheel(notches, words.next() == Some("ctrl"))
        }
        "fill" => {
            let (field, text) = rest.split_once(' ')?;
            Step::Fill(field.into(), text.trim().into())
        }
        "type" if !rest.is_empty() => Step::Type(vec![egui::Event::Text(rest.into())]),
        "chord" => Step::Chord(rest.parse().ok()?),
        "key" => Step::Type(key_events(rest)?),
        "choose" if !rest.is_empty() => Step::Choose(rest.into()),
        "press" => Step::Button(ElementState::Pressed, mouse_button(rest)?),
        "keep" => Step::Keep,
        "kept" => Step::Kept,
        "expect" if let Some(rest) = rest.strip_prefix("setting ") => {
            let text = rest.trim().strip_prefix('"')?.strip_suffix('"')?;
            let (key, value) = text.split_once(" = ")?;
            Step::ExpectSetting(key.into(), value.into())
        }
        "release" => Step::Button(ElementState::Released, mouse_button(rest)?),
        "expect" => {
            let (what, text) = rest.split_once(' ')?;
            let what = match what {
                "name" => What::Name,
                "counter" => What::Counter,
                "page" => What::Page,
                "zoom" => What::Zoom,
                "size" => What::Size,
                "error" => What::Error,
                "mode" => What::Mode,
                "selected" => What::Selected,
                "playback" => What::Playback,
                "time" => What::Time,
                "frame" => What::Frame,
                "menu" => What::Menu,
                "controller" => What::Controller,
                "subtitles" => What::Subtitles,
                "stats" => What::Stats,
                "dialog" => What::Dialog,
                "tested" => What::Tested,
                "place" => What::Place,
                "folder" => What::Folder,
                "panels" => What::Panels,
                "keys" => What::Keys,
                "palette" => What::Palette,
                "section" => What::Section,
                "settings" => What::Settings,
                "volume" => What::Volume,
                "canvas" => What::Canvas,
                "device" => What::Device,
                "slideshow" => What::Slideshow,
                "music" => What::Music,
                _ => return None,
            };
            let text = text.trim().strip_prefix('"')?.strip_suffix('"')?;
            Step::Expect(what, text.into())
        }
        _ => return None,
    };
    Some(step)
}

/// `ctrl+Enter` pressed and released.
fn key_events(text: &str) -> Option<Vec<egui::Event>> {
    let mut modifiers = egui::Modifiers::NONE;
    let mut parts = text.split('+').rev();
    let key = egui::Key::from_name(parts.next()?)?;
    for part in parts {
        modifiers |= match part {
            // As the systems report it.
            "ctrl" if cfg!(target_os = "macos") => {
                egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND
            }
            "ctrl" => egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
            "shift" => egui::Modifiers::SHIFT,
            "alt" => egui::Modifiers::ALT,
            _ => return None,
        };
    }
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    Some(vec![event(true), event(false)])
}

fn mouse_button(name: &str) -> Option<MouseButton> {
    Some(match name {
        "" => MouseButton::Left,
        "right" => MouseButton::Right,
        _ => return None,
    })
}

fn place(window: &WindowState) -> (f64, Option<ItemId>, Selection) {
    let grid = &window.browser.grid;
    (grid.scroll(), window.focus, grid.selection.clone())
}

fn find(what: What, window: &WindowState, engine: &Engine) -> Option<String> {
    let item = window.focus.map(|item| engine.view(item));
    let mut item = item.unwrap_or_default();
    window.viewer.correct(window.focus, &mut item);
    let facts = Facts::new(window, engine, &item);
    match what {
        What::Name => Some(facts.name),
        What::Counter => facts.counter,
        What::Page => facts.page,
        What::Zoom => facts.percent(),
        #[cfg(feature = "model3d")]
        What::Size if window.viewer.model.is_open() => window.viewer.model.size(),
        What::Size => facts.dimensions(),
        What::Stats => Some(facts.stats.join(", ")).filter(|stats| !stats.is_empty()),
        What::Panels => Some(window.viewer.panels.names()),
        What::Keys => Some(window.page.key_shown()),
        What::Palette => Some(window.palette.shown()),
        What::Section => Some(window.page.name().into()),
        What::Settings => Some(window.page.rows().to_string()),
        What::Canvas => Some(remember::canvas(&window.viewer).into()),
        What::Device => Some(window.settings.playback.device.clone()),
        What::Slideshow => Some(slideshow::word(window).into()),
        What::Mode => Some(match window.mode {
            Mode::Browser => "browser".into(),
            Mode::Viewer { .. } => "viewer".into(),
            Mode::Look => "look".into(),
        }),
        What::Frame => window.viewer.frame_text(),
        What::Menu => Some(if window.viewer.parts.context.is_open() {
            "open".into()
        } else {
            "closed".into()
        }),
        What::Controller => Some(if window.viewer.controls.is_shown() {
            "shown".into()
        } else {
            "hidden".into()
        }),
        #[cfg(feature = "video")]
        What::Music => crate::viewer::queue::music_file(&window.viewer),
        #[cfg(feature = "model3d")]
        What::Playback | What::Time if window.viewer.model.playing().is_some() => {
            let playing = window.viewer.model.playing()?;
            Some(match what {
                What::Time => fm_ui::text::duration(playing.position),
                _ if playing.runs => "playing".into(),
                _ => "paused".into(),
            })
        }
        #[cfg(feature = "video")]
        What::Playback => window.viewer.film.playback().map(|now| {
            if now.is_playing() {
                "playing".into()
            } else {
                "paused".into()
            }
        }),
        #[cfg(feature = "video")]
        What::Time => {
            let now = window.viewer.film.playback();
            now.map(|now| fm_ui::text::duration(now.position))
        }
        #[cfg(feature = "video")]
        What::Subtitles => window.viewer.film.playback().map(|now| {
            let track = crate::viewer::subtitle_room::chosen(&now);
            track.map_or_else(|| "off".into(), crate::viewer::subtitle_room::name)
        }),
        #[cfg(not(feature = "video"))]
        What::Subtitles => None,
        #[cfg(feature = "video")]
        What::Volume => {
            let now = window.viewer.film.playback();
            now.map(|now| format!("{:.0}", now.volume))
        }
        #[cfg(not(feature = "video"))]
        What::Playback | What::Time | What::Volume | What::Music => None,
        What::Dialog => Some(window.places.shown().into()),
        What::Tested => window.places.tested().map(Into::into),
        What::Place => {
            let id = window.browser.target().and_then(places::id_of)?;
            Some(match places::state(&id) {
                PlaceState::Idle => "idle".into(),
                PlaceState::Connecting(_) => "connecting".into(),
                PlaceState::Connected => "connected".into(),
                PlaceState::Offline => "offline".into(),
                PlaceState::NeedsLogin => "login".into(),
                PlaceState::Untrusted => "trust".into(),
            })
        }
        What::Folder => {
            let trail = window.browser.folder().map(places::trail)?;
            let names: Vec<_> = trail.into_iter().rev().map(|(name, _)| name).collect();
            Some(names.join(" / "))
        }
        What::Selected => Some(window.browser.grid.selection.len().to_string()),
        What::Error => item.error.map(|error| {
            let kind = match &*error {
                DecodeError::Damaged { .. } => "damaged",
                DecodeError::Unsupported { .. } => "unsupported",
                DecodeError::Source(_) => "source",
                DecodeError::NeedsPassword => "locked",
                _ => "other",
            };
            kind.into()
        }),
    }
}

/// What the window still waits for. Nothing means that the folder is listed, the item is as good as
/// it gets for this window, and nothing moves.
fn awaited(window: &WindowState, engine: &Engine) -> Vec<String> {
    let set = window.set.and_then(|set| engine.snapshot(set));
    let in_browser = window.mode == Mode::Browser;
    let is_listed = set.is_some_and(|set| {
        !matches!(set.state, ListState::Listing { .. }) && (in_browser || set.len() > 0)
    });
    let mut waits = Vec::new();
    let mut need = |is_done: bool, what: &str| {
        if !is_done {
            waits.push(what.to_owned());
        }
    };
    need(is_listed, "the list of the folder");
    need(!window.flights.is_active(), "a flight");
    if in_browser {
        need(window.browser.is_settled(), "the browser");
    } else {
        let viewer = &window.viewer;
        let item = window.focus.map(|item| engine.view(item));
        need(item.is_some(), "an item in focus");
        let item = item.unwrap_or_default();
        if item.error.is_none() {
            need(item.quality >= Some(Quality::Fit), "the pixels");
            need(viewer.has_picture(), "the picture in the viewer");
        }
        need(viewer.view.is_some(), "the view of the picture");
        need(!viewer.is_loading(), "a model");
        need(!viewer.info.is_waiting(), "the info panel");
        need(!viewer.is_moving(), "the camera");
    }
    #[cfg(any(feature = "video", feature = "model3d"))]
    need(
        !crate::commands::media::clip::is_saving(),
        "a picture that is saved",
    );
    if !window.dirty.is_empty() {
        waits.push(format!("a frame for {}", window.dirty));
    }
    waits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_read_line_by_line() {
        let text = "# start\nopen a b.jpg\nwait idle\n\nrun nav.next\nwheel -1 ctrl\n\
                    expect counter \"2 / 5\"\nwait 50\nshot out.png\n";
        let steps = Script::parse(text).unwrap().steps;
        assert_eq!(steps[0], (2, Step::Open("a b.jpg".into())));
        assert_eq!(steps[2], (5, Step::Run(Command::new("nav.next"))));
        assert_eq!(steps[3].1, Step::Wheel(-1.0, true));
        assert_eq!(steps[4].1, Step::Expect(What::Counter, "2 / 5".into()));
        assert_eq!(steps.len(), 7);
    }

    #[test]
    fn mistakes_name_their_line() {
        for line in ["jump", "run nav.nowhere", "expect colour \"red\"", "wait"] {
            let error = Script::parse(&format!("wait idle\n{line}")).unwrap_err();
            assert!(error.starts_with("line 2"), "{error}");
        }
    }
}
