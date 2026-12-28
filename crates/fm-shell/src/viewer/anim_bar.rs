//! The controller of a picture: zoom, fit and turns, and for an animated picture play, frames and
//! speed before them.

use std::time::Duration;

use fm_canvas::{FitMode, FramePlayer, MAX_ZOOM, MIN_ZOOM};
use fm_ui::controller::{
    Control, ControlAction, ControlMenu, ControlNumber, ControlSlider, ControlText,
};
use fm_ui::t;
use fm_ui::text;
use fm_ui::theme::icon;
use fm_ui::widgets::MenuEntry;

use super::controls::{Playing, button};
use super::{Stage, ViewerState};
use crate::commands::{Command, title_id};
use crate::input::Keymap;

const SPEEDS: [f64; 7] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0];
const FITS: [(&str, FitMode); 6] = [
    ("view.fit.actual", FitMode::Actual),
    ("view.fit.shrink", FitMode::Shrink),
    ("view.fit.all", FitMode::All),
    ("view.fit.fill", FitMode::Fill),
    ("view.fit.width", FitMode::Width),
    ("view.fit.height", FitMode::Height),
];

/// The frames of the picture on screen, when it has more than one.
pub(super) fn animation(stage: &Stage) -> Option<&FramePlayer> {
    let player = stage.frames.as_ref()?;
    // Most files with one frame say so only when they are read.
    (player.position().1.unwrap_or(0) > 1).then_some(player)
}

impl ViewerState {
    /// `2 / 6`
    #[cfg(feature = "automation")]
    pub(crate) fn frame_text(&self) -> Option<String> {
        animation(&self.stage.borrow()).map(frame_text)
    }
}

/// For the controller, which writes the number of the frame.
pub(super) fn playing(viewer: &ViewerState) -> Playing {
    #[cfg(feature = "model3d")]
    if let Some(playing) = viewer.model.playing() {
        return playing;
    }
    let stage = viewer.stage.borrow();
    let Some(player) = animation(&stage) else {
        return Playing::default();
    };
    let (index, count) = player.position();
    Playing {
        runs: !player.is_paused(),
        // Not a time. Another number of frames shows at once, another frame when it is due.
        position: Duration::from_secs(count.unwrap_or(0).into())
            + Duration::from_micros(index.into()),
        ..Playing::default()
    }
}

fn frame_text(player: &FramePlayer) -> String {
    let (index, count) = player.position();
    t!(
        "viewer-frame-of",
        frame = (index + 1).to_string(),
        total = count.unwrap_or(0).to_string()
    )
}

/// `1`, `1.25`
pub(crate) fn speed_text(speed: f64) -> String {
    let text = format!("{speed:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(super) fn controls(stage: &Stage) -> Vec<Control> {
    let mut controls = Vec::new();
    let extra = animation(stage).is_some();
    if let Some(player) = animation(stage) {
        frames(player, &mut controls);
        controls.push(Control::Fill);
    }
    let zoom = (stage.camera.zoom() * 100.0).round();
    let range = (MIN_ZOOM * 100.0).min(zoom)..=(MAX_ZOOM * 100.0).max(zoom);
    controls.extend([
        Control::Button(button("view.zoom_out", icon::MAGNIFYING_GLASS_MINUS)),
        Control::Number(ControlNumber {
            command: "view.zoom_to",
            title: t!("viewer-zoom"),
            value: zoom,
            range,
            unit: "%",
        }),
        Control::Button(button("view.zoom_in", icon::MAGNIFYING_GLASS_PLUS)),
        Control::Menu(fit_menu(stage.camera.fit())),
        Control::Gap,
    ]);
    if !extra {
        controls.extend([
            Control::Button(button("image.rotate_left", icon::ARROW_COUNTER_CLOCKWISE)),
            Control::Button(button("image.rotate_right", icon::ARROW_CLOCKWISE)),
            Control::Fill,
        ]);
    }
    for (command, icon) in [
        ("view.compare", icon::SQUARE_SPLIT_HORIZONTAL),
        ("view.slideshow", icon::SLIDESHOW),
    ] {
        controls.push(Control::Extra(button(command, icon)));
    }
    controls
}

fn frames(player: &FramePlayer, controls: &mut Vec<Control>) {
    let (index, count) = player.position();
    let count = count.unwrap_or(1).max(1);
    let mut play = button(
        "image.pause_animation",
        if player.is_paused() {
            icon::PLAY_FILL
        } else {
            icon::PAUSE_FILL
        },
    );
    play.large = true;
    play.title = if player.is_paused() {
        t!("viewer-play-animation")
    } else {
        t!("viewer-pause-animation")
    };
    let total = count.to_string();
    let longest = t!(
        "viewer-frame-of",
        frame = "0".repeat(total.len()),
        total = "0".repeat(total.len())
    );
    controls.extend([
        Control::Button(button("image.previous_frame", icon::CARET_LEFT)),
        Control::Button(play),
        Control::Button(button("image.next_frame", icon::CARET_RIGHT)),
        Control::Text(ControlText {
            title: t!("viewer-frame"),
            text: frame_text(player),
            longest,
        }),
        Control::Scrubber(ControlSlider {
            parts: 1.0,
            command: "image.show_frame",
            step: "image.next_frame",
            notch: 1.0,
            title: t!("viewer-frame"),
            value: (index + 1) as f32,
            range: 1.0..=count as f32,
            idle: false,
        }),
        Control::Menu(speed_menu(player.speed())),
    ]);
}

fn speed_menu(speed: f64) -> ControlMenu {
    let entry = |one: f64| {
        let title = t!("playback-times", value = speed_text(one));
        let action = ControlAction::with("image.set_speed", one);
        MenuEntry::item(action, title).checked((one - speed).abs() < 0.005)
    };
    ControlMenu {
        slider: None,
        title: t!("playback-speed"),
        text: t!("playback-times", value = speed_text(speed)),
        icon: None,
        entries: SPEEDS.into_iter().map(entry).collect(),
    }
}

fn fit_menu(fit: FitMode) -> ControlMenu {
    let entry = |(command, mode): (&'static str, FitMode)| {
        let title = text::format(&title_id(command), &[]);
        let entry = MenuEntry::item(ControlAction::new(command), title).checked(mode == fit);
        match Keymap::current().keys_of(&Command::new(command)).next() {
            Some(key) => entry.key(key.to_string()),
            None => entry,
        }
    };
    ControlMenu {
        slider: None,
        title: t!("viewer-menu-fit"),
        text: t!("viewer-menu-fit"),
        icon: Some(icon::FRAME_CORNERS),
        entries: FITS.into_iter().map(entry).collect(),
    }
}
