use std::collections::VecDeque;
use std::time::{Duration, Instant};

use egui::{Align2, Area, Context, Margin, Order, Ui, accesskit::Live, vec2};
use fm_motion::{Curve, Eased, Step, tokens};

use super::{Button, IconButton, Text, plate};
use crate::t;
use crate::theme::{ControlKind, Theme, icon, size, space};

const SHORT: Duration = Duration::from_secs(4);
const WITH_ACTION: Duration = Duration::from_secs(8);
/// Between the notice and what is below it.
const ABOVE: f32 = space::S12;

/// Something that happened, said in one sentence over the media.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Notice {
    pub text: String,
    /// The text of a button: `Undo`.
    pub action: Option<String>,
    /// Stays until the user answers it, for errors that need a decision.
    pub stays: bool,
    /// Takes the place of an older one about the same thing, whose button would be out of date.
    pub topic: Option<&'static str>,
}

impl Notice {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    pub fn stays(mut self) -> Self {
        self.stays = true;
        self
    }

    pub fn topic(mut self, topic: &'static str) -> Self {
        self.topic = Some(topic);
        self
    }

    fn length(&self) -> Option<Duration> {
        match self {
            Self { stays: true, .. } => None,
            Self { action: None, .. } => Some(SHORT),
            Self { .. } => Some(WITH_ACTION),
        }
    }
}

/// The user pressed the button of the notice with this number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoticeEvent(pub u64);

/// The notices of a window. One shows at a time and the others wait.
#[derive(Debug, Default)]
pub struct Notices {
    waiting: VecDeque<(u64, Notice)>,
    shown: Option<Shown>,
    last_number: u64,
}

#[derive(Debug)]
struct Shown {
    number: u64,
    notice: Notice,
    opacity: Eased,
    /// When it leaves by itself.
    until: Option<Instant>,
    /// The pointer or the focus is on it.
    held: bool,
    leaving: bool,
}

impl Notices {
    /// Adds a notice and returns its number. One that is still there with the same text is not
    /// repeated, its time starts again.
    pub fn push(&mut self, notice: Notice, now: Instant) -> u64 {
        if let Some(shown) = &mut self.shown
            && shown.notice == notice
            && !shown.leaving
        {
            shown.until = notice.length().map(|length| now + length);
            return shown.number;
        }
        if let Some((number, _)) = self.waiting.iter().find(|(_, waiting)| *waiting == notice) {
            return *number;
        }
        self.last_number += 1;
        if notice.topic.is_some() {
            self.waiting.retain(|(_, old)| old.topic != notice.topic);
            if let Some(shown) = &mut self.shown
                && shown.notice.topic == notice.topic
                && !shown.leaving
            {
                shown.number = self.last_number;
                shown.until = notice.length().map(|length| now + length);
                shown.notice = notice;
                return self.last_number;
            }
        }
        self.waiting.push_back((self.last_number, notice));
        self.last_number
    }

    /// Takes a notice away, for instance when the thing it names is over.
    pub fn dismiss(&mut self, number: u64) {
        self.waiting.retain(|(waiting, _)| *waiting != number);
        if let Some(shown) = &mut self.shown
            && shown.number == number
        {
            shown.until = None;
            shown.leaving = true;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_none() && self.waiting.is_empty()
    }

    /// Moves the time on, once per frame and before [`Notices::show`]. Returns how long the window
    /// may sleep: zero during a fade, `None` when nothing changes by itself.
    pub fn step(&mut self, now: Instant, step: Step) -> Option<Duration> {
        let fade = step.mode.fade_length(tokens::CLOSE_FADE);
        if let Some(shown) = &mut self.shown {
            let moving = shown.opacity.step(step.fade());
            if shown.held && !shown.leaving {
                shown.until = shown.notice.length().map(|length| now + length);
            } else if shown.until.is_some_and(|until| until <= now) {
                shown.until = None;
                shown.leaving = true;
            }
            if shown.leaving {
                if shown.opacity.to > 0.0 {
                    shown.opacity.retarget(0.0, fade);
                } else if !moving {
                    self.shown = None;
                }
            }
            if self.shown.as_ref().is_some_and(|shown| !shown.leaving) {
                return self.sleep(now);
            }
            if self.shown.is_some() {
                return Some(Duration::ZERO);
            }
        }
        let (number, notice) = self.waiting.pop_front()?;
        self.shown = Some(Shown {
            number,
            opacity: Eased::new(0.0, 1.0, fade, Curve::Linear),
            until: notice.length().map(|length| now + length),
            notice,
            held: false,
            leaving: false,
        });
        self.sleep(now)
    }

    fn sleep(&self, now: Instant) -> Option<Duration> {
        let shown = self.shown.as_ref()?;
        if shown.opacity.is_moving() {
            return Some(Duration::ZERO);
        }
        shown
            .until
            .map(|until| until.saturating_duration_since(now))
    }

    /// Draws the notice in the middle, `bottom` above the lower edge of the window: the height of
    /// the controller zone, whether the controller shows or not.
    pub fn show(&mut self, ctx: &Context, bottom: f32) -> Option<NoticeEvent> {
        let shown = self.shown.as_mut()?;
        let area = Area::new(egui::Id::unique("fm-ui notice"))
            .order(Order::Middle)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -bottom - ABOVE))
            .show(ctx, |ui| {
                ui.set_opacity(shown.opacity.value());
                contents(ui, &shown.notice)
            });
        let (pressed, focused) = area.inner;
        shown.held = focused || area.response.contains_pointer();
        let pressed = pressed.filter(|_| !shown.leaving)?;
        shown.until = None;
        shown.leaving = true;
        ctx.request_repaint();
        (pressed == Pressed::Action).then_some(NoticeEvent(shown.number))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Pressed {
    Action,
    Dismiss,
}

/// What was pressed, and whether a button has the focus.
fn contents(ui: &mut Ui, notice: &Notice) -> (Option<Pressed>, bool) {
    let theme = Theme::of(ui.ctx());
    let buttons = notice.action.is_some() || notice.stays;
    let around = (size::NOTICE - size::CONTROL) / 2.0;
    let margin = Margin {
        left: space::S16 as i8,
        right: if buttons { around } else { space::S16 } as i8,
        top: around as i8,
        bottom: around as i8,
    };
    let height = theme.control_height();
    ui.set_max_width(ui.ctx().content_rect().width() - space::S32);
    let shown = plate(ui, margin, |ui| {
        ui.spacing_mut().interact_size.y = height;
        ui.spacing_mut().item_spacing.x = space::S4;
        ui.horizontal(|ui| {
            let mut pressed = None;
            let mut focused = false;
            // The buttons stay when the text is too long for the window.
            let button_room = if buttons { size::MENU_MIN } else { 0.0 };
            let room = (ui.available_width() - button_room).max(size::MENU_MIN);
            let text = ui.scope(|ui| {
                ui.set_max_width(room);
                ui.add(Text::new(&notice.text))
            });
            ui.ctx()
                .accesskit_node_builder(text.inner.id, |node| node.set_live(Live::Polite));
            if let Some(action) = &notice.action {
                ui.add_space(space::S12);
                let action = ui.add(Button::new(action).kind(ControlKind::Quiet));
                focused |= action.has_focus();
                if action.clicked() {
                    pressed = Some(Pressed::Action);
                }
            }
            if notice.stays {
                let dismiss = ui.add(IconButton::new(icon::X, &t!("kit-dismiss")));
                focused |= dismiss.has_focus();
                if dismiss.clicked() {
                    pressed = Some(Pressed::Dismiss);
                }
            }
            (pressed, focused)
        })
        .inner
    });
    shown.inner
}

#[cfg(test)]
mod tests {
    use fm_motion::MotionMode;

    use super::*;

    fn at(seconds: f32) -> Step {
        Step {
            dt: seconds,
            mode: MotionMode::On,
        }
    }

    #[test]
    fn it_fades_in_stays_and_fades_out() {
        let start = Instant::now();
        let mut notices = Notices::default();
        assert_eq!(notices.step(start, Step::idle()), None);
        notices.push(Notice::new("Saved"), start);
        assert_eq!(notices.step(start, Step::idle()), Some(Duration::ZERO));
        assert_eq!(notices.step(start, at(0.06)), Some(Duration::ZERO));
        assert_eq!(notices.step(start, at(0.06)), Some(SHORT));
        assert_eq!(
            notices.step(start + SHORT, Step::idle()),
            Some(Duration::ZERO)
        );
        assert_eq!(notices.step(start + SHORT, at(0.12)), None);
        assert!(notices.is_empty());
    }

    #[test]
    fn it_waits_while_it_is_held() {
        let start = Instant::now();
        let mut notices = Notices::default();
        notices.push(Notice::new("Moved to trash").action("Undo"), start);
        let _ = notices.step(start, Step::idle());
        let _ = notices.step(start, at(1.0));
        notices.shown.as_mut().unwrap().held = true;
        let later = start + WITH_ACTION * 2;
        assert_eq!(notices.step(later, at(0.0)), Some(WITH_ACTION));
        notices.shown.as_mut().unwrap().held = false;
        let later = later + WITH_ACTION;
        assert_eq!(notices.step(later, at(0.0)), Some(Duration::ZERO));
    }

    #[test]
    fn a_newer_one_about_the_same_thing_takes_the_place() {
        let start = Instant::now();
        let mut notices = Notices::default();
        let about = |text: &str| Notice::new(text).action("Undo").topic("files");
        let first = notices.push(about("One"), start);
        let _ = notices.step(start, at(1.0));
        let _ = notices.step(start, at(1.0));
        notices.push(Notice::new("Other"), start);
        let second = notices.push(about("Two"), start);
        assert_ne!(first, second);
        let shown = notices.shown.as_ref().unwrap();
        assert_eq!((shown.number, &*shown.notice.text), (second, "Two"));
        assert_eq!(notices.waiting.len(), 1);
    }

    #[test]
    fn one_at_a_time_without_repeats() {
        let start = Instant::now();
        let mut notices = Notices::default();
        let first = notices.push(Notice::new("One").stays(), start);
        assert_eq!(notices.step(start, Step::idle()), Some(Duration::ZERO));
        assert_eq!(notices.step(start, at(1.0)), None);
        assert_eq!(notices.push(Notice::new("One").stays(), start), first);
        let second = notices.push(Notice::new("Two"), start);
        assert_eq!(notices.push(Notice::new("Two"), start), second);
        assert_eq!(notices.step(start, at(0.0)), None);
        notices.dismiss(first);
        assert_eq!(notices.step(start, at(0.0)), Some(Duration::ZERO));
        assert_eq!(notices.step(start, at(1.0)), Some(Duration::ZERO));
        assert_eq!(
            notices.shown.as_ref().map(|shown| shown.number),
            Some(second)
        );
    }
}
