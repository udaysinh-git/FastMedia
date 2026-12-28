use fm_core::{Orientation, Size, SurfaceKey, TextureAlpha};
use fm_gpu::{
    DisplayTransform, Encoding, GpuContext, PipelineError, ShaderError, ShaderLibrary,
    UniformWords, wgpu,
};
use fm_scene::{DrawCx, FrameCx, MediaSurface, Next, SourceEncoding, SurfaceFrame};
use glam::DVec2;

use crate::ViewTransform;
use crate::place::{Filter, Place, snaps, texels_per_pixel};

/// Draws one picture with zoom and pan. Used on the interface thread.
///
/// The canvas moves nothing by itself: each frame shows `view` as it is at that moment. A picture
/// that is at rest, or at 100%, is only shifted by up to half a pixel to lie on whole pixels.
///
/// It takes frames of the encodings [`SourceEncoding::SrgbHardware`] and
/// [`SourceEncoding::Linear`], which are the ones of the texture pool.
pub struct ImageCanvas {
    /// The owner changes it freely. The next frame uses it.
    pub view: ViewTransform,
    pub options: CanvasOptions,
    picture: Option<CanvasPicture>,
    shown: Option<Shown>,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    display: wgpu::Buffer,
    display_group: wgpu::BindGroup,
    /// One step of the target, 0 when it stores floats.
    step: f32,
}

/// What is on screen, which can still be the picture before the one that was asked for.
struct Shown {
    picture: CanvasPicture,
    frame: SurfaceFrame,
    group: wgpu::BindGroup,
    view: ViewTransform,
    at_rest: bool,
}

/// The picture to draw, from `ItemView` of the engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanvasPicture {
    pub key: SurfaceKey,
    /// Of the file, without the turns of the user.
    pub orientation: Orientation,
    /// Displayed size of the file at full resolution.
    pub full_size: Size,
}

impl CanvasPicture {
    /// The size on screen at 100% when it is shown with `orient`. This is the "picture" that the
    /// functions of [`ViewTransform`] and [`FitMode`](crate::FitMode) ask for.
    pub fn shown_size(&self, orient: Orientation) -> Size {
        orient.apply(self.orientation.apply(self.full_size))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanvasOptions {
    /// Lines between pixels from 800% on. They fade in from 750%.
    pub pixel_grid: bool,
    pub background: Checkerboard,
    pub enlarge: Enlarge,
}

impl Default for CanvasOptions {
    fn default() -> Self {
        Self {
            pixel_grid: true,
            background: Checkerboard::default(),
            enlarge: Enlarge::default(),
        }
    }
}

/// How a picture above 100% is filtered.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Enlarge {
    /// Smooth, and square pixels from 400% on. The two blend from 350% to there.
    #[default]
    Auto,
    Smooth,
    /// Square pixels as soon as the texture of full resolution is there.
    Sharp,
}

/// What lies behind transparent pixels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Checkerboard {
    #[default]
    Dark,
    Light,
    /// One sRGB colour.
    Plain([u8; 3]),
}

impl Checkerboard {
    fn squares(self) -> [[u8; 3]; 2] {
        match self {
            Self::Dark => [[0x4a; 3], [0x5a; 3]],
            Self::Light => [[0xd6; 3], [0xc6; 3]],
            Self::Plain(color) => [color; 2],
        }
    }
}

/// Size of `Draw` in `image.wgsl`.
const DRAW_BYTES: usize = 176;

impl ImageCanvas {
    /// Compiles the pipelines for a target of `format`. The library must have the shaders of
    /// [`crate::add_shaders`]. Works on any thread.
    pub fn new(
        gpu: &GpuContext,
        shaders: &ShaderLibrary,
        format: wgpu::TextureFormat,
    ) -> Result<Self, PipelineError> {
        gpu.checked(|| Self::create(gpu, shaders, format))
            .map_err(|e| PipelineError::Gpu(e.to_string()))?
            .map_err(PipelineError::Shader)
    }

    fn create(
        gpu: &GpuContext,
        shaders: &ShaderLibrary,
        format: wgpu::TextureFormat,
    ) -> Result<Self, ShaderError> {
        let device = &gpu.device;
        let module = shaders.module(device, "image")?;
        let layout = |entries: &[wgpu::BindingType]| {
            let entries: Vec<_> = (0..)
                .zip(entries)
                .map(|(binding, &ty)| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty,
                    count: None,
                })
                .collect();
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("image"),
                entries: &entries,
            })
        };
        let uniform = |size: usize| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size as u64),
        };
        let buffer = |size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("image"),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let display_layout = layout(&[uniform(DisplayTransform::UNIFORM_BYTES)]);
        let group = layout(&[
            uniform(DRAW_BYTES),
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        ]);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("image"),
            bind_group_layouts: &[Some(&display_layout), Some(&group)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let display = buffer(DisplayTransform::UNIFORM_BYTES);
        Ok(Self {
            view: ViewTransform {
                centre: DVec2::ZERO,
                zoom: 1.0,
                orient: Orientation::Normal,
                straighten: 0.0,
            },
            options: CanvasOptions::default(),
            picture: None,
            shown: None,
            pipeline,
            group,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("image"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            uniform: buffer(DRAW_BYTES),
            display_group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("image display"),
                layout: &display_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: display.as_entire_binding(),
                }],
            }),
            display,
            step: match format {
                wgpu::TextureFormat::Rgba16Float => 0.0,
                wgpu::TextureFormat::Rgb10a2Unorm => 1.0 / 1023.0,
                _ => 1.0 / 255.0,
            },
        })
    }

    /// Asks for a picture. The last one stays on screen until the texture of the new one is there,
    /// so the canvas is never blank in between.
    ///
    /// `view` belongs to the new picture from now on. Until its texture arrives, the old picture
    /// keeps the place it had. A better texture of the same file takes over without a move.
    pub fn set_picture(&mut self, picture: Option<CanvasPicture>) {
        self.picture = picture;
    }

    /// The picture that was asked for last.
    pub fn picture(&self) -> Option<&CanvasPicture> {
        self.picture.as_ref()
    }

    /// The picture that the last frame showed.
    pub fn shown(&self) -> Option<&CanvasPicture> {
        self.shown.as_ref().map(|shown| &shown.picture)
    }

    /// The view that the last frame showed, on whole pixels where the canvas put it there. From
    /// 100% up it is exact, so labels for single pixels can be placed with it.
    pub fn shown_view(&self) -> Option<ViewTransform> {
        let shown = self.shown.as_ref()?;
        if !snaps(&shown.view, shown.at_rest) {
            return Some(shown.view);
        }
        let size = shown.picture.shown_size(shown.view.orient);
        Some(shown.view.on_whole_pixels(size))
    }

    fn bind(&self, gpu: &GpuContext, frame: &SurfaceFrame) -> wgpu::BindGroup {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image"),
            layout: &self.group,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&frame.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    fn words(&self, shown: &Shown, cx: &DrawCx<'_>) -> Option<[u32; DRAW_BYTES / 4]> {
        let frame = &shown.frame;
        let texture = Size::new(frame.size[0], frame.size[1]);
        let enlarge = self.options.enlarge;
        let place = Place::new(&shown.view, &shown.picture, texture, shown.at_rest, enlarge);
        let [left, top, right, bottom] = place.visible(cx.viewport, cx.target)?;
        let [width, height] = cx.target.map(f64::from);

        let anchor = DVec2::new(cx.viewport.x.into(), cx.viewport.y.into());
        let start = place.texels.transform_point2(anchor);
        let base = start.floor();
        let axes = place.texels.matrix2;
        let (filter, lod, sharp) = match place.filter {
            Filter::Exact => (0, 0.0, 0.0),
            Filter::Mips(level) => (1, level, 0.0),
            Filter::Enlarge(sharp) => (2, 0.0, sharp),
        };
        let grid = if self.options.pixel_grid {
            place.grid
        } else {
            0.0
        };
        // Pictures of 8 bits have steps of their own, and at 100% every byte should arrive.
        let is_hdr = frame.encoding == SourceEncoding::LinearHdr;
        let smooth = (is_hdr || frame.encoding == SourceEncoding::Linear)
            && matches!(cx.display.encoding, Encoding::SrgbCurve);
        let [even, odd] = self.options.background.squares().map(|color| {
            let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
            [r, g, b, 1.0]
        });
        let pair = |v: DVec2| v.as_vec2().to_array();
        let base = base.as_ivec2();
        Some(
            UniformWords::new()
                .matrix(&frame.to_working)
                .floats(&[
                    (left / width * 2.0 - 1.0) as f32,
                    (1.0 - top / height * 2.0) as f32,
                    ((right - left) / width * 2.0) as f32,
                    ((top - bottom) / height * 2.0) as f32,
                ])
                .floats(&even)
                .floats(&odd)
                .floats(&pair(anchor))
                .floats(&pair(start - base.as_dvec2()))
                .floats(&pair(axes.x_axis))
                .floats(&pair(axes.y_axis))
                .floats(&pair(texels_per_pixel(&place.texels).recip()))
                .int(base.x.cast_unsigned())
                .int(base.y.cast_unsigned())
                .int(filter)
                .floats(&[lod as f32, sharp as f32, grid as f32])
                .int((frame.alpha == TextureAlpha::Premultiplied).into())
                .floats(&[if smooth { self.step } else { 0.0 }])
                .int(is_hdr.into())
                .finish(),
        )
    }
}

impl MediaSurface for ImageCanvas {
    /// Asks for one more frame after the view has changed, to put the picture on whole pixels if
    /// it stops there.
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next {
        let Some(picture) = self.picture else {
            self.shown = None;
            return Next::Idle;
        };
        let current = cx.gpu.generation;
        let last = self
            .shown
            .take()
            .filter(|shown| shown.frame.generation == current);
        let (new, old) = (&picture.key, last.as_ref().map(|last| last.picture.key));
        let same_file = old.is_some_and(|old| (old.source, old.page) == (new.source, new.page));
        let frame = cx.textures.frame(new);
        self.shown = match frame.filter(|frame| frame.generation == current) {
            Some(frame) => {
                // A new picture appears at its place, without a frame in motion.
                let view = { last.as_ref() }
                    .filter(|_| same_file)
                    .map(|last| last.view);
                let same = |last: &Shown| {
                    last.picture.key == *new && last.frame.revision == frame.revision
                };
                let group = match last.filter(same) {
                    Some(last) => last.group,
                    None => self.bind(cx.gpu, &frame),
                };
                Some(Shown {
                    picture,
                    frame,
                    group,
                    view: view.unwrap_or(self.view),
                    at_rest: true,
                })
            }
            None if !same_file => {
                self.shown = last;
                return Next::Idle;
            }
            None => last,
        };
        let Some(shown) = &mut self.shown else {
            return Next::Idle;
        };
        let moved = shown.view != self.view;
        shown.view = self.view;
        shown.at_rest = !moved && !cx.moving;
        if moved && !cx.moving {
            Next::Now
        } else {
            Next::Idle
        }
    }

    fn frame(&self) -> Option<SurfaceFrame> {
        self.shown.as_ref().map(|shown| shown.frame.clone())
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, cx: &DrawCx<'_>) {
        let Some(shown) = &self.shown else { return };
        if shown.frame.generation != cx.gpu.generation {
            return;
        }
        let Some(words) = self.words(shown, cx) else {
            return;
        };
        let write = |buffer, words: &[u32]| {
            let bytes = bytemuck::cast_slice(words);
            cx.gpu.queue.write_buffer(buffer, 0, bytes);
        };
        write(&self.uniform, &words);
        write(&self.display, &cx.display.uniform());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.display_group, &[]);
        pass.set_bind_group(1, &shown.group, &[]);
        pass.draw(0..4, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use fm_gpu::wgpu::naga;

    use super::*;

    /// The words are counted by hand, so the shader is asked where its members are.
    #[test]
    fn the_uniform_has_the_layout_of_the_shader() {
        let mut library = ShaderLibrary::new();
        crate::add_shaders(&mut library);
        let module = naga::front::wgsl::parse_str(&library.assemble("image").unwrap()).unwrap();
        let mut types = module.types.iter();
        let (_, draw) = types
            .find(|(_, t)| t.name.as_deref() == Some("Draw"))
            .unwrap();
        let naga::TypeInner::Struct { members, span } = &draw.inner else {
            panic!("Draw is no struct")
        };
        assert_eq!(*span as usize, DRAW_BYTES);
        let offsets: Vec<u32> = members.iter().map(|member| member.offset).collect();
        let expected = [
            0, 48, 64, 80, 96, 104, 112, 120, 128, 136, 144, 148, 152, 156, 160, 164, 168,
        ];
        assert_eq!(offsets, expected);
    }
}
