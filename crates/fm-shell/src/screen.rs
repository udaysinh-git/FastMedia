//! The border between the event loop and a screen.

use std::time::Instant;

use fm_core::ItemId;
use fm_engine::Engine;
use fm_gpu::{GpuContext, Rect, ShaderLibrary, wgpu};
use fm_platform::StripLayout;
use fm_ui::Theme;

use crate::commands::Command;
use crate::state::WindowState;

/// What a screen reads while it draws. It changes nothing: every action becomes a command.
pub struct ScreenCx<'a> {
    pub engine: &'a Engine,
    pub window: &'a WindowState,
    pub theme: &'a Theme,
    /// Physical pixels per point of egui.
    pub scale: f32,
    pub ends: StripEnds,
    /// Time of the frame. Read no other clock.
    pub now: Instant,
}

/// What stands at the two ends of the title strip.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StripEnds {
    /// The system draws the window buttons.
    pub system_buttons: bool,
    /// Ours stand at the left, close first.
    pub buttons_on_left: bool,
    /// Physical pixels at the left and at the right that belong to the system.
    pub insets: [f32; 2],
}

/// What a view needs to build its pipelines. There is none before the device exists and between a
/// device loss and the new device.
#[derive(Clone, Copy)]
pub struct RenderCx<'a> {
    pub gpu: &'a GpuContext,
    /// With the shaders of `fm-scene` and `fm-canvas`.
    pub shaders: &'a ShaderLibrary,
    /// Of the swapchain.
    pub format: wgpu::TextureFormat,
}

/// What a screen gives back. The host clears it before each pass of egui.
#[derive(Clone, Debug, Default)]
pub struct ScreenOut {
    /// Run in order after the pass.
    pub commands: Vec<Command>,
    pub regions: Regions,
    pub strip: StripLayout,
}

/// Where the pictures go, in physical pixels of the window. The compositor and the hit test of the
/// canvas use the regions of the last pass until the next one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Regions {
    pub canvas: Option<Rect>,
    /// Visible cells of the grid with the place of the thumbnail in each.
    pub cells: Vec<(ItemId, Rect)>,
    pub cover: Option<Rect>,
    pub waveform: Option<Rect>,
}
