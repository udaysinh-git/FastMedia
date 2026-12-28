use fm_core::tune;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fm_core::{
    Cancel, GpuLimits, SurfaceKey, SurfaceStage, TextureAlpha, TextureClass, TextureDesc,
    UploadError, UploadFormat, UploadLease, Uploader,
};

use crate::budget::{self, ThumbLayer, Thumbs};
use crate::color::Mat3;
use crate::mips::{self, MipPipelines};
use crate::staging::Staging;
use crate::{GpuContext, native};

const MIB: u64 = 1 << 20;
/// Bytes for all textures, whatever the system reports as free.
const LARGEST_BUDGET: u64 = 512 * MIB;
/// Enough for one picture of 24 megapixels with mips.
const SMALLEST_BUDGET: u64 = 128 * MIB;
/// When the system reports nothing.
const UNKNOWN_BUDGET: u64 = 256 * MIB;

/// The textures of all pictures on one device, with the staging memory that fills them.
///
/// One per [`GpuContext`]; after a device loss a new one replaces it. The engine sees it as an
/// [`Uploader`] and calls it from decode threads. `record`, `submitted` and `idle` belong to the
/// interface thread. `fm-scene` implements its `SurfaceStore` for it.
///
/// The staging memory is eight buffers of 8 MiB, 02 section 4. They become free only when
/// `record` and `submitted` run, so the interface calls both after each `PoolHooks::wake`, also
/// while no window can be drawn.
#[derive(Debug)]
pub struct TexturePool {
    shared: Arc<Shared>,
}

/// Gets the keys of textures that are gone.
pub type EvictedFn = dyn Fn(&[SurfaceKey]) + Send + Sync;

/// How the pool reports back. Both are called from any thread and must not block.
#[derive(Clone)]
pub struct PoolHooks {
    /// A texture is ready to be copied, so a frame with `Dirty::MEDIA` is due.
    pub wake: Arc<dyn Fn() + Send + Sync>,
    /// Goes to `Engine::texture_evicted`.
    pub evicted: Arc<EvictedFn>,
}

impl fmt::Debug for PoolHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoolHooks").finish_non_exhaustive()
    }
}

/// A complete texture of the pool. Holding a clone keeps it in GPU memory.
#[derive(Clone, Debug)]
pub struct PoolTexture {
    /// All mips of the picture.
    pub view: wgpu::TextureView,
    /// Stored size, before the orientation is applied.
    pub size: [u32; 2],
    pub alpha: TextureAlpha,
    pub to_working: Mat3,
    /// It has light above SDR white.
    pub is_hdr: bool,
    pub mips: u32,
    /// See [`GpuContext::generation`].
    pub generation: u64,
    /// Different for every upload of this pool.
    pub revision: u64,
}

struct Shared {
    gpu: GpuContext,
    budget: u64,
    hooks: PoolHooks,
    staging: Arc<Staging>,
    mips: MipPipelines,
    thumbs: Arc<Thumbs>,
    state: Mutex<State>,
}

impl Shared {
    /// What the settings say counts more than what fits the adapter.
    fn budget(&self) -> u64 {
        match tune::GPU_MEMORY_MB.bytes() {
            0 => self.budget,
            chosen => chosen,
        }
    }
}

#[derive(Default)]
struct State {
    entries: HashMap<SurfaceKey, Entry>,
    /// Filled buffers, in the order of the rows within each texture.
    transfers: VecDeque<Transfer>,
    /// Buffers whose copies are in an encoder that has not been submitted.
    recorded: Vec<wgpu::Buffer>,
    /// Counts uses, for the eviction order.
    clock: u64,
    revision: u64,
}

struct Entry {
    revision: u64,
    bytes: u64,
    class: TextureClass,
    last_used: u64,
    /// `None` until everything is copied.
    ready: Option<PoolTexture>,
}

/// One buffer on its way into a texture.
struct Transfer {
    key: SurfaceKey,
    buffer: wgpu::Buffer,
    first: u32,
    rows: u32,
    bytes_per_row: u32,
    /// What the texture becomes when this is its last copy.
    done: Option<PoolTexture>,
    texture: wgpu::Texture,
    mip_pipeline: Option<wgpu::RenderPipeline>,
    revision: u64,
}

impl TexturePool {
    pub fn new(gpu: &GpuContext, hooks: PoolHooks) -> Arc<Self> {
        let budget = budget(native::free_memory(&gpu.adapter));
        tracing::debug!(budget, "texture budget");
        Self::with_budget(gpu, hooks, budget)
    }

    /// `budget` is the size of all textures together in bytes.
    pub fn with_budget(gpu: &GpuContext, hooks: PoolHooks, budget: u64) -> Arc<Self> {
        Arc::new(Self {
            shared: Arc::new(Shared {
                gpu: gpu.clone(),
                budget,
                thumbs: Thumbs::new(gpu, hooks.clone(), budget),
                hooks,
                staging: Staging::new(gpu),
                mips: MipPipelines::default(),
                state: Mutex::default(),
            }),
        })
    }

    /// Records the copies and mips that wait, as the first work of a frame. Stops after about
    /// `max_bytes` and returns true when more is waiting. `u64::MAX` is for the first picture,
    /// 8 MiB for a frame of a flight, 32 MiB for all others.
    ///
    /// The encoder has to be submitted even when the frame itself is skipped.
    pub fn record(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        max_bytes: u64,
    ) -> bool {
        if gpu.generation != self.shared.gpu.generation {
            return false;
        }
        let thumbs_wait = self.record_thumbs(gpu, max_bytes, None);
        self.record_pictures(gpu, encoder, max_bytes) || thumbs_wait
    }

    /// The part of [`TexturePool::record`] for thumbnails. It submits its copies itself, so a grid
    /// that is laid out afterwards can draw them in the same frame. With `most` it stops after about
    /// that time too.
    pub fn record_thumbs(&self, gpu: &GpuContext, max_bytes: u64, most: Option<Duration>) -> bool {
        gpu.generation == self.shared.gpu.generation && self.shared.thumbs.record(max_bytes, most)
    }

    /// The part of [`TexturePool::record`] for all other pictures.
    pub fn record_pictures(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        max_bytes: u64,
    ) -> bool {
        if gpu.generation != self.shared.gpu.generation {
            return false;
        }
        let mut copied = 0;
        while let Some(transfer) = self.shared.next_transfer(copied, max_bytes) {
            copied += transfer.bytes();
            self.shared.record(encoder, transfer);
        }
        !self.shared.lock().transfers.is_empty()
    }

    /// Call it right after the submit of the encoder that `record` was given. It gives the staging
    /// buffers back.
    pub fn submitted(&self, gpu: &GpuContext) {
        if gpu.generation != self.shared.gpu.generation {
            return;
        }
        let buffers = std::mem::take(&mut self.shared.lock().recorded);
        self.shared.staging.give_back(buffers);
        self.shared.staging.poll();
    }

    /// Frees staging memory that has not been used for two seconds. Call it before the event
    /// loop sleeps, and again at the time it returns.
    pub fn idle(&self, now: Instant) -> Option<Instant> {
        self.shared.staging.trim(now)
    }

    /// The texture once `record` has written it completely, else `None`. A call counts as a use for
    /// the eviction order.
    ///
    /// A thumbnail comes as a copy in a texture of its own, which stays when its page is needed.
    pub fn texture(&self, key: &SurfaceKey) -> Option<PoolTexture> {
        if budget::is_thumb(key) {
            return self.shared.thumbs.single(key);
        }
        let mut state = self.shared.lock();
        state.clock += 1;
        let clock = state.clock;
        let entry = state.entries.get_mut(key)?;
        entry.last_used = clock;
        entry.ready.clone()
    }

    /// Rises when a thumbnail has become drawable, so the browser layer has to be painted again.
    pub fn thumb_revision(&self) -> u64 {
        self.shared.thumbs.revision()
    }

    /// Size in texels of a thumbnail that is there.
    pub fn thumb_size(&self, key: &SurfaceKey) -> Option<[u32; 2]> {
        self.shared.thumbs.size(key)
    }

    /// Where the thumbnails of one draw are, in the order of `keys`. For `ThumbPainter`.
    pub fn thumb_layers(
        &self,
        keys: impl Iterator<Item = Option<SurfaceKey>>,
    ) -> Vec<Option<ThumbLayer>> {
        self.shared.thumbs.layers(keys)
    }
}

impl Uploader for TexturePool {
    fn limits(&self) -> GpuLimits {
        let caps = &self.shared.gpu.caps;
        GpuLimits {
            max_side: caps.max_texture_2d,
            texture_budget: self.shared.budget(),
            shared_memory: caps.shared_memory,
        }
    }

    /// A second upload of the same key replaces the first.
    fn begin(&self, desc: &TextureDesc) -> Result<Box<dyn UploadLease>, UploadError> {
        let shared = &self.shared;
        if budget::is_thumb(&desc.key) {
            return shared.thumbs.begin(desc);
        }
        let gpu = &shared.gpu;
        let size = desc.size;
        if gpu.is_lost() {
            return Err(UploadError::NotReady);
        }
        if size.is_empty() {
            return Err(UploadError::Gpu("the picture has no pixels".into()));
        }
        if size.long_edge() > gpu.caps.max_texture_2d {
            return Err(UploadError::TooLarge);
        }
        let format = match desc.format {
            UploadFormat::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            UploadFormat::Rgba16Float | UploadFormat::Rgba16FloatHdr => {
                wgpu::TextureFormat::Rgba16Float
            }
            other => return Err(UploadError::Gpu(format!("unknown format {other:?}"))),
        };
        // Compiled here, so that the interface thread never waits for it.
        let mip_pipeline = desc.mips.then(|| shared.mips.pipeline(gpu, format));
        let mip_pipeline = mip_pipeline.transpose().map_err(UploadError::Gpu)?;
        let mips = if desc.mips {
            mips::level_count(size.width, size.height)
        } else {
            1
        };
        let bytes = texture_bytes(desc, mips);
        let revision = shared.reserve(desc, bytes)?;
        let texture = gpu.checked(|| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("pool"),
                size: wgpu::Extent3d {
                    width: size.width,
                    height: size.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                // As a render target it gets mips, and wgpu clears it without a copy.
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        });
        let texture = match texture {
            Ok(texture) => texture,
            Err(error) => {
                shared.discard(&desc.key, revision);
                return Err(UploadError::Gpu(error.to_string()));
            }
        };
        let row = desc.format.row_bytes(size.width) as u32;
        let bytes_per_row = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        Ok(Box::new(Lease {
            done: PoolTexture {
                view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
                size: [size.width, size.height],
                alpha: desc.alpha,
                to_working: desc.to_working,
                is_hdr: desc.format == UploadFormat::Rgba16FloatHdr,
                mips,
                generation: gpu.generation,
                revision,
            },
            shared: shared.clone(),
            key: desc.key,
            texture,
            mip_pipeline,
            row: row as usize,
            bytes_per_row,
            band_rows: (Staging::BUFFER_BYTES / u64::from(bytes_per_row)) as u32,
            next: 0,
            band: None,
            finished: false,
        }))
    }

    fn upload_all(&self, pictures: &[(TextureDesc, &[u8])]) -> Result<(), UploadError> {
        let (thumbs, others): (Vec<_>, Vec<_>) = pictures
            .iter()
            .partition(|(desc, _)| budget::is_thumb(&desc.key));
        let result = self.shared.thumbs.insert_all(&thumbs);
        // It takes a while and the first thumbnails do not wait for it. Tiny pictures do not fly.
        if thumbs
            .iter()
            .any(|(desc, _)| desc.key.stage != SurfaceStage::Tiny)
        {
            self.shared.thumbs.make_copier();
        }
        result?;
        let cancel = Cancel::new();
        for (desc, rows) in others {
            if !self.resident(&desc.key) {
                let mut lease = self.begin(desc)?;
                lease.write(0, rows, &cancel)?;
                lease.finish()?;
            }
        }
        Ok(())
    }

    fn resident(&self, key: &SurfaceKey) -> bool {
        if budget::is_thumb(key) {
            return self.shared.thumbs.contains(key);
        }
        self.shared.lock().entries.contains_key(key)
    }

    fn retire(&self, keys: &[SurfaceKey]) {
        for key in keys.iter().filter(|key| budget::is_thumb(key)) {
            self.shared.thumbs.retire(key);
        }
        let mut state = self.shared.lock();
        for key in keys {
            if let Some(entry) = state.entries.get_mut(key) {
                entry.class = TextureClass::Idle;
                entry.last_used = 0;
            }
        }
    }

    fn reclassify(&self, key: &SurfaceKey, class: TextureClass) {
        if let Some(entry) = self.shared.lock().entries.get_mut(key) {
            entry.class = class;
        }
    }
}

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shared")
            .field("budget", &self.budget)
            .field("textures", &self.lock().entries.len())
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes room for a texture and returns its revision.
    fn reserve(&self, desc: &TextureDesc, bytes: u64) -> Result<u64, UploadError> {
        let budget = self.budget();
        // Something large outside of the pool leaves room for the pictures all the same.
        let budget = budget.saturating_sub(self.gpu.claimed()).max(budget / 4);
        let budget = budget.saturating_sub(self.thumbs.bytes());
        let mut state = self.lock();
        let evicted = state.make_room(&desc.key, bytes, budget)?;
        state.revision += 1;
        state.clock += 1;
        let entry = Entry {
            revision: state.revision,
            bytes,
            class: desc.class,
            last_used: state.clock,
            ready: None,
        };
        let revision = entry.revision;
        state.entries.insert(desc.key, entry);
        drop(state);
        if !evicted.is_empty() {
            (self.hooks.evicted)(&evicted);
        }
        Ok(revision)
    }

    /// Forgets a texture that will not be completed, unless another upload has replaced it.
    fn discard(&self, key: &SurfaceKey, revision: u64) {
        let mut state = self.lock();
        if state.is_current(key, revision) {
            state.entries.remove(key);
        }
        let (dropped, kept) = std::mem::take(&mut state.transfers)
            .into_iter()
            .partition::<VecDeque<_>, _>(|copy| copy.revision == revision);
        state.transfers = kept;
        drop(state);
        self.staging
            .give_back(dropped.into_iter().map(|copy| copy.buffer).collect());
    }

    /// The copy of the most important texture. The first one of a frame has no limit, or a
    /// large band would never fit.
    fn next_transfer(&self, copied: u64, max_bytes: u64) -> Option<Transfer> {
        let mut state = self.lock();
        let class = |copy: &Transfer| state.entries.get(&copy.key).map(|entry| entry.class);
        // `min_by_key` returns the first of equals, which keeps the rows of a texture in order.
        let (index, copy) = state
            .transfers
            .iter()
            .enumerate()
            .min_by_key(|(_, copy)| class(copy))?;
        if copied > 0 && copied.saturating_add(copy.bytes()) > max_bytes {
            return None;
        }
        state.transfers.remove(index)
    }

    fn record(&self, encoder: &mut wgpu::CommandEncoder, copy: Transfer) {
        let current = self.lock().is_current(&copy.key, copy.revision);
        if current {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &copy.buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(copy.bytes_per_row),
                        rows_per_image: None,
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &copy.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: copy.first,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: copy.texture.width(),
                    height: copy.rows,
                    depth_or_array_layers: 1,
                },
            );
            if let (Some(_), Some(pipeline)) = (&copy.done, &copy.mip_pipeline) {
                mips::record(&self.gpu, encoder, pipeline, &copy.texture);
            }
        }
        let mut state = self.lock();
        state.recorded.push(copy.buffer);
        if let Some(done) = copy.done
            && let Some(entry) = state.entries.get_mut(&copy.key)
            && entry.revision == copy.revision
        {
            entry.ready = Some(done);
        }
    }
}

impl State {
    fn is_current(&self, key: &SurfaceKey, revision: u64) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| entry.revision == revision)
    }

    /// Evicts complete textures until `bytes` fit, later classes first and the longest unused
    /// first within a class. `key` is about to be replaced and does not count.
    fn make_room(
        &mut self,
        key: &SurfaceKey,
        bytes: u64,
        budget: u64,
    ) -> Result<Vec<SurfaceKey>, UploadError> {
        let others = || self.entries.iter().filter(|(other, _)| *other != key);
        let stays = |entry: &Entry| entry.class == TextureClass::Pinned || entry.ready.is_none();
        let fixed: u64 = others()
            .filter(|(_, e)| stays(e))
            .map(|(_, e)| e.bytes)
            .sum();
        // A single picture above the budget is still better than none.
        if fixed > 0 && fixed + bytes > budget {
            return Err(UploadError::OverBudget);
        }
        let mut used: u64 = others().map(|(_, e)| e.bytes).sum();
        let mut victims: Vec<_> = others()
            .filter(|(_, e)| !stays(e))
            .map(|(key, e)| (e.class, std::cmp::Reverse(e.last_used), *key, e.bytes))
            .collect();
        victims.sort_by_key(|&(class, age, ..)| (class, age));
        let mut evicted = Vec::new();
        while used + bytes > budget
            && let Some((_, _, victim, freed)) = victims.pop()
        {
            self.entries.remove(&victim);
            used -= freed;
            evicted.push(victim);
        }
        Ok(evicted)
    }
}

impl Transfer {
    fn bytes(&self) -> u64 {
        u64::from(self.bytes_per_row) * u64::from(self.rows)
    }
}

struct Lease {
    shared: Arc<Shared>,
    key: SurfaceKey,
    texture: wgpu::Texture,
    mip_pipeline: Option<wgpu::RenderPipeline>,
    done: PoolTexture,
    /// Bytes of a row without and with the padding of the GPU.
    row: usize,
    bytes_per_row: u32,
    /// Rows that fit into one buffer.
    band_rows: u32,
    next: u32,
    band: Option<Band>,
    finished: bool,
}

struct Band {
    // Dropped before the buffer is unmapped, or wgpu panics.
    view: wgpu::BufferViewMut,
    buffer: wgpu::Buffer,
    first: u32,
    rows: u32,
}

impl Lease {
    fn band(&mut self, cancel: &Cancel) -> Result<&mut Band, UploadError> {
        if self.band.as_ref().is_some_and(|b| b.rows == self.band_rows) {
            self.queue(false);
        }
        if self.band.is_none() {
            let buffer = self.shared.staging.take(cancel)?;
            let view = buffer
                .get_mapped_range_mut(..)
                .map_err(|e| UploadError::Gpu(e.to_string()))?;
            self.band = Some(Band {
                view,
                buffer,
                first: self.next,
                rows: 0,
            });
        }
        self.band.as_mut().ok_or(UploadError::NotReady)
    }

    /// Hands the filled buffer to the interface thread.
    fn queue(&mut self, last: bool) {
        let Some(band) = self.band.take() else { return };
        drop(band.view);
        band.buffer.unmap();
        self.shared.lock().transfers.push_back(Transfer {
            key: self.key,
            buffer: band.buffer,
            first: band.first,
            rows: band.rows,
            bytes_per_row: self.bytes_per_row,
            done: last.then(|| self.done.clone()),
            texture: self.texture.clone(),
            mip_pipeline: self.mip_pipeline.clone(),
            revision: self.done.revision,
        });
        (self.shared.hooks.wake)();
    }
}

impl UploadLease for Lease {
    fn write(&mut self, first: u32, rows: &[u8], cancel: &Cancel) -> Result<(), UploadError> {
        let count = rows.len() / self.row;
        let left = (self.done.size[1] - self.next) as usize;
        if first != self.next || !rows.len().is_multiple_of(self.row) || count > left {
            return Err(UploadError::Incomplete);
        }
        let (row, padded, band_rows) = (self.row, self.bytes_per_row as usize, self.band_rows);
        let mut rows = rows;
        while !rows.is_empty() {
            if cancel.is_cancelled() {
                return Err(UploadError::Cancelled);
            }
            let band = self.band(cancel)?;
            let fits = (band_rows - band.rows) as usize * row;
            let (now, later) = rows.split_at(fits.min(rows.len()));
            let start = band.rows as usize * padded;
            if row == padded {
                band.view
                    .slice(start..start + now.len())
                    .copy_from_slice(now);
            } else {
                for (index, line) in now.chunks_exact(row).enumerate() {
                    let at = start + index * padded;
                    band.view.slice(at..at + row).copy_from_slice(line);
                }
            }
            let written = (now.len() / row) as u32;
            band.rows += written;
            self.next += written;
            rows = later;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), UploadError> {
        if self.next != self.done.size[1] {
            return Err(UploadError::Incomplete);
        }
        if self.shared.gpu.is_lost() {
            return Err(UploadError::NotReady);
        }
        self.finished = true;
        self.queue(true);
        Ok(())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if let Some(band) = self.band.take() {
            drop(band.view);
            self.shared.staging.give_mapped(band.buffer);
        }
        self.shared.discard(&self.key, self.done.revision);
    }
}

fn texture_bytes(desc: &TextureDesc, mips: u32) -> u64 {
    (0..mips)
        .map(|level| {
            let side = |length: u32| (length >> level).max(1);
            desc.format.row_bytes(side(desc.size.width))
                * u64::from(desc.format.rows(side(desc.size.height)))
        })
        .sum()
}

/// Half of the free memory, within limits.
fn budget(free: Option<u64>) -> u64 {
    free.map_or(UNKNOWN_BUDGET, |free| {
        (free / 2).clamp(SMALLEST_BUDGET, LARGEST_BUDGET)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_is_half_of_the_free_memory_within_limits() {
        assert_eq!(budget(None), 256 * MIB);
        assert_eq!(budget(Some(600 * MIB)), 300 * MIB);
        assert_eq!(budget(Some(10 * MIB)), 128 * MIB);
        assert_eq!(budget(Some(8192 * MIB)), 512 * MIB);
    }
}
