use std::io::Read;
use std::sync::Arc;

use fm_3d::RenderError;
use fm_core::{Cancel, DecodeError};
use fm_gpu::GpuContext;
use fm_model::splat::{Head, Part, Sink, stream};

use crate::gpu::{Pace, Splats, Wake};
use crate::renderer::Renderer;

/// Reads a file of splats and copies it to the GPU. `ready` gets the splats with the first of them,
/// the rest comes in while they are drawn. An error after that is noted in
/// [`Progress`](crate::Progress). Takes as long as the file is large.
///
/// `length` is that of the file, whose first bytes `source` still has.
#[expect(clippy::too_many_arguments, reason = "all of them come from different places")]
pub fn load(
    gpu: &GpuContext,
    renderer: &Arc<Renderer>,
    name: &str,
    source: &mut dyn Read,
    length: Option<u64>,
    wake: Option<Wake>,
    cancel: &Cancel,
    ready: impl FnOnce(Arc<Splats>),
) -> Result<(), DecodeError> {
    let mut loader = Loader {
        gpu,
        renderer,
        wake,
        cancel,
        ready: Some(ready),
        splats: None,
        pace: Pace::default(),
    };
    let went = stream(name, source, length, &mut loader, cancel);
    let is_shown = loader.ready.is_none();
    let is_damaged = match went {
        Ok(is_whole) => !is_whole,
        // With something on screen a message would take it away.
        Err(error) if is_shown && !cancel.is_cancelled() => {
            tracing::warn!(%error, "a file of splats ends early");
            true
        }
        Err(error) => return Err(error),
    };
    let nothing = || DecodeError::damaged("the file holds no splats");
    let splats = loader.splats.filter(|_| is_shown).ok_or_else(nothing)?;
    splats.finish(is_damaged);
    if let Some(wake) = &loader.wake {
        wake();
    }
    Ok(())
}

pub(crate) fn refused(error: RenderError) -> DecodeError {
    match error {
        RenderError::Cancelled => DecodeError::Cancelled,
        RenderError::TooLarge { needed, allowed } => DecodeError::TooLarge { needed, allowed },
        error => DecodeError::Gpu(Box::new(error)),
    }
}

struct Loader<'a, F> {
    gpu: &'a GpuContext,
    renderer: &'a Arc<Renderer>,
    wake: Option<Wake>,
    cancel: &'a Cancel,
    ready: Option<F>,
    splats: Option<Arc<Splats>>,
    pace: Pace,
}

impl<F: FnOnce(Arc<Splats>)> Sink for Loader<'_, F> {
    fn begin(&mut self, head: &Head) -> Result<u8, DecodeError> {
        let splats = Splats::new(self.gpu, self.renderer, head, self.wake.clone());
        let splats = splats.map_err(refused)?;
        if splats.degree < head.degree {
            tracing::info!(kept = splats.degree, of = head.degree, "bands were left out");
        }
        let degree = splats.degree;
        self.splats = Some(Arc::new(splats));
        Ok(degree)
    }

    fn add(&mut self, part: Part) -> Result<(), DecodeError> {
        let Some(splats) = &self.splats else {
            return Err(DecodeError::Crashed);
        };
        splats.add(self.gpu, &part);
        self.pace.added(self.gpu, self.cancel).map_err(refused)?;
        if let Some(ready) = self.ready.take() {
            ready(Arc::clone(splats));
        } else if part.base.is_empty()
            && let Some(wake) = &self.wake
        {
            // The order stays, but the colours change.
            wake();
        }
        Ok(())
    }
}
