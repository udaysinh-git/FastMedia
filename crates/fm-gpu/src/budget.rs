//! Textures for thumbnails: array pages with one layer for each picture, 02 section 11.
//!
//! All layers of a page have the same size, so one that is no longer needed takes the next
//! picture without a new texture. Pages hold the blocks of BC7 and BC1 as they come from the disk.
//! An adapter that cannot read them gets the pixels in larger pages, and nobody outside notices.
//! The pages have a budget of their own, and what is copied for each frame has a limit.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use fm_core::{
    Cancel, Size, SurfaceKey, SurfaceStage, TextureAlpha, TextureDesc, UploadError, UploadFormat,
    UploadLease,
};

use crate::color::Mat3;
use crate::pool::{PoolHooks, PoolTexture};
use crate::{GpuContext, ShaderLibrary};

const MIB: u64 = 1 << 20;
const LEAST: u64 = 64 * MIB;
const MOST: u64 = 128 * MIB;
/// Copies of single thumbnails that are kept for flights.
const SINGLES: usize = 8;
/// Side of a tiny picture.
const TINY: u32 = 32;
/// Where a picture may begin in the buffer of a frame. Direct3D 12 asks for it.
const PLACEMENT: usize = 512;
/// A copy of fewer bytes says little about the speed.
const MEASURED: u64 = MIB / 2;
/// Copied in each frame even by a slow driver, or a screen would take a second.
const PER_FRAME: u64 = 2 * MIB;

/// A thumbnail that can be drawn from its page.
#[derive(Clone, Debug)]
pub struct ThumbLayer {
    /// The whole page as a 2D array.
    pub page: wgpu::TextureView,
    /// Different for each page of a device.
    pub page_id: u64,
    pub layer: u32,
    /// Side of a layer in texels.
    pub edge: u32,
    /// The picture is in the top left corner. It is upright, premultiplied and in sRGB.
    pub size: [u32; 2],
    /// A tiny picture, which has lost its shape. It is drawn over all of its area.
    pub is_tiny: bool,
}

pub(crate) struct Thumbs {
    gpu: GpuContext,
    hooks: PoolHooks,
    budget: u64,
    state: Mutex<State>,
    /// Draws a layer into a texture of its own. `None` when it could not be made.
    copier: OnceLock<Option<wgpu::RenderPipeline>>,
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
    /// Seconds that a byte takes from here to the buffer, as a moving average.
    pace: f64,
}

/// Pages of one kind can take each other's pictures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Kind {
    edge: u32,
    format: UploadFormat,
}

struct Page {
    id: u64,
    kind: Kind,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    layers: Vec<Option<SurfaceKey>>,
    /// Layers that have been written once.
    written: Vec<bool>,
}

struct Entry {
    page: u64,
    kind: Kind,
    layer: u32,
    size: [u32; 2],
    alpha: TextureAlpha,
    to_working: Mat3,
    last_used: u64,
    /// Rows without padding. `None` once they are on the GPU.
    pixels: Option<Vec<u8>>,
}

/// One picture in the buffer of a frame.
struct Part {
    page: u64,
    offset: usize,
    /// Bytes of a row without and with the padding of the GPU.
    row: usize,
    padded: usize,
    /// Rows of blocks, with those below the picture.
    rows: usize,
    pixels: Vec<u8>,
    texture: wgpu::Texture,
    layer: u32,
    extent: wgpu::Extent3d,
}

impl Kind {
    fn texture_format(self) -> wgpu::TextureFormat {
        match self.format {
            UploadFormat::Bc7Srgb => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            UploadFormat::Bc1Srgb => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
            _ => wgpu::TextureFormat::Rgba8UnormSrgb,
        }
    }

    /// A page takes 6.5 MB, one of tiny pictures 1 MB or less.
    fn layers(self) -> u32 {
        let in_blocks = match self.edge {
            TINY => return 256,
            33..=160 => 256,
            161..=320 => 64,
            _ => 16,
        };
        if self.format.block_side() == 1 {
            in_blocks / 4
        } else {
            in_blocks
        }
    }

    fn page_bytes(self) -> u64 {
        let layer = self.format.row_bytes(self.edge) * u64::from(self.format.rows(self.edge));
        layer * u64::from(self.layers())
    }
}

/// Side of the layers for a thumbnail, or `None` for the other textures.
fn edge(key: &SurfaceKey) -> Option<u32> {
    match key.stage {
        SurfaceStage::Thumb(bucket) => Some(bucket.edge()),
        SurfaceStage::Tiny => Some(TINY),
        _ => None,
    }
}

pub(crate) fn is_thumb(key: &SurfaceKey) -> bool {
    edge(key).is_some()
}

impl Thumbs {
    /// `pool` is the budget for all textures.
    pub fn new(gpu: &GpuContext, hooks: PoolHooks, pool: u64) -> Arc<Self> {
        Arc::new(Self {
            gpu: gpu.clone(),
            hooks,
            budget: (pool / 2).clamp(LEAST, MOST),
            state: Mutex::default(),
            copier: OnceLock::new(),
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
    ) -> Result<Box<dyn UploadLease>, UploadError> {
        if self.gpu.is_lost() {
            return Err(UploadError::NotReady);
        }
        let edge = self.edge_for(desc)?;
        let bytes = whole_bytes(desc.format, desc.size);
        Ok(Box::new(Lease {
            thumbs: Arc::clone(self),
            desc: desc.clone(),
            edge,
            rows: Vec::with_capacity(bytes),
        }))
    }

    /// Several pictures at once, each with all of its rows. Wakes the interface once.
    pub fn insert_all(&self, pictures: &[&(TextureDesc, &[u8])]) -> Result<(), UploadError> {
        if self.gpu.is_lost() {
            return Err(UploadError::NotReady);
        }
        let mut ready = Vec::with_capacity(pictures.len());
        for (desc, rows) in pictures.iter().copied() {
            if self.contains(&desc.key) {
                continue;
            }
            let edge = self.edge_for(desc)?;
            if rows.len() != whole_bytes(desc.format, desc.size) {
                return Err(UploadError::Incomplete);
            }
            let (kind, pixels) = self.prepared(desc, edge, rows.to_vec());
            ready.push((desc, kind, pixels));
        }
        self.insert(ready)
    }

    /// Side of the layers that take this picture.
    fn edge_for(&self, desc: &TextureDesc) -> Result<u32, UploadError> {
        let edge = edge(&desc.key).filter(|_| !desc.size.is_empty());
        let is_float = matches!(
            desc.format,
            UploadFormat::Rgba16Float | UploadFormat::Rgba16FloatHdr
        );
        let Some(edge) = edge.filter(|_| !is_float) else {
            return Err(UploadError::Gpu("not a thumbnail".into()));
        };
        if desc.size.long_edge() > edge {
            return Err(UploadError::TooLarge);
        }
        Ok(edge)
    }

    /// In a form that the adapter can read.
    fn prepared(&self, desc: &TextureDesc, edge: u32, rows: Vec<u8>) -> (Kind, Vec<u8>) {
        let TextureDesc { size, format, .. } = *desc;
        let (format, pixels) = if format.block_side() > 1 && !self.gpu.caps.bc {
            (UploadFormat::Rgba8Srgb, unpack(&rows, size, format))
        } else {
            (format, rows)
        };
        (Kind { edge, format }, pixels)
    }

    fn insert(&self, pictures: Vec<(&TextureDesc, Kind, Vec<u8>)>) -> Result<(), UploadError> {
        let mut gone = Vec::new();
        let mut result = Ok(());
        let mut is_new = false;
        let mut state = self.lock();
        for (desc, kind, pixels) in pictures {
            if state.entries.contains_key(&desc.key) {
                continue;
            }
            let (page, layer) = match state.make_room(&self.gpu, kind, self.budget, &mut gone) {
                Ok(place) => place,
                Err(error) => {
                    result = Err(error);
                    break;
                }
            };
            let last_used = state.frame.max(1);
            state.occupy(page, layer, desc.key);
            state.entries.insert(
                desc.key,
                Entry {
                    page,
                    kind,
                    layer,
                    size: [desc.size.width, desc.size.height],
                    alpha: desc.alpha,
                    to_working: desc.to_working,
                    last_used,
                    pixels: Some(pixels),
                },
            );
            state.waiting.push_back(desc.key);
            is_new = true;
        }
        drop(state);
        if !gone.is_empty() {
            (self.hooks.evicted)(&gone);
        }
        if is_new {
            (self.hooks.wake)();
        }
        result
    }

    /// Copies what fits into this frame, all of it from one buffer. The copies are submitted here,
    /// so that whatever draws or copies a thumbnail next finds it. Returns true when more is
    /// waiting. It takes about as long as `most` at the longest.
    pub fn record(&self, max_bytes: u64, most: Option<Duration>) -> bool {
        let mut state = self.lock();
        let state = &mut *state;
        let in_time =
            |most: Duration| ((most.as_secs_f64() / state.pace.max(1e-12)) as u64).max(PER_FRAME);
        let max_bytes = max_bytes.min(most.map_or(u64::MAX, in_time));
        let start = Instant::now();
        let mut parts = Vec::new();
        let (mut copied, mut end) = (0, 0_usize);
        while copied < max_bytes
            && let Some(key) = state.waiting.pop_front()
        {
            // It may have been evicted before it was copied.
            let Some(entry) = state.entries.get_mut(&key) else {
                continue;
            };
            let Some(page) = state.pages.iter_mut().find(|page| page.id == entry.page) else {
                continue;
            };
            let Some(pixels) = entry.pixels.take() else {
                continue;
            };
            let format = page.kind.format;
            let [width, height] = entry.size;
            let row = format.row_bytes(width) as usize;
            // The first copy fills its layer. wgpu would clear it otherwise, one layer at a time.
            let is_new = !std::mem::replace(&mut page.written[entry.layer as usize], true);
            let side = format.block_side();
            let [across, down] = if is_new {
                [page.kind.edge; 2]
            } else {
                [width, height].map(|pixels| pixels.next_multiple_of(side))
            };
            let padded = format.row_bytes(across) as usize;
            let padded = padded.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
            let rows = format.rows(down) as usize;
            let offset = end.next_multiple_of(PLACEMENT);
            end = offset + padded * rows;
            copied += pixels.len() as u64;
            parts.push(Part {
                page: page.id,
                offset,
                row,
                padded,
                rows,
                pixels,
                texture: page.texture.clone(),
                layer: entry.layer,
                extent: extent(across, down, 1),
            });
            state.revision += 1;
        }
        if !parts.is_empty()
            && let Err(error) = self.copy(&parts, end as u64)
        {
            tracing::warn!(%error, "cannot copy thumbnails");
        }
        if copied >= MEASURED {
            let pace = start.elapsed().as_secs_f64() / copied as f64;
            let old = if state.pace > 0.0 { state.pace } else { pace };
            state.pace = (3.0 * old + pace) / 4.0;
        }
        !state.waiting.is_empty()
    }

    fn copy(&self, parts: &[Part], bytes: u64) -> Result<(), wgpu::MapRangeError> {
        let device = &self.gpu.device;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("thumbnails"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        });
        let mut view = buffer.get_mapped_range_mut(..)?;
        for part in parts {
            for (index, row) in part.pixels.chunks_exact(part.row).enumerate() {
                let at = part.offset + index * part.padded;
                view.slice(at..at + part.row).copy_from_slice(row);
            }
        }
        drop(view);
        buffer.unmap();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("thumbnails"),
        });
        // Neighbours in the buffer that are neighbours in their page too are one copy, which makes
        // hundreds of tiny pictures a handful.
        let follows = |a: &Part, b: &Part| {
            a.page == b.page
                && a.extent == b.extent
                && a.layer + 1 == b.layer
                && a.offset + a.rows * a.padded == b.offset
        };
        for group in parts.chunk_by(follows) {
            let part = &group[0];
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: part.offset as u64,
                        bytes_per_row: Some(part.padded as u32),
                        // Of blocks, not of texels.
                        rows_per_image: Some(part.rows as u32),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &part.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: part.layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    depth_or_array_layers: group.len() as u32,
                    ..part.extent
                },
            );
        }
        self.gpu.queue.submit([encoder.finish()]);
        Ok(())
    }

    /// Compiled behind the first picture and before the first flight, so nobody waits for it.
    pub fn make_copier(&self) {
        self.copier.get_or_init(|| {
            let created = self.gpu.checked(|| create_copier(&self.gpu));
            match created.map_err(|e| e.to_string()).flatten() {
                Ok(pipeline) => Some(pipeline),
                Err(error) => {
                    tracing::warn!(%error, "thumbnails cannot fly");
                    None
                }
            }
        });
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
                edge: page.kind.edge,
                size: entry.size,
                is_tiny: page.kind.edge == TINY,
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
        let copier = self.copier.get()?.as_ref()?;
        let copied = self
            .gpu
            .checked(|| copy_layer(&self.gpu, copier, page, entry));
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
            is_hdr: false,
            mips: 1,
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
        self.pages.iter().map(|page| page.kind.page_bytes()).sum()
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
        kind: Kind,
        budget: u64,
        gone: &mut Vec<SurfaceKey>,
    ) -> Result<(u64, u32), UploadError> {
        for page in self.pages.iter().filter(|page| page.kind == kind) {
            if let Some(layer) = page.layers.iter().position(Option::is_none) {
                return Ok((page.id, layer as u32));
            }
        }
        if self.bytes() + kind.page_bytes() <= budget {
            return self.add_page(gpu, kind);
        }
        // What the last two draws have used stays, as two windows can draw in turns.
        let frame = self.frame;
        let idle = |entry: &Entry| entry.last_used == 0 || entry.last_used + 2 <= frame;
        let oldest = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.kind == kind && idle(entry))
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, entry)| (*key, entry.page, entry.layer));
        if let Some((key, page, layer)) = oldest {
            self.entries.remove(&key);
            gone.push(key);
            return Ok((page, layer));
        }
        // The page whose last use is longest ago. Tiny pictures take little room, so they go last.
        while self.bytes() + kind.page_bytes() > budget {
            let used = |page: &Page| {
                let entries = page.layers.iter().flatten();
                let entries = entries.filter_map(|key| self.entries.get(key));
                let is_idle = entries.clone().all(idle);
                let last = entries.map(|entry| entry.last_used).max();
                (page.kind != kind && is_idle)
                    .then_some((page.kind.edge == TINY, last.unwrap_or_default()))
            };
            let unused = self.pages.iter().enumerate();
            let unused = unused.filter_map(|(at, page)| Some((used(page)?, at)));
            let Some((_, unused)) = unused.min() else {
                return Err(UploadError::OverBudget);
            };
            for key in self.pages.swap_remove(unused).layers.into_iter().flatten() {
                self.entries.remove(&key);
                gone.push(key);
            }
        }
        self.add_page(gpu, kind)
    }

    fn add_page(&mut self, gpu: &GpuContext, kind: Kind) -> Result<(u64, u32), UploadError> {
        let (edge, layers) = (kind.edge, kind.layers());
        let texture = gpu
            .checked(|| {
                gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("thumbnails"),
                    size: extent(edge, edge, layers),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: kind.texture_format(),
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            })
            .map_err(|error| UploadError::Gpu(error.to_string()))?;
        self.last_page += 1;
        self.pages.push(Page {
            id: self.last_page,
            kind,
            view: texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
            texture,
            layers: vec![None; layers as usize],
            written: vec![false; layers as usize],
        });
        Ok((self.last_page, 0))
    }
}

struct Lease {
    thumbs: Arc<Thumbs>,
    desc: TextureDesc,
    edge: u32,
    rows: Vec<u8>,
}

impl UploadLease for Lease {
    fn write(&mut self, first: u32, rows: &[u8], cancel: &Cancel) -> Result<(), UploadError> {
        if cancel.is_cancelled() {
            return Err(UploadError::Cancelled);
        }
        let TextureDesc { size, format, .. } = self.desc;
        let before = first as usize * format.row_bytes(size.width) as usize;
        let whole = whole_bytes(format, size);
        if self.rows.len() != before || self.rows.len() + rows.len() > whole {
            return Err(UploadError::Incomplete);
        }
        self.rows.extend_from_slice(rows);
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), UploadError> {
        let TextureDesc { size, format, .. } = self.desc;
        if self.rows.len() != whole_bytes(format, size) {
            return Err(UploadError::Incomplete);
        }
        let thumbs = self.thumbs;
        let (kind, pixels) = thumbs.prepared(&self.desc, self.edge, self.rows);
        thumbs.insert(vec![(&self.desc, kind, pixels)])?;
        thumbs.make_copier();
        Ok(())
    }
}

fn whole_bytes(format: UploadFormat, size: Size) -> usize {
    format.row_bytes(size.width) as usize * format.rows(size.height) as usize
}

/// The pixels of blocks, for an adapter that cannot read them.
fn unpack(blocks: &[u8], size: Size, format: UploadFormat) -> Vec<u8> {
    let (width, height) = (size.width as usize, size.height as usize);
    let mut out = vec![0; width * height * 4];
    let mut texels = [0; 64];
    let bytes = format.block_bytes() as usize;
    let across = width.div_ceil(4);
    for (index, block) in blocks.chunks_exact(bytes).enumerate() {
        let (left, top) = (index % across * 4, index / across * 4);
        match format {
            UploadFormat::Bc1Srgb => bcdec_rs::bc1(block, &mut texels, 16),
            _ => bcdec_rs::bc7(block, &mut texels, 16),
        }
        let part = (width - left).min(4) * 4;
        for (y, row) in (top..height).zip(texels.as_chunks::<16>().0) {
            let at = (y * width + left) * 4;
            out[at..at + part].copy_from_slice(&row[..part]);
        }
    }
    out
}

fn create_copier(gpu: &GpuContext) -> Result<wgpu::RenderPipeline, String> {
    let module = ShaderLibrary::new()
        .module(&gpu.device, "thumb_copy")
        .map_err(|e| e.to_string())?;
    let descriptor = wgpu::RenderPipelineDescriptor {
        label: Some("thumb copy"),
        layout: None,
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
            targets: &[Some(wgpu::TextureFormat::Rgba8UnormSrgb.into())],
        }),
        multiview_mask: None,
        cache: None,
    };
    Ok(gpu.device.create_render_pipeline(&descriptor))
}

/// Blocks can only be copied into a texture of whole blocks, so the layer is drawn.
fn copy_layer(
    gpu: &GpuContext,
    copier: &wgpu::RenderPipeline,
    page: &Page,
    entry: &Entry,
) -> wgpu::Texture {
    let device = &gpu.device;
    let [width, height] = entry.size;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("thumbnail"),
        size: extent(width, height, 1),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let layer = page.texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("thumbnail"),
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_array_layer: entry.layer,
        array_layer_count: Some(1),
        ..Default::default()
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("thumb copy"),
        layout: &copier.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&layer),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("thumb copy"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &texture.create_view(&wgpu::TextureViewDescriptor::default()),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(copier);
    pass.set_bind_group(0, &group, &[]);
    pass.draw(0..4, 0..1);
    drop(pass);
    gpu.queue.submit([encoder.finish()]);
    texture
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
    fn pages_have_about_the_same_size() {
        for edge in [160, 320, 640] {
            for format in [UploadFormat::Bc7Srgb, UploadFormat::Rgba8Srgb] {
                let kind = Kind { edge, format };
                assert_eq!(kind.page_bytes(), 6_553_600, "{kind:?}");
            }
        }
        let tiny = Kind {
            edge: TINY,
            format: UploadFormat::Bc1Srgb,
        };
        assert_eq!(tiny.page_bytes(), 256 * 512);
    }

    #[test]
    fn blocks_over_the_edge_are_cut_off() {
        // One colour in mode 6: both ends 100, and the lowest bits set.
        let mut bits = 1_u128 << 6;
        for value in 0..8 {
            bits |= 100 << (7 + 7 * value);
        }
        bits |= 3 << 63;
        let blocks = bits.to_le_bytes().repeat(2);
        let pixels = unpack(&blocks, Size::new(5, 3), UploadFormat::Bc7Srgb);
        assert_eq!(pixels, [201; 5 * 3 * 4]);
    }
}
