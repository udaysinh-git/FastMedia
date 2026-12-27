//! Plays an animation: finds the frame for a time and keeps it on the GPU.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_core::{FrameStream, NextFrame, ReadyFrame, SourceKey, SurfaceKey, UploadFormat};
use fm_gpu::{GpuContext, MipPipelines, mip_levels, record_mips, wgpu};
use fm_scene::{EyeLayout, FrameCx, Next, SourceEncoding, SurfaceFrame, SurfaceStore};

/// A frame that is later than this was not late but not drawn at all, for instance because the
/// window was hidden. The animation goes on from there.
const PAUSE: Duration = Duration::from_secs(1);
/// An animation whose textures fit is uploaded once.
const KEEP_BYTES: usize = 64 << 20;

/// The frames of one page of a file. Used on the interface thread.
pub struct FramePlayer {
    page: (SourceKey, u32),
    clock: FrameClock,
    mips: MipPipelines,
    shown: Option<(Arc<ReadyFrame>, SurfaceFrame)>,
    /// `None` once the animation has turned out to be too large.
    kept: Option<Vec<(Arc<ReadyFrame>, SurfaceFrame)>>,
    revision: u64,
}

impl FramePlayer {
    pub fn new(key: &SurfaceKey, frames: Box<dyn FrameStream>) -> Self {
        Self {
            page: (key.source, key.page),
            clock: FrameClock::new(frames),
            mips: MipPipelines::default(),
            shown: None,
            kept: Some(Vec::new()),
            revision: 0,
        }
    }

    pub fn belongs_to(&self, key: &SurfaceKey) -> bool {
        self.page == (key.source, key.page)
    }

    /// Goes to the frame for `cx.time` and says when the next one is due.
    pub fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next {
        let next = self.clock.go(cx.time);
        let Some(frame) = self.clock.shown() else {
            return next;
        };
        let current = cx.gpu.generation;
        let is_shown = |(shown, texture): &(Arc<ReadyFrame>, SurfaceFrame)| {
            Arc::ptr_eq(shown, frame) && texture.generation == current
        };
        if self.shown.as_ref().is_some_and(is_shown) {
            return next;
        }
        let kept = self.kept.iter().flatten().find(|kept| is_shown(kept));
        if let Some(kept) = kept {
            self.shown = Some(kept.clone());
            return next;
        }
        self.revision += 1;
        match upload(cx.gpu, cx.encoder, &self.mips, frame, self.revision) {
            Ok(texture) => {
                let new = (Arc::clone(frame), texture);
                if let Some(kept) = &mut self.kept {
                    kept.retain(|(_, texture)| texture.generation == current);
                    let bytes: usize = kept.iter().map(|(frame, _)| frame.rows.len()).sum();
                    if bytes + frame.rows.len() > KEEP_BYTES {
                        self.kept = None;
                    } else {
                        kept.push(new.clone());
                    }
                }
                self.shown = Some(new);
            }
            Err(error) => tracing::warn!(error, "a frame of an animation is missing"),
        }
        next
    }

    /// The textures with the frame of the animation in the place of its still picture.
    pub fn over<'a>(&'a self, textures: &'a dyn SurfaceStore) -> impl SurfaceStore + 'a {
        Over {
            player: self,
            textures,
        }
    }
}

struct Over<'a> {
    player: &'a FramePlayer,
    textures: &'a dyn SurfaceStore,
}

impl SurfaceStore for Over<'_> {
    fn frame(&self, key: &SurfaceKey) -> Option<SurfaceFrame> {
        match &self.player.shown {
            Some((_, frame)) if self.player.belongs_to(key) => Some(frame.clone()),
            _ => self.textures.frame(key),
        }
    }
}

fn upload(
    gpu: &GpuContext,
    encoder: &mut wgpu::CommandEncoder,
    mips: &MipPipelines,
    frame: &ReadyFrame,
    revision: u64,
) -> Result<SurfaceFrame, String> {
    let (format, encoding) = match frame.format {
        UploadFormat::Rgba8Srgb => (
            wgpu::TextureFormat::Rgba8UnormSrgb,
            SourceEncoding::SrgbHardware,
        ),
        UploadFormat::Rgba16Float => (wgpu::TextureFormat::Rgba16Float, SourceEncoding::Linear),
        other => return Err(format!("unknown format {other:?}")),
    };
    let pipeline = mips.pipeline(gpu, format)?;
    let [width, height] = [frame.size.width, frame.size.height];
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = gpu.checked(|| {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("animation"),
            size,
            mip_level_count: mip_levels(width, height),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        gpu.queue.write_texture(
            texture.as_image_copy(),
            &frame.rows,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.format.row_bytes(width) as u32),
                rows_per_image: None,
            },
            size,
        );
        texture
    });
    let texture = texture.map_err(|e| e.to_string())?;
    record_mips(gpu, encoder, &pipeline, &texture);
    Ok(SurfaceFrame {
        view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
        size: [width, height],
        encoding,
        to_working: frame.to_working,
        alpha: frame.alpha,
        gain_map: None,
        eyes: EyeLayout::Mono,
        revision,
        generation: gpu.generation,
        lease: None,
    })
}

/// Which frame is on screen at a time. The times follow the delays of the file and not the times of
/// the refreshes, so nothing drifts, and a frame that is too late is left out.
struct FrameClock {
    frames: Box<dyn FrameStream>,
    shown: Option<Arc<ReadyFrame>>,
    /// When `shown` came on screen.
    start: Instant,
    next: Option<Arc<ReadyFrame>>,
    /// The decoder was behind, so the next frame comes late and stays as long as it should.
    has_waited: bool,
}

impl FrameClock {
    fn new(frames: Box<dyn FrameStream>) -> Self {
        Self {
            frames,
            shown: None,
            start: Instant::now(),
            next: None,
            has_waited: false,
        }
    }

    fn shown(&self) -> Option<&Arc<ReadyFrame>> {
        self.shown.as_ref()
    }

    fn go(&mut self, now: Instant) -> Next {
        loop {
            if self.next.is_none() {
                self.next = match self.frames.next_frame() {
                    NextFrame::Ready(frame) => Some(frame),
                    NextFrame::Waiting => {
                        self.has_waited = true;
                        return Next::Idle;
                    }
                    NextFrame::End => return Next::Idle,
                };
            }
            let due = self.shown.as_ref().map(|shown| self.start + shown.delay);
            if let Some(due) = due.filter(|due| *due > now) {
                self.has_waited = false;
                return Next::At(due);
            }
            let has_waited = std::mem::take(&mut self.has_waited);
            self.start = match due {
                Some(due) if !has_waited && now - due < PAUSE => due,
                _ => now,
            };
            self.shown = self.next.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use fm_core::{Size, TextureAlpha};

    use super::*;

    type Script = Rc<RefCell<VecDeque<NextFrame>>>;

    struct Scripted(Script);

    impl FrameStream for Scripted {
        fn next_frame(&mut self) -> NextFrame {
            self.0.borrow_mut().pop_front().unwrap_or(NextFrame::End)
        }
    }

    /// The width tells the frames apart.
    fn frame(number: u32, delay: u64) -> NextFrame {
        NextFrame::Ready(Arc::new(ReadyFrame {
            size: Size::new(number, 1),
            format: UploadFormat::Rgba8Srgb,
            alpha: TextureAlpha::Opaque,
            to_working: [[0.0; 3]; 3],
            rows: Vec::new(),
            delay: Duration::from_millis(delay),
        }))
    }

    #[test]
    fn frames_follow_the_delays_of_the_file() {
        let script = Script::default();
        script.borrow_mut().extend([
            frame(1, 100),
            frame(2, 50),
            frame(3, 50),
            frame(4, 100),
            NextFrame::Waiting,
            frame(5, 100),
            frame(6, 100),
            frame(7, 100),
        ]);
        let mut clock = FrameClock::new(Box::new(Scripted(script)));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut go = |ms| {
            let next = clock.go(at(ms));
            (clock.shown().map(|frame| frame.size.width), next)
        };
        assert_eq!(go(0), (Some(1), Next::At(at(100))));
        assert_eq!(go(60), (Some(1), Next::At(at(100))), "too early");
        assert_eq!(go(107), (Some(2), Next::At(at(150))), "no drift");
        assert_eq!(go(203), (Some(4), Next::Idle), "one was left out");
        // The decoder comes after the time of the frame, which then gets its whole delay.
        assert_eq!(go(400), (Some(5), Next::At(at(500))));
        // The window was hidden for a while.
        assert_eq!(go(9000), (Some(6), Next::At(at(9100))));
        assert_eq!(go(9100), (Some(7), Next::Idle), "the last one stays");
        assert_eq!(go(9900), (Some(7), Next::Idle));
    }
}
