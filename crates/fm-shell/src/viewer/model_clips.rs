//! The animations of a model: which clip plays, and its part of the bar.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_3d::Posed;
use fm_model::Scene;
use fm_ui::controller::{Control, ControlAction, ControlMenu, ControllerModel, Track};
use fm_ui::t;
use fm_ui::theme::icon;
use fm_ui::timeline::TimelineModel;
use fm_ui::widgets::MenuEntry;

use super::anim_bar::speed_text;
use super::controls::{Playing, button};

const SPEEDS: [f32; 6] = [0.1, 0.25, 0.5, 1.0, 1.5, 2.0];
/// After a frame this late the clip goes on from where it was.
const LATEST: Duration = Duration::from_millis(250);
/// Seconds of one step of the wheel over the bar.
const NOTCH: f32 = 0.1;

/// Plays the clips of one model.
pub(crate) struct Player {
    scene: Arc<Scene>,
    clip: usize,
    /// In the clip.
    seconds: f32,
    pub runs: bool,
    pub repeats: bool,
    pub speed: f32,
    /// Of the last frame in which it played.
    last: Option<Instant>,
    /// Belongs to `seconds`.
    posed: Option<Posed>,
}

impl Player {
    /// `None` for a model that does not move.
    pub fn new(scene: &Arc<Scene>, runs: bool) -> Option<Self> {
        scene.rig.as_ref().filter(|rig| !rig.clips.is_empty())?;
        let mut player = Self {
            scene: Arc::clone(scene),
            clip: 0,
            seconds: 0.0,
            runs,
            repeats: true,
            speed: 1.0,
            last: None,
            posed: None,
        };
        player.seek(0.0);
        Some(player)
    }

    pub fn posed(&self) -> Option<&Posed> {
        self.posed.as_ref()
    }

    pub fn clip(&self) -> usize {
        self.clip
    }

    fn count(&self) -> usize {
        self.scene.rig.as_ref().map_or(0, |rig| rig.clips.len())
    }

    /// In seconds.
    pub fn length(&self) -> f32 {
        let clips = self.scene.rig.as_ref().map(|rig| &rig.clips);
        let clip = clips.and_then(|clips| clips.get(self.clip));
        clip.map_or(0.0, |clip| clip.length)
    }

    pub fn seconds(&self) -> f32 {
        self.seconds
    }

    fn name(&self, clip: usize) -> String {
        let clips = self.scene.rig.as_ref().map(|rig| &rig.clips);
        let found = clips.and_then(|clips| clips.get(clip));
        match found.map(|clip| clip.name.trim()) {
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => t!("model-clip", number = (clip + 1).to_string()),
        }
    }

    /// `Walk    2 / 3`
    pub fn told(&self) -> String {
        let (number, count) = (self.clip + 1, self.count());
        format!("{}    {number} / {count}", self.name(self.clip))
    }

    pub fn seek(&mut self, seconds: f32) {
        self.seconds = if seconds.is_finite() {
            seconds.clamp(0.0, self.length())
        } else {
            0.0
        };
        let pose = self.scene.pose(self.clip, self.seconds);
        self.posed = pose.map(|pose| Posed {
            scene: Arc::clone(&self.scene),
            pose: Arc::new(pose),
        });
    }

    /// Begins another clip. Returns false when there is none with this number.
    pub fn choose(&mut self, clip: usize) -> bool {
        if clip >= self.count() {
            return false;
        }
        self.clip = clip;
        self.seek(0.0);
        true
    }

    /// The clip after this one or before it, and round at the ends.
    pub fn go(&mut self, forward: bool) {
        let count = self.count().max(1);
        let by = if forward { 1 } else { count - 1 };
        self.choose((self.clip + by) % count);
    }

    pub fn toggle(&mut self) {
        self.runs = !self.runs;
        self.last = None;
        if self.runs && !self.repeats && self.seconds >= self.length() {
            self.seek(0.0);
        }
    }

    /// Once per frame. Returns whether the model has moved. While it is paused nothing asks for a
    /// frame.
    pub fn step(&mut self, now: Instant) -> bool {
        if !self.runs {
            self.last = None;
            return false;
        }
        let passed = self.last.replace(now).map_or(Duration::ZERO, |last| {
            now.saturating_duration_since(last).min(LATEST)
        });
        let length = self.length();
        let mut next = self.seconds + passed.as_secs_f32() * self.speed;
        if next >= length {
            if self.repeats && length > 0.0 {
                next %= length;
            } else {
                next = length;
                self.runs = false;
            }
        }
        self.seek(next);
        true
    }

    pub fn playing(&self) -> Playing {
        Playing {
            runs: self.runs,
            position: Duration::from_secs_f32(self.seconds),
            ..Playing::default()
        }
    }
}

/// Puts play, the clips, the speed and a timeline to the rest of the bar.
pub(super) fn add(bar: &mut ControllerModel, player: Option<&Player>) {
    let Some(player) = player else { return };
    bar.timeline = Some(Track {
        model: TimelineModel {
            position: Duration::from_secs_f32(player.seconds),
            length: Duration::from_secs_f32(player.length()),
            ..TimelineModel::default()
        },
        scrub: "model.seek_to",
        seek: "model.seek_to",
        step: "model.seek",
        notch: NOTCH,
    });
    let icon = if player.runs {
        icon::PAUSE_FILL
    } else {
        icon::PLAY_FILL
    };
    let mut play = button("model.play", icon);
    play.large = true;
    let clips = (0..player.count()).map(|clip| {
        let action = ControlAction::with("model.clip", clip + 1);
        MenuEntry::item(action, player.name(clip)).checked(clip == player.clip)
    });
    let clips = ControlMenu {
        title: t!("model-animation"),
        text: t!("model-animation"),
        icon: Some(icon::FILM_STRIP),
        entries: clips.collect(),
    };
    let speeds = SPEEDS.into_iter().map(|speed| {
        let action = ControlAction::with("model.clip_speed", speed);
        let title = t!("playback-times", value = speed_text(speed.into()));
        MenuEntry::item(action, title).checked((speed - player.speed).abs() < 0.005)
    });
    let repeat = ControlAction::new("model.repeat_clip");
    let repeat = MenuEntry::item(repeat, t!("cmd-model-repeat-clip")).checked(player.repeats);
    let now = t!("playback-times", value = speed_text(player.speed.into()));
    let speeds = ControlMenu {
        title: t!("playback-speed"),
        text: now,
        icon: None,
        entries: speeds.chain([MenuEntry::Line, repeat]).collect(),
    };
    let own = [
        Control::Button(play),
        Control::Menu(clips),
        Control::Menu(speeds),
        Control::Gap,
    ];
    bar.controls.splice(0..0, own);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fm_core::Cancel;

    use super::*;

    fn fox(runs: bool) -> Player {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus/animated/Fox.glb");
        let scene = fm_model::open(Path::new(file), &Cancel::new()).unwrap();
        Player::new(&Arc::new(scene), runs).unwrap()
    }

    #[test]
    fn a_clip_goes_round_and_stops_at_its_end_when_told() {
        let mut fox = fox(true);
        fox.go(true);
        assert_eq!(fox.told(), "Walk    2 / 3");
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        for time in (0..=800).step_by(100) {
            assert!(fox.step(at(time)));
        }
        let round = 0.8 - fox.length();
        assert!((fox.seconds() - round).abs() < 1e-3, "{}", fox.seconds());
        fox.repeats = false;
        for time in (900..2000).step_by(100) {
            fox.step(at(time));
        }
        assert_eq!((fox.runs, fox.seconds()), (false, fox.length()));
        fox.go(false);
        fox.go(false);
        assert_eq!(fox.told(), "Run    3 / 3");
    }

    #[test]
    fn a_paused_model_asks_for_no_frame() {
        let mut fox = fox(false);
        let before = Arc::clone(&fox.posed().unwrap().pose);
        let now = Instant::now();
        assert!(!fox.step(now) && !fox.step(now + Duration::from_secs(1)));
        assert!(Arc::ptr_eq(&before, &fox.posed().unwrap().pose));
    }
}
