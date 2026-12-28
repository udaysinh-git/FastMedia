use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fm_3d::RenderError;
use fm_core::{Cancel, tune};
use fm_gpu::{GpuContext, wgpu};
use fm_model::glam::Vec3;
use fm_model::splat::{BASE_WORDS, Extent, Head, PART, Part, depth_of_pick};
use fm_model::{Aabb, Ray};

use crate::renderer::Renderer;
use crate::sort::{Places, Sight, Sorter};

/// Called on any thread when there is something new to draw.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Bytes on the GPU: the splat, and its number in two orders.
const BASE_BYTES: u64 = BASE_WORDS as u64 * 4 + 8;
const BAND_BYTES: u64 = 16;
/// In main memory, of the place and for sorting.
const MAIN_BYTES: u64 = 16 + 4 + 4;
/// When nobody knows how much the adapter has.
const USUAL_BUDGET: u64 = 1 << 30;
/// Parts whose copies may wait for the GPU.
const PARTS_AHEAD: usize = 4;
/// A copy that takes longer than this does not end any more.
const PATIENCE: Duration = Duration::from_secs(20);

/// How much of a file is there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub loaded: usize,
    /// Nothing follows.
    pub is_done: bool,
    /// The file ended too early or a part of it could not be read.
    pub is_damaged: bool,
}

/// The splats of one file on the GPU, which come in while they are drawn.
pub struct Splats {
    renderer: Arc<Renderer>,
    pub head: Head,
    /// Bands of harmonics that fit the memory.
    pub degree: u8,
    pub(crate) columns: u32,
    base: wgpu::Texture,
    harmonics: wgpu::Texture,
    pub(crate) group: wgpu::BindGroup,
    shared: Arc<Shared>,
    sorter: Option<JoinHandle<()>>,
}

pub(crate) struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    stop: AtomicBool,
}

#[derive(Default)]
struct State {
    parts: Vec<Places>,
    progress: Progress,
    bounds: Aabb,
    extent: Option<Extent>,
    sight: Option<Sight>,
    /// The last order is not the one for `sight` and for all parts.
    is_stale: bool,
    /// How many splats the last order had to choose from.
    sorted: usize,
    ready: Option<Arc<Order>>,
}

/// The splats from back to front.
pub(crate) struct Order {
    pub buffer: Arc<wgpu::Buffer>,
    pub count: u32,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How many bands of harmonics fit, for so many splats.
fn fitting(head: &Head, budget: u64) -> Result<u8, RenderError> {
    let needed = |degree: u8| (BASE_BYTES + BAND_BYTES * u64::from(degree)) * head.count as u64;
    let fits = |degree: &u8| needed(*degree) <= budget;
    (0..=head.degree)
        .rev()
        .find(fits)
        .ok_or(RenderError::TooLarge {
            needed: needed(0),
            allowed: budget,
        })
}

/// What the settings say, or most of what is free.
fn budget(gpu: &GpuContext) -> u64 {
    match tune::GPU_MEMORY_MB.bytes() {
        0 => gpu
            .free_memory()
            .map_or(USUAL_BUDGET, |free| free / 4 * 3),
        chosen => chosen,
    }
}

/// The splats in a row of a texture, so that a part has whole rows.
fn columns(widest: u32) -> u32 {
    let mut columns = 2048;
    while columns > 256 && columns * 3 > widest {
        columns /= 2;
    }
    columns
}

impl Splats {
    /// Takes the memory for all splats of a file. Not for the interface thread.
    pub(crate) fn new(
        gpu: &GpuContext,
        renderer: &Arc<Renderer>,
        head: &Head,
        wake: Option<Wake>,
    ) -> Result<Self, RenderError> {
        let degree = fitting(head, budget(gpu))?;
        let columns = columns(gpu.caps.max_texture_2d);
        let rows = (head.count as u64).div_ceil(columns.into());
        let bytes = head.count as u64 * 4;
        for (needed, allowed) in [
            (rows, u64::from(gpu.caps.max_texture_2d)),
            (bytes, gpu.caps.max_buffer),
        ] {
            if needed > allowed {
                let each = BASE_BYTES * head.count as u64;
                return Err(RenderError::TooLarge {
                    needed: each,
                    allowed: (each as f64 * allowed as f64 / needed as f64) as u64,
                });
            }
        }
        let made = gpu.checked(|| {
            let texture = |label, width, height| {
                gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba32Uint,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            };
            let base = texture("splats", columns * 2, rows as u32);
            let harmonics = match degree {
                0 => texture("no harmonics", 1, 1),
                _ => texture("harmonics", columns * u32::from(degree), rows as u32),
            };
            let views = [&base, &harmonics].map(|texture| texture.create_view(&Default::default()));
            let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("splats"),
                layout: &renderer.splats_layout,
                entries: &[0, 1].map(|at: u32| wgpu::BindGroupEntry {
                    binding: at,
                    resource: wgpu::BindingResource::TextureView(&views[at as usize]),
                }),
            });
            let buffers = [(); 2].map(|()| Arc::new(order_buffer(gpu, head.count)));
            (base, harmonics, group, buffers)
        })?;
        let (base, harmonics, group, buffers) = made;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let (queue, about) = (gpu.queue.clone(), Arc::clone(&shared));
        let work = move || sort_always(&queue, &about, &buffers, wake.as_ref());
        let sorter = std::thread::Builder::new()
            .name("splat order".into())
            .spawn(work)
            .map_err(|error| RenderError::NoAnswer(error.to_string()))?;
        Ok(Self {
            renderer: Arc::clone(renderer),
            head: *head,
            degree,
            columns,
            base,
            harmonics,
            group,
            shared,
            sorter: Some(sorter),
        })
    }

    pub fn renderer(&self) -> &Arc<Renderer> {
        &self.renderer
    }

    /// See [`GpuContext::generation`].
    pub fn generation(&self) -> u64 {
        self.renderer.generation
    }

    pub fn progress(&self) -> Progress {
        self.shared.state().progress
    }

    /// The box around all that are there, in the axes of the file.
    pub fn bounds(&self) -> Aabb {
        self.shared.state().bounds
    }

    /// Where most of them are, in the axes of the file.
    pub fn extent(&self) -> Option<Extent> {
        self.shared.state().extent
    }

    /// Bytes on the GPU and in main memory.
    pub fn memory(&self) -> u64 {
        let each = BASE_BYTES + BAND_BYTES * u64::from(self.degree) + MAIN_BYTES;
        each * self.head.count as u64
    }

    /// Where a ray in the axes of the file meets something solid. It looks at every splat, so it is
    /// for a click.
    pub fn pick(&self, ray: &Ray, width: f32, spread: f32) -> Option<Vec3> {
        let parts = self.parts();
        let places = parts.iter().flat_map(|part| part.iter().copied());
        let along = depth_of_pick(places, ray, width, spread)?;
        Some(ray.origin + ray.direction * along)
    }

    pub(crate) fn parts(&self) -> Vec<Places> {
        self.shared.state().parts.clone()
    }

    /// Asks for the order in which they are seen from here. It comes with [`Splats::take_order`].
    pub(crate) fn ask(&self, sight: Sight) {
        let mut state = self.shared.state();
        if state.sight != Some(sight) {
            state.sight = Some(sight);
            state.is_stale = true;
            drop(state);
            self.shared.changed.notify_all();
        }
    }

    /// The newest order, once. The one before has to be dropped first.
    pub(crate) fn take_order(&self) -> Option<Arc<Order>> {
        self.shared.state().ready.take()
    }

    pub(crate) fn has_order(&self) -> bool {
        self.shared.state().ready.is_some()
    }

    /// The buffer of a dropped order can be written again.
    pub(crate) fn order_dropped(&self) {
        self.shared.changed.notify_all();
    }

    /// Copies a part to the GPU.
    pub(crate) fn add(&self, gpu: &GpuContext, part: &Part) {
        let row = (part.first as u32) / self.columns;
        let words = part.base.as_flattened();
        write(gpu, &self.base, row, words, self.columns * 2);
        if self.degree > 0 {
            let width = self.columns * u32::from(self.degree);
            write(gpu, &self.harmonics, row, &part.harmonics, width);
        }
        // Nothing else may send the copies on their way when no frame is drawn.
        gpu.queue.submit([]);
        if part.base.is_empty() {
            return;
        }
        let place = |words: &[u32; BASE_WORDS]| {
            [words[0], words[1], words[2], words[3]].map(f32::from_bits)
        };
        let places: Places = part.base.iter().map(place).collect();
        let mut bounds = Aabb::EMPTY;
        for [x, y, z, _] in places.iter().filter(|place| place[3] > 0.0) {
            bounds.add(Vec3::new(*x, *y, *z));
        }
        let mut state = self.shared.state();
        state.progress.loaded += places.len();
        state.parts.push(places);
        if !bounds.is_empty() {
            state.bounds.add(bounds.min);
            state.bounds.add(bounds.max);
        }
        // Each order costs as much as all splats so far, so the first ones come often and the later
        // ones do not.
        let is_much = state.progress.loaded >= state.sorted + state.sorted / 8 + PART;
        let is_first = state.parts.len() == 1;
        state.is_stale |= is_much || is_first;
        drop(state);
        if is_first {
            self.measure();
        }
        self.shared.changed.notify_all();
    }

    fn measure(&self) {
        let parts = self.parts();
        let count = parts.iter().map(|part| part.len()).sum();
        let places = parts.iter().flat_map(|part| part.iter().copied());
        let extent = Extent::of(places, count);
        self.shared.state().extent = extent;
    }

    /// Nothing follows.
    pub(crate) fn finish(&self, is_damaged: bool) {
        self.measure();
        let mut state = self.shared.state();
        state.progress.is_done = true;
        state.progress.is_damaged = is_damaged;
        state.is_stale |= state.sorted != state.progress.loaded;
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl Drop for Splats {
    /// The thread uses the driver, which must not go away under it. It looks at the flag after every
    /// few thousand splats.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // The thread is either before the look at the flag or already waiting.
        drop(self.shared.state());
        self.shared.changed.notify_all();
        if let Some(sorter) = self.sorter.take()
            && sorter.join().is_err()
        {
            tracing::error!("the thread that sorts splats has crashed");
        }
    }
}

pub(crate) fn order_buffer(gpu: &GpuContext, count: usize) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("splat order"),
        size: count.max(1) as u64 * 4,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The last row may be only partly full.
fn write(gpu: &GpuContext, texture: &wgpu::Texture, row: u32, words: &[u32], width: u32) {
    let line = width as usize * 4;
    let whole = words.len() / line * line;
    let copy = |row: u32, words: &[u32]| {
        let rows = (words.len() / line) as u32;
        if rows == 0 {
            return;
        }
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d { x: 0, y: row, z: 0 },
                ..texture.as_image_copy()
            },
            bytemuck::cast_slice(words),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 16),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
    };
    copy(row, &words[..whole]);
    if whole < words.len() {
        let mut last = words[whole..].to_vec();
        last.resize(line, 0);
        copy(row + (whole / line) as u32, &last);
    }
}

/// Keeps the copies of a large file from filling the memory when the GPU is slower than the disk.
#[derive(Default)]
pub(crate) struct Pace {
    under_way: Vec<Arc<AtomicBool>>,
}

impl Pace {
    /// Waits until only a few parts are under way.
    pub fn added(&mut self, gpu: &GpuContext, cancel: &Cancel) -> Result<(), RenderError> {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        gpu.queue
            .on_submitted_work_done(move || flag.store(true, Ordering::Release));
        self.under_way.push(done);
        let begun = Instant::now();
        loop {
            // A wait inside the driver would keep the interface thread from its next frame.
            if gpu.device.poll(wgpu::PollType::Poll).is_err() || gpu.is_lost() {
                return Err(RenderError::NoAnswer("the device is lost".into()));
            }
            self.under_way.retain(|done| !done.load(Ordering::Acquire));
            if self.under_way.len() < PARTS_AHEAD {
                return Ok(());
            }
            if cancel.is_cancelled() {
                return Err(RenderError::Cancelled);
            }
            if begun.elapsed() > PATIENCE {
                return Err(RenderError::NoAnswer("a copy took too long".into()));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The thread of [`Splats`]. There are two buffers: one is drawn with, or waits to be, and the other
/// is free. While both are in use nobody has looked at the last order yet, so there is no need for
/// another one.
fn sort_always(
    queue: &wgpu::Queue,
    shared: &Shared,
    buffers: &[Arc<wgpu::Buffer>; 2],
    wake: Option<&Wake>,
) {
    let mut sorter = Sorter::default();
    loop {
        let (parts, sight, buffer) = {
            let mut state = shared.state();
            loop {
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                let free = buffers.iter().find(|one| Arc::strong_count(one) == 1);
                if state.is_stale
                    && let (Some(sight), Some(buffer)) = (state.sight, free)
                    && !state.parts.is_empty()
                {
                    state.is_stale = false;
                    state.sorted = state.progress.loaded;
                    break (state.parts.clone(), sight, Arc::clone(buffer));
                }
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let begun = Instant::now();
        if !sorter.sort(&parts, &sight, &shared.stop) {
            return;
        }
        let sorted = begun.elapsed();
        if !sorter.order.is_empty() {
            queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&sorter.order));
        }
        tracing::trace!(splats = sorter.order.len(), ?sorted, all = ?begun.elapsed(), "sorted");
        let order = Arc::new(Order {
            buffer,
            count: sorter.order.len() as u32,
        });
        shared.state().ready = Some(order);
        if let Some(wake) = wake {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use fm_core::FormatId;

    use super::*;

    #[test]
    fn harmonics_go_before_the_splats_do() {
        let head = Head {
            format: FormatId::PlySplat,
            count: 1_000_000,
            degree: 3,
            antialiased: false,
            is_y_down: true,
        };
        assert_eq!(fitting(&head, 100_000_000).unwrap(), 3);
        assert_eq!(fitting(&head, 72_000_000).unwrap(), 2);
        assert_eq!(fitting(&head, 40_000_000).unwrap(), 0);
        let refused = fitting(&head, 39_000_000);
        assert!(matches!(
            refused,
            Err(RenderError::TooLarge {
                needed: 40_000_000,
                allowed: 39_000_000
            })
        ));
    }

    #[test]
    fn a_part_has_whole_rows() {
        for (widest, wanted) in [(16_384, 2048), (4096, 1024), (2048, 512)] {
            assert_eq!(columns(widest), wanted);
            assert!(PART.is_multiple_of(wanted as usize));
        }
    }
}
