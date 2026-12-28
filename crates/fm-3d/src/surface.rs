use std::collections::HashMap;
use std::sync::Arc;

use fm_core::TextureAlpha;
use fm_gpu::{GpuContext, Rect, SRGB_TO_REC2020, UniformWords, wgpu};
use fm_model::glam::{Mat4, Vec3, Vec4};
use fm_model::{Aabb, Orbit};
use fm_scene::{
    DrawCx, EyeLayout, Filter, FrameCx, MediaQuad, MediaSurface, Next, SourceEncoding, SurfaceFrame,
};

use crate::anim::{Moved, Posed};
use crate::light::Lighting;
use crate::model::{GpuModel, buffer, extent};
use crate::renderer::{COLOR, DEPTH, FRAME_BYTES, RenderError};

/// How the surfaces are drawn.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Shading {
    #[default]
    Material,
    /// Matte grey without textures.
    Clay,
    Normals,
    /// A checkerboard in the coordinates of the textures.
    Checker,
}

impl Shading {
    pub fn next(self) -> Self {
        match self {
            Self::Material => Self::Clay,
            Self::Clay => Self::Normals,
            Self::Normals => Self::Checker,
            Self::Checker => Self::Material,
        }
    }
}

/// Everything that a picture of a model depends on besides the model.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub camera: Orbit,
    pub shading: Shading,
    pub lighting: Lighting,
    /// Radians by which the lights are turned.
    pub light_turn: f32,
    pub wireframe: bool,
    pub grid: bool,
    /// Turns the axes of the file so that +Y is up.
    pub root: Mat4,
    /// Of the model after `root`.
    pub bounds: Aabb,
}

/// Draws one model into a texture with a transparent background.
#[derive(Default)]
pub struct ModelSurface {
    model: Option<Arc<GpuModel>>,
    look: Look,
    /// Where the parts are, when a clip moves them.
    posed: Option<Posed>,
    /// The buffers for it, and whether they are up to date.
    moved: Option<(Moved, bool)>,
    /// The sorted triangles of transparent parts, by the place in the list of draws.
    sorted: HashMap<usize, wgpu::Buffer>,
    targets: Option<Targets>,
    /// The current model with this look is in the texture.
    drawn: Option<Look>,
    area: Option<Rect>,
    revision: u64,
}

struct Targets {
    generation: u64,
    size: [u32; 2],
    /// What the others see.
    resolved: wgpu::TextureView,
    /// `None` where the device has no multisampling.
    samples: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    frame: wgpu::Buffer,
    frame_group: wgpu::BindGroup,
}

impl ModelSurface {
    /// Nothing is drawn before the next `prepare`.
    pub fn show(&mut self, model: Option<Arc<GpuModel>>, look: Look) {
        let is_same = match (&self.model, &model) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !is_same {
            self.model = model;
            self.posed = None;
            self.moved = None;
            self.drawn = None;
            self.sorted.clear();
        }
        self.look = look;
    }

    /// Another moment of a clip, for the model of the last [`ModelSurface::show`].
    pub fn pose(&mut self, posed: Option<Posed>) {
        let is_same = match (&self.posed, &posed) {
            (Some(old), Some(new)) => Arc::ptr_eq(&old.pose, &new.pose),
            (None, None) => true,
            _ => false,
        };
        if is_same {
            return;
        }
        self.drawn = None;
        if let (Some((_, is_new)), Some(_)) = (&mut self.moved, &posed) {
            *is_new = false;
        } else {
            self.moved = None;
        }
        self.posed = posed;
    }

    /// Writes the pose into its buffers.
    fn upload(&mut self, gpu: &GpuContext) -> Result<(), RenderError> {
        let (Some(model), Some(posed)) = (&self.model, &self.posed) else {
            return Ok(());
        };
        match &mut self.moved {
            Some((_, true)) => {}
            Some((moved, is_new)) => {
                moved.write(gpu, model, &posed.pose);
                *is_new = true;
            }
            None => {
                let moved = gpu.checked(|| Moved::new(gpu, model, posed))??;
                self.moved = Some((moved, true));
            }
        }
        Ok(())
    }

    /// Puts the triangles of transparent parts into the order that this camera needs.
    fn sort(&mut self, gpu: &GpuContext) -> Result<(), RenderError> {
        let Some(model) = &self.model else {
            return Ok(());
        };
        let look = &self.look;
        for (number, draw) in model.draws.iter().enumerate() {
            let triangles = model.meshes[draw.mesh].triangles.as_ref();
            let Some(triangles) = triangles.filter(|_| draw.blends.is_some()) else {
                continue;
            };
            let pose = self.posed.as_ref().map(|posed| &posed.pose);
            let world = pose.and_then(|pose| pose.places.get(draw.node));
            let place = look.root * *world.unwrap_or(&draw.world);
            let bent = pose.and_then(|pose| pose.bent(draw.node, draw.mesh));
            let bent = bent.map(|bent| &*bent.positions);
            let indices = triangles.sorted(&look.camera, &place, bent);
            let bytes = bytemuck::cast_slice(indices.as_flattened());
            if let Some(buffer) = self.sorted.get(&number) {
                gpu.queue.write_buffer(buffer, 0, bytes);
            } else {
                let usage = wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST;
                let made = buffer(gpu, "sorted indices", bytes, usage)?;
                self.sorted.insert(number, made);
            }
        }
        Ok(())
    }

    /// Records a single picture with textures of its own and returns the one to read.
    pub(crate) fn once(
        gpu: &GpuContext,
        model: &Arc<GpuModel>,
        (look, posed): (Look, Option<Posed>),
        size: [u32; 2],
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<wgpu::TextureView, RenderError> {
        let targets = Targets::new(gpu, model, size);
        let picture = targets.resolved.clone();
        let mut surface = Self {
            model: Some(Arc::clone(model)),
            look,
            posed,
            targets: Some(targets),
            ..Self::default()
        };
        surface.upload(gpu)?;
        surface.sort(gpu)?;
        surface.render(encoder, gpu);
        Ok(picture)
    }

    /// The picture at its place in the window.
    pub fn quad(&self) -> Option<MediaQuad> {
        let (frame, area) = (self.frame()?, self.area?);
        Some(MediaQuad {
            filter: Filter::Exact,
            ..MediaQuad::new(frame, area)
        })
    }

    fn render(&self, encoder: &mut wgpu::CommandEncoder, gpu: &GpuContext) {
        let (Some(model), Some(targets)) = (&self.model, &self.targets) else {
            return;
        };
        let look = &self.look;
        let words = frame_words(look, targets.size, model.point);
        gpu.queue
            .write_buffer(&targets.frame, 0, bytemuck::cast_slice(&words));
        let samples = targets.samples.as_ref();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("model"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: samples.unwrap_or(&targets.resolved),
                depth_slice: None,
                resolve_target: samples.map(|_| &targets.resolved),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: match samples {
                        Some(_) => wgpu::StoreOp::Discard,
                        None => wgpu::StoreOp::Store,
                    },
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &targets.frame_group, &[]);
        let moved = self.moved.as_ref().map(|(moved, _)| moved);
        let places = moved.map_or(&model.places, |moved| &moved.group);
        let draw = |pass: &mut wgpu::RenderPass<'_>,
                    draw: &crate::model::Draw,
                    sorted: Option<&wgpu::Buffer>| {
            let mesh = &model.meshes[draw.mesh];
            pass.set_bind_group(1, places, &[draw.place]);
            pass.set_bind_group(2, &model.materials[draw.material], &[]);
            let bent = moved.and_then(|moved| moved.vertices(draw.node, draw.mesh));
            pass.set_vertex_buffer(0, bent.unwrap_or(&mesh.vertices).slice(..));
            match &mesh.indices {
                Some(indices) => {
                    let indices = sorted.unwrap_or(indices);
                    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.count, 0, 0..1);
                }
                None => pass.draw(0..4, 0..mesh.count),
            }
        };
        for one in model.draws.iter().filter(|draw| draw.blends.is_none()) {
            pass.set_pipeline(&one.pipeline);
            draw(&mut pass, one, None);
        }
        if look.grid {
            pass.set_pipeline(&model.grid);
            pass.draw(0..4, 0..1);
        }
        let eye = look.camera.eye();
        let mut blended: Vec<_> = model
            .draws
            .iter()
            .enumerate()
            .filter_map(|(number, draw)| {
                let middle = look.root.transform_point3(draw.blends?);
                Some((middle.distance_squared(eye), number, draw))
            })
            .collect();
        blended.sort_by(|(a, ..), (b, ..)| b.total_cmp(a));
        for (_, number, one) in blended {
            pass.set_pipeline(&one.pipeline);
            draw(&mut pass, one, self.sorted.get(&number));
        }
        if look.wireframe
            && let Some(wire) = &model.wire
        {
            pass.set_pipeline(wire);
            for one in model.draws.iter().filter(|draw| draw.is_faces) {
                draw(&mut pass, one, None);
            }
        }
    }
}

impl MediaSurface for ModelSurface {
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next {
        let gpu = cx.gpu;
        let model = self.model.as_ref();
        let Some(model) = model.filter(|model| model.generation() == gpu.generation) else {
            self.drawn = None;
            return Next::Idle;
        };
        let most = gpu.caps.max_texture_2d;
        let area = cx.viewport;
        let size = [area.width, area.height].map(|side| (side.round() as u32).clamp(1, most));
        self.area = Some(Rect::new(
            area.x.round(),
            area.y.round(),
            size[0] as f32,
            size[1] as f32,
        ));
        let targets = self.targets.as_ref();
        if targets.is_none_or(|old| old.size != size || old.generation != gpu.generation) {
            self.drawn = None;
            match gpu.checked(|| Targets::new(gpu, model, size)) {
                Ok(targets) => self.targets = Some(targets),
                Err(error) => {
                    tracing::error!(%error, "no texture for a model");
                    self.targets = None;
                    return Next::Idle;
                }
            }
        }
        if let Err(error) = self.upload(gpu) {
            tracing::error!(%error, "the model cannot move");
            self.posed = None;
            self.moved = None;
        }
        if self.drawn != Some(self.look) {
            if let Err(error) = gpu
                .checked(|| self.sort(gpu))
                .unwrap_or_else(|error| Err(error.into()))
            {
                tracing::error!(%error, "a transparent part keeps the order of its file");
                self.sorted.clear();
            }
            self.render(cx.encoder, gpu);
            self.drawn = Some(self.look);
            self.revision += 1;
        }
        Next::Idle
    }

    fn frame(&self) -> Option<SurfaceFrame> {
        let targets = self.targets.as_ref().filter(|_| self.drawn.is_some())?;
        Some(SurfaceFrame {
            view: targets.resolved.clone(),
            size: targets.size,
            encoding: SourceEncoding::SrgbHardware,
            to_working: SRGB_TO_REC2020,
            alpha: TextureAlpha::Premultiplied,
            gain_map: None,
            eyes: EyeLayout::Mono,
            revision: self.revision,
            generation: targets.generation,
            lease: None,
        })
    }

    /// The compositor draws [`ModelSurface::quad`].
    fn draw(&self, _: &mut wgpu::RenderPass<'_>, _: &DrawCx<'_>) {}
}

impl Targets {
    fn new(gpu: &GpuContext, model: &GpuModel, size: [u32; 2]) -> Self {
        let samples = model.renderer.samples;
        let view = |label, format, sample_count, usage| {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent(size),
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
            });
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        };
        let none = wgpu::TextureUsages::empty();
        let shared = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
        let frame = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("model frame"),
            size: FRAME_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            generation: gpu.generation,
            size,
            resolved: view("model picture", COLOR, 1, shared),
            samples: (samples > 1).then(|| view("model samples", COLOR, samples, none)),
            depth: view("model depth", DEPTH, samples, none),
            frame_group: gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("model frame"),
                layout: &model.renderer.frame_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                }],
            }),
            frame,
        }
    }
}

type FrameWords = [u32; FRAME_BYTES as usize / 4];

/// `Frame` in the shader.
fn frame_words(look: &Look, size: [u32; 2], point: f32) -> FrameWords {
    let [width, height] = size.map(|side| side as f32);
    let rig = look.lighting.rig(look.light_turn);
    let bounds = &look.bounds;
    let middle = bounds.middle();
    let radius = (bounds.max - middle).length().max(f32::MIN_POSITIVE);
    let radius = if radius.is_finite() { radius } else { 1.0 };
    let mode = match look.shading {
        Shading::Material => 0.0,
        Shading::Clay => 1.0,
        Shading::Normals => 2.0,
        Shading::Checker => 3.0,
    };
    let floor = Vec3::new(middle.x, bounds.min.y, middle.z);
    let camera = &look.camera;
    let pixels = height / (2.0 * (camera.fov * 0.5).tan());
    let (eye, pixels) = if camera.flat {
        // So far away that all rays are nearly parallel. The shader finds the depth 1 everywhere.
        let away = camera.axes().2 * (camera.distance + radius) * 1e3;
        (camera.pivot + away, pixels / camera.distance)
    } else {
        (camera.eye(), pixels)
    };
    let place = |value: Vec3, w: f32| value.extend(w);
    let rows: [Vec4; 10] = [
        place(eye, mode),
        place(rig.key.direction, rig.key.size),
        place(rig.key.color, 0.0),
        place(rig.fill.direction, rig.fill.size),
        place(rig.fill.color, 0.0),
        place(rig.sky, 0.0),
        place(rig.wall, 0.0),
        place(rig.ground, 0.0),
        place(floor, radius),
        Vec4::new(width, height, grid_square(radius), point * pixels),
    ];
    let words = UniformWords::<{ FRAME_BYTES as usize / 4 }>::new()
        .floats(&look.camera.view_projection(width / height).to_cols_array())
        .floats(&look.root.to_cols_array());
    rows.iter()
        .fold(words, |words, row| words.floats(&row.to_array()))
        .finish()
}

/// A power of ten with ten to a hundred squares below the model.
fn grid_square(radius: f32) -> f32 {
    10.0_f32.powf((radius * 0.2).log10().floor())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_follows_the_size_of_the_model() {
        for (radius, square) in [(1.0, 0.1), (60.0, 10.0), (0.03, 0.001)] {
            assert!((grid_square(radius) / square - 1.0).abs() < 1e-4);
        }
    }
}
