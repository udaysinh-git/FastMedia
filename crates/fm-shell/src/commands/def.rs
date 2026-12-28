use std::path::PathBuf;
use std::time::Instant;

use fm_engine::Engine;
use fm_gpu::Rect;
use fm_ui::TextId;

use crate::open::OpenRequest;
use crate::settings::Change;
use crate::state::WindowState;

/// One command. Lives in the slice of its area for the life of the program.
#[derive(Clone, Copy)]
pub struct CommandDef {
    /// `area.verb`, for instance `nav.next`. Used in `keys.toml` and never translated. The title is
    /// the text `cmd-nav-next`.
    pub name: &'static str,
    /// Where its keys count. The palette lists it in these contexts too.
    pub contexts: Contexts,
    pub repeat: Repeat,
    pub menu: Option<MenuPath>,
    /// Listed in the command palette. A command needs this or a menu entry.
    pub palette: bool,
    /// Runs on the interface thread and must not block: slow work goes to the engine.
    pub run: fn(&mut CommandCx<'_>) -> Outcome,
    /// Asked for menus, buttons and the palette, often several times per frame.
    pub state: fn(&StateCx<'_>) -> CommandState,
}

impl CommandDef {
    /// Of a command of the browser that is still to come, see [`not_yet`].
    pub const fn planned(name: &'static str, contexts: Contexts) -> Self {
        not_yet(name, contexts)
    }
}

/// A command that is still to come. It has its name, its title and its keys, and tells the user that
/// it is not there yet.
pub const fn not_yet(name: &'static str, contexts: Contexts) -> CommandDef {
    CommandDef {
        name,
        contexts,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run: |_| Outcome::Refused(NOT_YET),
        state: |_| CommandState::Disabled(NOT_YET),
    }
}

pub const NOT_YET: TextId = TextId("app-not-yet");

/// The name of a command that exists. [`super::parse`] makes one from the text of a key file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct CommandId(pub &'static str);

/// A command on its way to [`super::run`], from a key, a button, a menu or a screen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Command {
    pub id: CommandId,
    /// The part after the space in a binding such as `"playback.seek 5"`.
    pub arg: Option<Box<str>>,
}

impl Command {
    pub const fn new(name: &'static str) -> Self {
        Self {
            id: CommandId(name),
            arg: None,
        }
    }
}

bitflags::bitflags! {
    /// Where a binding counts. The search goes from the specific to the general, which is the order
    /// of the bits.
    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
    pub struct Contexts: u16 {
        const TOOL = 1 << 0;
        /// While one runs, whatever it shows.
        const SLIDESHOW = 1 << 1;
        /// The short viewer on Space, whatever it shows.
        const LOOK = 1 << 2;
        const COMPARE = 1 << 3;
        const MODEL = 1 << 4;
        const PANORAMA = 1 << 5;
        /// Video and audio.
        const PLAYBACK = 1 << 6;
        /// Something with pages. The keys of a picture count there too.
        const DOCUMENT = 1 << 7;
        const IMAGE = 1 << 8;
        /// Every media type.
        const VIEWER = 1 << 9;
        const BROWSER = 1 << 10;
        const EVERYWHERE = 1 << 11;
    }
}

/// What a held key does.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Repeat {
    #[default]
    Ignored,
    Allowed,
}

/// A place in the menus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MenuPath {
    /// Titles from the menu bar inwards.
    pub path: &'static [TextId],
    /// Entries of one group stand together, with a line between groups in rising order.
    pub group: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandState {
    Enabled,
    /// Enabled, with a check mark or without one.
    Checked(bool),
    /// The reason, for instance "nothing changed".
    Disabled(TextId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Done,
    /// Does not apply right now. The key goes on to the next context.
    Ignored,
    /// The user is told why.
    Refused(TextId),
}

/// All that a command may change.
pub struct CommandCx<'a> {
    pub engine: &'a Engine,
    /// The window that has the focus.
    pub window: &'a mut WindowState,
    pub arg: Option<&'a str>,
    /// Area of the media in physical pixels of the window.
    pub viewport: Rect,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    /// Time of the input or the frame. Read no other clock.
    pub now: Instant,
    /// Run after this command, in order.
    pub commands: &'a mut Vec<Command>,
    /// What concerns more than this window. Carried out after the command has returned.
    pub requests: &'a mut Vec<Request>,
}

/// For [`CommandDef::state`].
pub struct StateCx<'a> {
    pub engine: &'a Engine,
    pub window: &'a WindowState,
}

/// Work for the event loop, which owns the windows.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Request {
    /// The keys of the user, in place of those of now.
    Keys(fm_config::Keys),
    Quit,
    CloseWindow,
    NewWindow,
    SetFullScreen(bool),
    SetOnTop(bool),
    Open(OpenRequest),
    /// Shows files in the viewer of the same window.
    OpenHere(Vec<PathBuf>),
    /// Shows a folder in the browser of the same window.
    OpenFolder(PathBuf),
    /// Puts a text on the clipboard.
    CopyText(String),
    /// New values of settings, for all windows and for the file.
    Change(Vec<Change>),
    /// Opens `settings.toml` in the editor of the system.
    ShowSettingsFile,
}
