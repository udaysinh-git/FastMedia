//! The headless uploader: an `fm_core::Uploader` that writes into plain memory.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fm_core::{
    Cancel, GpuLimits, SurfaceKey, TextureClass, TextureDesc, UploadError, UploadLease, Uploader,
};

type EvictedHook = Arc<dyn Fn(&[SurfaceKey]) + Send + Sync>;

/// A texture that was uploaded completely.
#[derive(Clone, Debug)]
pub struct HeadlessTexture {
    /// The class follows `retire` and `reclassify`.
    pub desc: TextureDesc,
    /// All rows without padding.
    pub rows: Arc<[u8]>,
}

/// Follows the contract of [`Uploader`] with a budget in bytes. Clones mean the same uploader.
#[derive(Clone)]
pub struct HeadlessUploader {
    limits: GpuLimits,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// The one that was used longest ago first.
    textures: Vec<HeadlessTexture>,
    started: Vec<SurfaceKey>,
    lost: bool,
    evicted: Option<EvictedHook>,
}

impl HeadlessUploader {
    pub fn new(max_side: u32, texture_budget: u64) -> Self {
        Self {
            limits: GpuLimits {
                max_side,
                texture_budget,
                shared_memory: false,
            },
            state: Arc::default(),
        }
    }

    /// `hook` gets the keys of textures that had to go, like `Engine::texture_evicted`.
    pub fn on_evicted(&self, hook: impl Fn(&[SurfaceKey]) + Send + Sync + 'static) {
        self.lock().evicted = Some(Arc::new(hook));
    }

    /// From now on `begin` answers `NotReady`.
    pub fn lose(&self) {
        let mut state = self.lock();
        state.lost = true;
        state.textures.clear();
    }

    pub fn texture(&self, key: &SurfaceKey) -> Option<HeadlessTexture> {
        let state = self.lock();
        state
            .textures
            .iter()
            .find(|texture| texture.desc.key == *key)
            .cloned()
    }

    /// Every key that `begin` has accepted, in order and with repeats.
    pub fn started(&self) -> Vec<SurfaceKey> {
        self.lock().started.clone()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The hook runs after the lock is released, since it may call back.
    fn evict(&self, keep: impl Fn(&HeadlessTexture) -> bool) {
        let mut state = self.lock();
        let (kept, gone) = std::mem::take(&mut state.textures)
            .into_iter()
            .partition(keep);
        state.textures = kept;
        let hook = state.evicted.clone();
        drop(state);
        let gone: Vec<SurfaceKey> = Vec::from_iter(gone.iter().map(|t| t.desc.key));
        if let (Some(hook), false) = (hook, gone.is_empty()) {
            hook(&gone);
        }
    }

    /// Drops one texture as if the memory was needed elsewhere.
    pub fn drop_texture(&self, key: &SurfaceKey) {
        self.evict(|texture| texture.desc.key != *key);
    }
}

fn bytes(desc: &TextureDesc) -> u64 {
    desc.format.row_bytes(desc.size.width) * u64::from(desc.format.rows(desc.size.height))
}

impl Uploader for HeadlessUploader {
    fn limits(&self) -> GpuLimits {
        self.limits
    }

    fn begin(&self, desc: &TextureDesc) -> Result<Box<dyn UploadLease>, UploadError> {
        if desc.size.long_edge() > self.limits.max_side {
            return Err(UploadError::TooLarge);
        }
        let mut gone = Vec::new();
        {
            let mut state = self.lock();
            if state.lost {
                return Err(UploadError::NotReady);
            }
            let mut order: Vec<&HeadlessTexture> = state.textures.iter().collect();
            // The sort is stable, so equal classes stay in the order of their use.
            order.sort_by_key(|texture| std::cmp::Reverse(texture.desc.class));
            let mut used = order.iter().map(|t| bytes(&t.desc)).sum::<u64>() + bytes(desc);
            for texture in order {
                if used <= self.limits.texture_budget {
                    break;
                }
                if texture.desc.class != TextureClass::Pinned {
                    used -= bytes(&texture.desc);
                    gone.push(texture.desc.key);
                }
            }
            if used > self.limits.texture_budget {
                return Err(UploadError::OverBudget);
            }
            state.started.push(desc.key);
        }
        self.evict(|texture| !gone.contains(&texture.desc.key));
        Ok(Box::new(Lease {
            uploader: self.clone(),
            desc: desc.clone(),
            rows: Vec::new(),
        }))
    }

    fn resident(&self, key: &SurfaceKey) -> bool {
        self.texture(key).is_some()
    }

    fn retire(&self, keys: &[SurfaceKey]) {
        for key in keys {
            self.reclassify(key, TextureClass::Idle);
        }
    }

    fn reclassify(&self, key: &SurfaceKey, class: TextureClass) {
        for texture in &mut self.lock().textures {
            if texture.desc.key == *key {
                texture.desc.class = class;
            }
        }
    }
}

struct Lease {
    uploader: HeadlessUploader,
    desc: TextureDesc,
    rows: Vec<u8>,
}

impl UploadLease for Lease {
    /// # Panics
    /// When rows are not whole, leave a gap or do not fit into the texture.
    fn write(&mut self, first: u32, rows: &[u8], cancel: &Cancel) -> Result<(), UploadError> {
        if cancel.is_cancelled() {
            return Err(UploadError::Cancelled);
        }
        let row = self.desc.format.row_bytes(self.desc.size.width) as usize;
        assert!(rows.len().is_multiple_of(row), "not whole rows");
        assert_eq!(
            self.rows.len(),
            first as usize * row,
            "rows are out of order"
        );
        self.rows.extend_from_slice(rows);
        assert!(self.rows.len() as u64 <= bytes(&self.desc), "too many rows");
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), UploadError> {
        if self.rows.len() as u64 != bytes(&self.desc) {
            return Err(UploadError::Incomplete);
        }
        let mut state = self.uploader.lock();
        if state.lost {
            return Err(UploadError::NotReady);
        }
        state.textures.retain(|t| t.desc.key != self.desc.key);
        state.textures.push(HeadlessTexture {
            desc: self.desc,
            rows: self.rows.into(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Size, SourceKey, SurfaceStage, TextureAlpha, UploadFormat};

    use super::*;

    /// 2 x 2 pixels, 16 bytes.
    fn desc(n: u8, class: TextureClass) -> TextureDesc {
        TextureDesc {
            key: SurfaceKey {
                source: SourceKey([n; 16]),
                page: 0,
                stage: SurfaceStage::Full,
            },
            size: Size::new(2, 2),
            format: UploadFormat::Rgba8Srgb,
            alpha: TextureAlpha::Opaque,
            to_working: [[0.0; 3]; 3],
            mips: false,
            class,
        }
    }

    fn upload(to: &HeadlessUploader, desc: &TextureDesc) -> Result<(), UploadError> {
        let mut lease = to.begin(desc)?;
        lease.write(0, &[1; 8], &Cancel::new())?;
        lease.write(1, &[2; 8], &Cancel::new())?;
        lease.finish()
    }

    #[test]
    fn rows_arrive_in_order() {
        let gpu = HeadlessUploader::new(8, 100);
        let desc = desc(1, TextureClass::Pinned);
        let mut lease = gpu.begin(&desc).unwrap();
        lease.write(0, &[1; 8], &Cancel::new()).unwrap();
        assert!(!gpu.resident(&desc.key));
        assert_eq!(lease.finish(), Err(UploadError::Incomplete));
        upload(&gpu, &desc).unwrap();
        let rows = gpu.texture(&desc.key).unwrap().rows;
        assert_eq!(&rows[..], [[1; 8], [2; 8]].concat());
    }

    #[test]
    fn the_budget_spares_pinned_textures() {
        let gpu = HeadlessUploader::new(8, 32);
        let gone = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&gone);
        gpu.on_evicted(move |keys| seen.lock().unwrap().extend_from_slice(keys));
        let [a, b, c] = [1, 2, 3].map(|n| desc(n, TextureClass::Neighbour));
        upload(&gpu, &a).unwrap();
        upload(&gpu, &b).unwrap();
        gpu.reclassify(&a.key, TextureClass::Pinned);
        upload(&gpu, &c).unwrap();
        assert_eq!(*gone.lock().unwrap(), [b.key]);
        gpu.reclassify(&c.key, TextureClass::Pinned);
        assert_eq!(upload(&gpu, &b), Err(UploadError::OverBudget));
        gpu.lose();
        assert_eq!(upload(&gpu, &b), Err(UploadError::NotReady));
    }
}
