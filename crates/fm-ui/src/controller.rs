//! What the bottom bar shows. A media view describes it, the bar draws it and returns commands.

use std::ops::Range;
use std::time::Duration;

/// Built anew for each pass of egui. An empty model shows no bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControllerModel {
    /// Groups of buttons from left to right.
    pub groups: Vec<ControlGroup>,
    pub sliders: Vec<SliderModel>,
    pub timeline: Option<TimelineModel>,
}

/// Command names such as `view.zoom_in`. Icon, title, key and state come from the registry.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ControlGroup {
    pub commands: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SliderModel {
    /// The command that gets the new value as its argument.
    pub command: &'static str,
    pub value: f32,
    pub range: Range<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineModel {
    /// The command that gets the new position in seconds as its argument.
    pub command: &'static str,
    pub position: Duration,
    pub length: Duration,
    /// Parts that are loaded.
    pub cached: Vec<Range<Duration>>,
}
