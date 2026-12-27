//! Textures for thumbnails: array pages with one layer for each picture, 02 section 11.
//!
//! All layers of a page have the same size, so one that is no longer needed takes the next
//! picture without a new texture. The pages have a budget of their own, and only a few megabytes
//! are copied for each frame.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use fm_core::{
    Cancel, SurfaceKey, SurfaceStage, TextureAlpha, TextureDesc, ThumbBucket, UploadError,
    UploadFormat, UploadLease,
};

use crate::GpuContext;
use crate::color::Mat3;
use crate::pool::{PoolHooks, PoolTexture};

const MIB: u64 = 1 << 20;
const LEAST: u64 = 64 * MIB;
const MOST: u64 = 128 * MIB;
/// Copied in one frame. About 12 thumbnails of 256 texels with their mips.
const PER_FRAME: u64 = 4 * MIB;
/// Copies of single thumbnails that are kept for flights.
const SINGLES: usize = 8;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Each page has the size of the bucket and one level of half the size.
const MIPS: u32 = 2;

/// A thumbnail that can be drawn from its page.
#[derive(Clone, Debug)]
pub struct ThumbLayer {
    /// The whole page as a 2D array with two mips.
    pub page: wgpu::TextureView,
    /// Different for each page of a device.
    pub page_id: u64,
    pub layer: u32,
    /// Side of a layer in texels.
    pub edge: u32,
    /// The picture is in the top left corner. It is upright, premultiplied and in sRGB.
    pub size: [u32; 2],
}

pub(crate) struct Thumbs {
    gpu: GpuContext,
    hooks: PoolHooks,
    budget: u64,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pages: Vec<Page>,
    entries: HashMap<SurfaceKey, Entry>,
    /// Filled layers that wait for their copy.
    waiting: VecDeque<SurfaceKey>,
    singles: VecDeque<(SurfaceKey, PoolTexture)>,
    /// Counts the draws, for the eviction order.
    frame: u64,
    revision: u64,
    last_page: u64,
}

struct Page {
    id: u64,
    bucket: ThumbBucket,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    layers: Vec<Option<SurfaceKey>>,
}

struct Entry {
    page: u64,
    layer: u32,
    size: [u32; 2],
    alpha: TextureAlpha,
    to_working: Mat3,
    last_used: u64,
    /// `None` once it is on the GPU.
    pixels: Option<Padded>,
}

/// Both levels of a layer. The edge pixels are repeated to the right and below, so that the filter
/// never reaches what an earlier picture has left there.
struct Padded {
    size: [u32; 2],
    levels: [Vec<u8>; MIPS as usize],
}

impl Thumbs {
    /// `pool` is the budget for all textures.
    pub fn new(gpu: &GpuContext, hooks: PoolHooks, pool: u64) -> Arc<Self> {
        Arc::new(Self {
            gpu: gpu.clone(),
            hooks,
            budget: (pool / 2).clamp(LEAST, MOST),
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Bytes of all pages.
    pub fn bytes(&self) -> u64 {
        self.lock().bytes()
    }

    pub fn revision(&self) -> u64 {
        self.lock().revision
    }

    pub fn contains(&self, key: &SurfaceKey) -> bool {
        self.lock().entries.contains_key(key)
    }

    pub fn retire(&self, key: &SurfaceKey) {
        if let Some(entry) = self.lock().entries.get_mut(key) {
            entry.last_used = 0;
        }
    }

    pub fn size(&self, key: &SurfaceKey) -> Option<[u32; 2]> {
        let state = self.lock();
        let entry = state.entries.get(key)?;
        entry.pixels.is_none().then_some(entry.size)
    }

    pub fn begin(
        self: &Arc<Self>,
        desc: &TextureDesc,
        bucket: ThumbBucket,
    ) -> Result<Box<dyn UploadLease>, UploadError> {
        if self.gpu.is_lost() {
            return Err(UploadError::NotReady);
        }
        if desc.size.is_empty() || desc.format != UploadFormat::Rgba8Srgb {
            return Err(UploadError::Gpu("not a thumbnail".into()));
        }
        if desc.size.long_edge() > bucket.edge() {
            return Err(UploadError::TooLarge);
        }
        Ok(Box::new(Lease {
            thumbs: Arc::clone(self),
            desc: desc.clone(),
            bucket,
            rows: Vec::with_capacity(desc.size.pixels() as usize * 4),
        }))
    }

    fn insert(
        &self,
        desc: &TextureDesc,
        bucket: ThumbBucket,
        pixels: Padded,
    ) -> Result<(), UploadError> {
        let mut gone = Vec::new();
        let mut state = self.lock();
        if state.entries.contains_key(&desc.key) {
            return Ok(());
        }
        let place = state.make_room(&self.gpu, bucket, self.budget, &mut gone);
        if let Ok((page, layer)) = place {
            let last_used = state.frame.max(1);
            state.occupy(page, layer, desc.key);
            state.entries.insert(
                desc.key,
                Entry {
                    page,
                    layer,
                    size: [desc.size.width, desc.size.height],
                    alpha: desc.alpha,
                    to_working: desc.to_working,
                    last_used,
                    pixels: Some(pixels),
                },
            );
            state.waiting.push_back(desc.key);
        }
        drop(state);
        if !gone.is_empty() {
            (self.hooks.evicted)(&gone);
        }
        place?;
        (self.hooks.wake)();
        Ok(())
    }

    /// Copies what fits into this frame. The copies run before the next submit. Returns true when
    /// more is waiting.
    pub fn record(&self, max_bytes: u64) -> bool {
        let limit = if max_bytes == u64::MAX {
            max_bytes
        } else {
            max_bytes.min(PER_FRAME)
        };
        let mut state = self.lock();
        let state = &mut *state;
        let mut copied = 0;
        while copied < limit
            && let Some(key) = state.waiting.pop_front()
        {
            // It may have been evicted before it was copied.
            let Some(entry) = state.entries.get_mut(&key) else {
                continue;
            };
            let Some(page) = state.pages.iter().find(|page| page.id == entry.page) else {
                continue;
            };
            let Some(pixels) = entry.pixels.take() else {
                continue;
            };
            for (level, bytes) in (0..).zip(&pixels.levels) {
                let [width, height] = pixels.size.map(|side| side >> level);
                self.gpu.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &page.texture,
                        mip_level: level,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: entry.layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                copied += bytes.len() as u64;
            }
            state.revision += 1;
        }
        !state.waiting.is_empty()
    }

    /// The layers for one draw. Counts as a use for the eviction order.
    pub fn layers(
        &self,
        keys: impl Iterator<Item = Option<SurfaceKey>>,
    ) -> Vec<Option<ThumbLayer>> {
        let mut state = self.lock();
        let state = &mut *state;
        state.frame += 1;
        keys.map(|key| {
            let entry = state.entries.get_mut(&key?)?;
            entry.last_used = state.frame;
            if entry.pixels.is_some() {
                return None;
            }
            let page = state.pages.iter().find(|page| page.id == entry.page)?;
            Some(ThumbLayer {
                page: page.view.clone(),
                page_id: page.id,
                layer: entry.layer,
                edge: page.bucket.edge(),
                size: entry.size,
            })
        })
        .collect()
    }

    /// A copy of one thumbnail in a texture of its own. It outlives the layer, so an eviction
    /// cannot blank a picture in a flight.
    pub fn single(&self, key: &SurfaceKey) -> Option<PoolTexture> {
        let mut state = self.lock();
        if let Some((_, texture)) = state.singles.iter().find(|(known, _)| known == key) {
            return Some(texture.clone());
        }
        let entry = state.entries.get(key)?;
        if entry.pixels.is_some() {
            return None;
        }
        let page = state.pages.iter().find(|page| page.id == entry.page)?;
        let [width, height] = entry.size;
        let mips = MIPS.min(width.max(height).ilog2() + 1);
        let copied = self.gpu.checked(|| {
            let device = &self.gpu.device;
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("thumbnail"),
                size: extent(width, height, 1),
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            for level in 0..mips {
                let at = |texture, z| wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: level,
                    origin: wgpu::Origin3d { x: 0, y: 0, z },
                    aspect: wgpu::TextureAspect::All,
                };
                encoder.copy_texture_to_texture(
                    at(&page.texture, entry.layer),
                    at(&texture, 0),
                    extent((width >> level).max(1), (height >> level).max(1), 1),
                );
            }
            self.gpu.queue.submit([encoder.finish()]);
            texture
        });
        let texture = match copied {
            Ok(texture) => texture,
            Err(error) => {
                tracing::warn!(%error, "cannot copy a thumbnail");
                return None;
            }
        };
        let single = PoolTexture {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            size: entry.size,
            alpha: entry.alpha,
            to_working: entry.to_working,
            mips,
            generation: self.gpu.generation,
            revision: SINGLE_REVISIONS + state.revision,
        };
        state.revision += 1;
        if state.singles.len() == SINGLES {
            state.singles.pop_front();
        }
        state.singles.push_back((*key, single.clone()));
        Some(single)
    }
}

/// Keeps the revisions apart from those of the other textures of the pool.
const SINGLE_REVISIONS: u64 = 1 << 63;

impl State {
    fn bytes(&self) -> u64 {
        self.pages.iter().map(|page| page_bytes(page.bucket)).sum()
    }

    fn occupy(&mut self, page: u64, layer: u32, key: SurfaceKey) {
        if let Some(page) = self.pages.iter_mut().find(|p| p.id == page) {
            page.layers[layer as usize] = Some(key);
        }
    }

    /// A free layer: from a page, from a new page, from the thumbnail that was not drawn for the
    /// longest time, or from a page of another size.
    fn make_room(
        &mut self,
        gpu: &GpuContext,
        bucket: ThumbBucket,
        budget: u64,
        gone: &mut Vec<SurfaceKey>,
    ) -> Result<(u64, u32), UploadError> {
        for page in self.pages.iter().filter(|page| page.bucket == bucket) {
            if let Some(layer) = page.layers.iter().position(Option::is_none) {
                return Ok((page.id, layer as u32));
            }
        }
        if self.bytes() + page_bytes(bucket) <= budget {
            return self.add_page(gpu, bucket);
        }
        // What the last two draws have used stays, as two windows can draw in turns.
        let frame = self.frame;
        let idle = |entry: &Entry| entry.last_used == 0 || entry.last_used + 2 <= frame;
        let bucket_of = |id: u64| self.pages.iter().find(|p| p.id == id).map(|p| p.bucket);
        let oldest = self
            .entries
            .iter()
            .filter(|(_, entry)| idle(entry) && bucket_of(entry.page) == Some(bucket))
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, entry)| (*key, entry.page, entry.layer));
        if let Some((key, page, layer)) = oldest {
            self.entries.remove(&key);
            gone.push(key);
            return Ok((page, layer));
        }
        let unused = self.pages.iter().position(|page| {
            page.bucket != bucket
                && page
                    .layers
                    .iter()
                    .flatten()
                    .all(|key| self.entries.get(key).is_none_or(idle))
        });
        let Some(unused) = unused else {
            return Err(UploadError::OverBudget);
        };
        for key in self.pages.swap_remove(unused).layers.into_iter().flatten() {
            self.entries.remove(&key);
            gone.push(key);
        }
        if self.bytes() + page_bytes(bucket) > budget {
            return Err(UploadError::OverBudget);
        }
        self.add_page(gpu, bucket)
    }

    fn add_page(
        &mut self,
        gpu: &GpuContext,
        bucket: ThumbBucket,
    ) -> Result<(u64, u32), UploadError> {
        let (edge, layers) = (bucket.edge(), layers(bucket));
        let texture = gpu
            .checked(|| {
                gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("thumbnails"),
                    size: extent(edge, edge, layers),
                    mip_level_count: MIPS,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_DST
                        | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                })
            })
            .map_err(|error| UploadError::Gpu(error.to_string()))?;
        self.last_page += 1;
        self.pages.push(Page {
            id: self.last_page,
            bucket,
            view: texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
            texture,
            layers: vec![None; layers as usize],
        });
        Ok((self.last_page, 0))
    }
}

struct Lease {
    thumbs: Arc<Thumbs>,
    desc: TextureDesc,
    bucket: ThumbBucket,
    rows: Vec<u8>,
}

impl UploadLease for Lease {
    fn write(&mut self, first: u32, rows: &[u8], cancel: &Cancel) -> Result<(), UploadError> {
        if cancel.is_cancelled() {
            return Err(UploadError::Cancelled);
        }
        let row = self.desc.size.width as usize * 4;
        let whole = row * self.desc.size.height as usize;
        if self.rows.len() != first as usize * row || self.rows.len() + rows.len() > whole {
            return Err(UploadError::Incomplete);
        }
        self.rows.extend_from_slice(rows);
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), UploadError> {
        let size = [self.desc.size.width, self.desc.size.height];
        if self.rows.len() != size[0] as usize * size[1] as usize * 4 {
            return Err(UploadError::Incomplete);
        }
        let pixels = Padded::new(&self.rows, size, self.bucket.edge());
        self.thumbs.insert(&self.desc, self.bucket, pixels)
    }
}

impl Padded {
    fn new(rows: &[u8], [width, height]: [u32; 2], edge: u32) -> Self {
        // The edge of every bucket is even, so the result is even too.
        let size = [width, height].map(|side| (side + 2).next_multiple_of(2).min(edge));
        let row = width as usize * 4;
        let mut full = Vec::with_capacity(size[0] as usize * size[1] as usize * 4);
        for y in 0..size[1] {
            let line = &rows[y.min(height - 1) as usize * row..][..row];
            full.extend_from_slice(line);
            for _ in width..size[0] {
                full.extend_from_slice(&line[row - 4..]);
            }
        }
        let half = halve(&full, size[0] as usize);
        Self {
            size,
            levels: [full, half],
        }
    }
}

/// Averages blocks of 2 x 2 pixels in linear light. Both sides are even.
fn halve(pixels: &[u8], width: usize) -> Vec<u8> {
    static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        std::array::from_fn(|value| {
            let value = value as f32 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    let linear = &*LINEAR;
    let encode = |value: f32| {
        let value = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u8
    };
    let (pixels, _) = pixels.as_chunks::<4>();
    let mut out = Vec::with_capacity(pixels.len());
    for rows in pixels.chunks_exact(width * 2) {
        let (upper, lower) = rows.split_at(width);
        let pairs = upper
            .as_chunks::<2>()
            .0
            .iter()
            .zip(lower.as_chunks::<2>().0);
        for ([a, b], [c, d]) in pairs {
            let sum = |i: usize| -> f32 {
                [a, b, c, d]
                    .iter()
                    .map(|pixel| linear[usize::from(pixel[i])])
                    .sum()
            };
            let alpha: u32 = [a, b, c, d].iter().map(|pixel| u32::from(pixel[3])).sum();
            out.extend((0..3).map(|i| encode(sum(i) / 4.0)));
            out.push(((alpha + 2) / 4) as u8);
        }
    }
    out
}

/// The bucket of a thumbnail, or `None` for the other textures.
pub(crate) fn bucket(key: &SurfaceKey) -> Option<ThumbBucket> {
    match key.stage {
        SurfaceStage::Thumb(bucket) => Some(bucket),
        _ => None,
    }
}

fn layers(bucket: ThumbBucket) -> u32 {
    match bucket {
        ThumbBucket::Px128 => 256,
        ThumbBucket::Px256 => 64,
        ThumbBucket::Px512 => 16,
        ThumbBucket::Px640 => 10,
    }
}

fn page_bytes(bucket: ThumbBucket) -> u64 {
    let edge = u64::from(bucket.edge());
    edge * edge * 5 * u64::from(layers(bucket))
}

fn extent(width: u32, height: u32, depth_or_array_layers: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_has_repeated_edges_and_half_the_size_below() {
        let pixels = Padded::new(&[10, 20, 30, 255].repeat(3 * 5), [3, 5], 128);
        assert_eq!(pixels.size, [6, 8]);
        assert_eq!(pixels.levels[0], [10, 20, 30, 255].repeat(48));
        assert_eq!(pixels.levels[1], [10, 20, 30, 255].repeat(12));
        let full = Padded::new(&[0; 128 * 128 * 4], [128, 128], 128);
        assert_eq!(full.size, [128, 128]);
    }
}
