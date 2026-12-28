//! Connects the engine, which orders and stores thumbnails, with the crates that can make a picture
//! of a film, a song or a model.

use std::path::Path;

use fm_core::{Cancel, DecodeError, MediaKind};
use fm_engine::{MediaPicture, MediaThumbs};

#[derive(Default)]
pub(crate) struct Maker {
    /// Also reads the covers of songs.
    #[cfg(feature = "video")]
    films: fm_video::Films,
    #[cfg(feature = "model3d")]
    models: models::Models,
}

impl MediaThumbs for Maker {
    fn takes(&self, kind: MediaKind) -> bool {
        let is_film = matches!(kind, MediaKind::Video | MediaKind::Audio);
        (cfg!(feature = "video") && is_film)
            || (cfg!(feature = "model3d") && kind == MediaKind::Model)
    }

    fn make(
        &self,
        file: &Path,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<MediaPicture, DecodeError> {
        match kind {
            #[cfg(feature = "video")]
            MediaKind::Video | MediaKind::Audio => self.film(file, edge, cancel),
            #[cfg(feature = "model3d")]
            MediaKind::Model => self.models.make(file, edge, cancel),
            _ => Err(DecodeError::damaged("nothing makes thumbnails of this")),
        }
    }
}

impl Maker {
    /// Models are drawn with this device from now on, or not at all.
    #[cfg(feature = "model3d")]
    pub fn set_gpu(&self, gpu: Option<fm_gpu::GpuContext>) {
        self.models.set_gpu(gpu);
    }

    #[cfg(feature = "video")]
    fn film(&self, file: &Path, edge: u32, cancel: &Cancel) -> Result<MediaPicture, DecodeError> {
        use fm_video::ExtractError;

        let still = self.films.still(file, edge, cancel);
        let still = still.map_err(|error| match error {
            ExtractError::Cancelled => DecodeError::Cancelled,
            ExtractError::TimedOut(_) => DecodeError::TimedOut,
            ExtractError::NoPicture => DecodeError::NoPicture,
            error => DecodeError::damaged(error.to_string()),
        })?;
        Ok(MediaPicture {
            pixels: still.pixels,
            orientation: still.orientation,
            full_size: still.full_size,
            duration: still.duration,
        })
    }
}

#[cfg(feature = "model3d")]
mod models {
    use std::fs;
    use std::path::Path;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
    use std::thread;
    use std::time::Duration;

    use fm_3d::{GpuModel, RenderError, Renderer, still};
    use fm_core::{Cancel, DecodeError, Orientation};
    use fm_engine::MediaPicture;
    use fm_gpu::GpuContext;

    /// Larger files keep the plate, since all of it has to be read. With little free memory it is
    /// less, down to `USUAL_BYTES`.
    const MOST_BYTES: u64 = 1 << 30;
    const USUAL_BYTES: u64 = 200 << 20;
    /// Of the free memory: the file, the model in main memory and its copy for the GPU.
    const PART: u64 = 4;
    const MOST_TRIANGLES: usize = 20_000_000;
    /// Between two looks at `Cancel`.
    const TICK: Duration = Duration::from_millis(10);

    #[derive(Default)]
    pub(super) struct Models {
        gpu: Mutex<Option<Gpu>>,
        /// Held while a model is read and drawn, so that there is never more than one in memory.
        turn: Mutex<()>,
    }

    struct Gpu {
        context: GpuContext,
        /// Made for the first model.
        renderer: Option<Arc<Renderer>>,
    }

    impl Models {
        pub fn set_gpu(&self, context: Option<GpuContext>) {
            *self.gpu() = context.map(|context| Gpu {
                context,
                renderer: None,
            });
        }

        fn gpu(&self) -> MutexGuard<'_, Option<Gpu>> {
            self.gpu.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn known(&self) -> Option<(GpuContext, Option<Arc<Renderer>>)> {
            let gpu = self.gpu();
            let gpu = gpu.as_ref()?;
            Some((gpu.context.clone(), gpu.renderer.clone()))
        }

        fn turn(&self, cancel: &Cancel) -> Result<MutexGuard<'_, ()>, DecodeError> {
            loop {
                if cancel.is_cancelled() {
                    return Err(DecodeError::Cancelled);
                }
                match self.turn.try_lock() {
                    Ok(turn) => return Ok(turn),
                    Err(TryLockError::Poisoned(turn)) => return Ok(turn.into_inner()),
                    Err(TryLockError::WouldBlock) => thread::sleep(TICK),
                }
            }
        }

        pub fn make(
            &self,
            file: &Path,
            edge: u32,
            cancel: &Cancel,
        ) -> Result<MediaPicture, DecodeError> {
            let needed = fs::metadata(file)?.len();
            let free = fm_platform::memory_status().map(|memory| memory.available);
            let allowed = most_bytes(free);
            if needed > allowed {
                return Err(DecodeError::TooLarge { needed, allowed });
            }
            let _turn = self.turn(cancel)?;
            let scene = fm_model::open(file, cancel)?;
            if scene.triangles() > MOST_TRIANGLES {
                return Err(DecodeError::TooLarge {
                    needed: scene.triangles() as u64,
                    allowed: MOST_TRIANGLES as u64,
                });
            }
            let (gpu, renderer) = self.known().ok_or_else(|| DecodeError::damaged("no GPU"))?;
            let renderer = match renderer {
                Some(renderer) => renderer,
                None => {
                    let renderer = Arc::new(Renderer::new(&gpu).map_err(refused)?);
                    if let Some(known) = self.gpu().as_mut()
                        && known.context.generation == gpu.generation
                    {
                        known.renderer = Some(Arc::clone(&renderer));
                    }
                    renderer
                }
            };
            let model = GpuModel::new(&gpu, &renderer, &scene, cancel).map_err(refused)?;
            let pixels = still(&gpu, &Arc::new(model), &scene, edge).map_err(refused)?;
            let pixels = pixels.ok_or_else(|| DecodeError::damaged("nothing to see"))?;
            Ok(MediaPicture {
                full_size: pixels.size(),
                pixels,
                orientation: Orientation::default(),
                duration: None,
            })
        }
    }

    fn most_bytes(free: Option<u64>) -> u64 {
        free.map_or(USUAL_BYTES, |free| {
            (free / PART).clamp(USUAL_BYTES, MOST_BYTES)
        })
    }

    fn refused(error: RenderError) -> DecodeError {
        match error {
            RenderError::Cancelled => DecodeError::Cancelled,
            RenderError::TooLarge { needed, allowed } => DecodeError::TooLarge { needed, allowed },
            error => DecodeError::damaged(error.to_string()),
        }
    }

    #[cfg(test)]
    mod tests {
        use fm_testkit::corpus_path;

        use super::*;

        #[test]
        fn large_models_need_free_memory() {
            assert_eq!(most_bytes(None), 200 << 20);
            assert_eq!(most_bytes(Some(0)), 200 << 20);
            assert_eq!(most_bytes(Some(2 << 30)), 512 << 20);
            assert_eq!(most_bytes(Some(64 << 30)), 1 << 30);
        }

        #[test]
        fn a_model_is_drawn_in_the_middle() {
            let Some(gpu) = fm_gpu_test::headless() else {
                return;
            };
            let (models, cancel) = (Models::default(), Cancel::new());
            let file = corpus_path("models/spheres.glb");
            assert!(models.make(&file, 128, &cancel).is_err(), "without a GPU");
            models.set_gpu(Some(gpu));
            let picture = models.make(&file, 128, &cancel).unwrap().pixels;
            let (pixels, _) = picture.bytes().as_chunks::<4>();
            assert_eq!(pixels.len(), 128 * 128);
            assert_eq!(pixels[0][3], 0, "the background is empty");
            let solid: Vec<_> = pixels.iter().filter(|pixel| pixel[3] == 255).collect();
            assert!(solid.len() > 128 * 128 / 20, "{} pixels", solid.len());
            assert!(solid.iter().any(|pixel| *pixel != solid[0]), "it is flat");
            cancel.cancel();
            let stopped = models.make(&file, 128, &cancel);
            assert!(matches!(stopped, Err(DecodeError::Cancelled)));
        }
    }
}
