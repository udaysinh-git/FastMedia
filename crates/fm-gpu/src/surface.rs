use std::sync::Arc;

use wgpu::{
    CurrentSurfaceTexture, SurfaceCapabilities, SurfaceColorSpace, SurfaceColorSpaces,
    SurfaceConfiguration, TextureFormat,
};

use crate::{DisplayTransform, GpuContext};

/// What nearly every SDR surface uses, so the first pipeline can be built before the window
/// exists. Compare it with [`WindowSurface::format`] afterwards.
pub const SDR_FORMAT: TextureFormat = TextureFormat::Bgra8Unorm;

/// Windows defines 1.0 of a linear surface as 80 nits.
const SC_RGB_WHITE_NITS: f32 = 80.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SurfaceOptions {
    /// Use HDR output when the display of the window is in an HDR mode.
    pub hdr: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SurfaceError {
    #[error("cannot create a surface: {0}")]
    Create(#[from] wgpu::CreateSurfaceError),
    #[error("{0} cannot draw into this window")]
    Unsupported(String),
    #[error("cannot set up the surface: {0}")]
    Configure(#[source] wgpu::Error),
}

/// Why there is nothing to draw into. Ask again at the next redraw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The window has no area, for instance while minimised.
    Empty,
    Timeout,
    Occluded,
    /// The window keeps changing. A resize event follows.
    Outdated,
    /// If the device is lost too, [`GpuOptions::on_lost`](crate::GpuOptions::on_lost) is called.
    Lost,
    Validation,
}

#[derive(Debug)]
pub enum Acquired {
    /// Draw into it, then call [`WindowSurface::present`].
    Frame(wgpu::SurfaceTexture),
    Skip(SkipReason),
}

/// The swapchain of one window. It keeps the window alive and its format for the session.
pub struct WindowSurface {
    surface: wgpu::Surface<'static>,
    window: Arc<dyn wgpu::DisplayAndWindowHandle>,
    config: SurfaceConfiguration,
    display: DisplayTransform,
    /// A new configuration did not help, so another one would only cost time on every frame.
    accept_suboptimal: bool,
    problem: Option<wgpu::Error>,
}

/// Whether [`WindowSurface::new`] finds a format.
pub(crate) fn can_present(surface: &wgpu::Surface<'_>, adapter: &wgpu::Adapter) -> bool {
    choose_format(&surface.get_capabilities(adapter), false).is_some()
}

impl WindowSurface {
    /// `size` is in physical pixels. Call it on the main thread, macOS needs that.
    pub fn new(
        gpu: &GpuContext,
        window: Arc<dyn wgpu::DisplayAndWindowHandle>,
        size: [u32; 2],
        options: SurfaceOptions,
    ) -> Result<Self, SurfaceError> {
        let surface = gpu.instance.create_surface(window.clone())?;
        let info = surface.display_hdr_info(&gpu.adapter);
        let hdr = options.hdr && info.coarse.and_then(|c| c.high_dynamic_range) == Some(true);
        let (format, color_space) = choose_format(&surface.get_capabilities(&gpu.adapter), hdr)
            .ok_or_else(|| SurfaceError::Unsupported(gpu.caps.to_string()))?;
        let display = match color_space {
            SurfaceColorSpace::ExtendedSrgbLinear => DisplayTransform::sc_rgb(
                info.luminance
                    .and_then(|l| l.sdr_white_nits)
                    .map_or(1.0, |nits| nits / SC_RGB_WHITE_NITS),
            ),
            SurfaceColorSpace::DisplayP3 => DisplayTransform::DISPLAY_P3,
            _ => DisplayTransform::SRGB,
        };
        let config = SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space,
            width: size[0],
            height: size[1],
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 1,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
        };
        let mut surface = Self {
            surface,
            window,
            config,
            display,
            accept_suboptimal: false,
            problem: None,
        };
        surface.configure(gpu);
        match surface.problem.take() {
            Some(error) => Err(SurfaceError::Configure(error)),
            None => Ok(surface),
        }
    }

    /// Why the last configuration failed, for example after a resize. While there is one,
    /// [`WindowSurface::acquire`] returns [`SkipReason::Validation`].
    pub fn problem(&self) -> Option<&wgpu::Error> {
        self.problem.as_ref()
    }

    pub fn format(&self) -> TextureFormat {
        self.config.format
    }

    /// The encoding that values drawn into this surface need.
    pub fn display(&self) -> &DisplayTransform {
        &self.display
    }

    pub fn size(&self) -> [u32; 2] {
        [self.config.width, self.config.height]
    }

    pub fn resize(&mut self, gpu: &GpuContext, size: [u32; 2]) {
        if self.size() != size {
            [self.config.width, self.config.height] = size;
            self.accept_suboptimal = false;
            self.configure(gpu);
        }
    }

    /// 1 gives the shortest delay from input to picture, 2 is for systems that miss frames at 1.
    pub fn set_frame_latency(&mut self, gpu: &GpuContext, frames: u32) {
        if self.config.desired_maximum_frame_latency != frames {
            self.config.desired_maximum_frame_latency = frames;
            self.configure(gpu);
        }
    }

    /// The image for the first frame of a window that is still hidden. On macOS only once for each
    /// window, since the image does not come back before the window appears.
    pub fn acquire_hidden(&mut self, gpu: &GpuContext) -> Acquired {
        #[cfg(target_os = "macos")]
        return wgpu::hal::metal::fastmedia::with_hidden_window(|| self.acquire(gpu));
        #[cfg(not(target_os = "macos"))]
        self.acquire(gpu)
    }

    /// Waits for the next image. An outdated or lost surface is set up again once.
    pub fn acquire(&mut self, gpu: &GpuContext) -> Acquired {
        if self.size().contains(&0) {
            return Acquired::Skip(SkipReason::Empty);
        }
        if self.problem.is_some() {
            self.configure(gpu);
        }
        for retry in [true, false] {
            if self.problem.is_some() {
                return Acquired::Skip(SkipReason::Validation);
            }
            match self.surface.get_current_texture() {
                CurrentSurfaceTexture::Success(texture) => return Acquired::Frame(texture),
                CurrentSurfaceTexture::Suboptimal(texture) => {
                    if !retry || self.accept_suboptimal {
                        self.accept_suboptimal = true;
                        return Acquired::Frame(texture);
                    }
                    // The image has to go back before the swapchain can change.
                    drop(texture);
                    self.configure(gpu);
                }
                CurrentSurfaceTexture::Outdated => {
                    if !retry {
                        return Acquired::Skip(SkipReason::Outdated);
                    }
                    self.configure(gpu);
                }
                CurrentSurfaceTexture::Lost => {
                    if !retry || !self.recreate(gpu) {
                        return Acquired::Skip(SkipReason::Lost);
                    }
                }
                CurrentSurfaceTexture::Timeout => return Acquired::Skip(SkipReason::Timeout),
                CurrentSurfaceTexture::Occluded => return Acquired::Skip(SkipReason::Occluded),
                CurrentSurfaceTexture::Validation => {
                    tracing::error!("acquiring a surface image failed validation");
                    return Acquired::Skip(SkipReason::Validation);
                }
            }
        }
        Acquired::Skip(SkipReason::Outdated)
    }

    /// On Wayland call winit's `pre_present_notify` first.
    pub fn present(&self, gpu: &GpuContext, frame: wgpu::SurfaceTexture) {
        gpu.queue.present(frame);
    }

    fn configure(&mut self, gpu: &GpuContext) {
        if self.size().contains(&0) {
            return;
        }
        let configured = gpu.checked(|| self.surface.configure(&gpu.device, &self.config));
        self.problem = configured.err();
        if let Some(error) = &self.problem {
            tracing::error!(%error, size = ?self.size(), "cannot set up the surface");
        }
    }

    fn recreate(&mut self, gpu: &GpuContext) -> bool {
        match gpu.instance.create_surface(self.window.clone()) {
            Ok(surface) => {
                self.surface = surface;
                self.configure(gpu);
                true
            }
            Err(error) => {
                tracing::error!(%error, "cannot recreate the surface");
                false
            }
        }
    }
}

fn choose_format(
    caps: &SurfaceCapabilities,
    hdr: bool,
) -> Option<(TextureFormat, SurfaceColorSpace)> {
    let float = TextureFormat::Rgba16Float;
    if hdr
        && caps
            .color_spaces(float)
            .contains(SurfaceColorSpaces::EXTENDED_SRGB_LINEAR)
    {
        return Some((float, SurfaceColorSpace::ExtendedSrgbLinear));
    }
    // The shader encodes, so formats that encode in hardware are not used.
    let format = [SDR_FORMAT, TextureFormat::Rgba8Unorm]
        .into_iter()
        .find(|format| caps.formats.contains(format))?;
    let spaces = caps.color_spaces(format);
    let space = if cfg!(target_os = "macos") && spaces.contains(SurfaceColorSpaces::DISPLAY_P3) {
        SurfaceColorSpace::DisplayP3
    } else if spaces.contains(SurfaceColorSpaces::SRGB) {
        SurfaceColorSpace::Srgb
    } else {
        SurfaceColorSpace::Auto
    };
    Some((format, space))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(formats: &[(TextureFormat, SurfaceColorSpaces)]) -> SurfaceCapabilities {
        SurfaceCapabilities {
            formats: formats.iter().map(|(format, _)| *format).collect(),
            format_capabilities: formats
                .iter()
                .map(|&(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn formats_that_encode_in_hardware_are_skipped() {
        let srgb = SurfaceColorSpaces::SRGB;
        let caps = caps(&[
            (TextureFormat::Bgra8UnormSrgb, srgb),
            (TextureFormat::Rgba8Unorm, srgb),
            (TextureFormat::Bgra8Unorm, srgb),
        ]);
        let chosen = choose_format(&caps, false);
        assert_eq!(
            chosen,
            Some((TextureFormat::Bgra8Unorm, SurfaceColorSpace::Srgb))
        );
    }

    #[test]
    fn hdr_needs_the_linear_colour_space() {
        let sdr = (TextureFormat::Rgba8Unorm, SurfaceColorSpaces::SRGB);
        let float = |spaces| caps(&[(TextureFormat::Rgba16Float, spaces), sdr]);
        let linear = float(SurfaceColorSpaces::EXTENDED_SRGB_LINEAR);
        assert_eq!(
            choose_format(&linear, true),
            Some((
                TextureFormat::Rgba16Float,
                SurfaceColorSpace::ExtendedSrgbLinear
            ))
        );
        let fallback = Some((TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb));
        assert_eq!(choose_format(&linear, false), fallback);
        assert_eq!(
            choose_format(&float(SurfaceColorSpaces::SRGB), true),
            fallback
        );
    }

    #[test]
    fn an_adapter_that_cannot_present_has_no_format() {
        assert_eq!(choose_format(&caps(&[]), false), None);
    }
}
