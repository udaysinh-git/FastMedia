use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};

use crate::handle::{Error, Handle, check};
use crate::sys::*;

type Callback = Box<dyn Fn() + Send + Sync>;

/// Draws the frames of a player into main memory.
///
/// `render.h` forbids other calls into libmpv on the thread that uses this, and nothing may wait
/// for that thread while mpv works on a command.
pub struct RenderContext {
    ctx: NonNull<mpv_render_context>,
    /// Keeps the player alive, which has to end after the context.
    handle: Handle,
    /// Called by mpv until the context is freed.
    _callback: Box<Callback>,
}

// SAFETY: the functions may be called from any thread, one at a time. `&mut self` sees to that.
unsafe impl Send for RenderContext {}

impl RenderContext {
    /// Before the first file is loaded, or that file has no video. `on_update` is called on a
    /// thread of mpv when [`RenderContext::update`] has something to say. It must not call mpv and
    /// must not panic.
    pub fn software(
        handle: &Handle,
        on_update: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let functions = handle.functions();
        let mut ctx = ptr::null_mut();
        let mut params = [
            param(MPV_RENDER_PARAM_API_TYPE, c"sw".as_ptr()),
            param(MPV_RENDER_PARAM_INVALID, ptr::null::<c_void>()),
        ];
        // SAFETY: the parameters have the types of the header and end with the invalid one.
        check(unsafe {
            (functions.mpv_render_context_create)(&raw mut ctx, handle.ctx(), params.as_mut_ptr())
        })?;
        let ctx = NonNull::new(ctx).ok_or(Error(MPV_ERROR_INVALID_PARAMETER))?;
        let callback: Box<Callback> = Box::new(Box::new(on_update));
        let data: *const Callback = &raw const *callback;
        // SAFETY: the box does not move and lives until the context is freed.
        unsafe {
            (functions.mpv_render_context_set_update_callback)(
                ctx.as_ptr(),
                Some(updated),
                data.cast_mut().cast(),
            );
        }
        Ok(Self {
            ctx,
            handle: handle.clone(),
            _callback: callback,
        })
    }

    /// Whether a new frame waits to be drawn. To be asked after each call of `on_update`.
    pub fn update(&mut self) -> bool {
        // SAFETY: the context is valid.
        let flags =
            unsafe { (self.handle.functions().mpv_render_context_update)(self.ctx.as_ptr()) };
        flags & MPV_RENDER_UPDATE_FRAME != 0
    }

    /// Takes the next frame without drawing it, so that mpv does not wait for us.
    pub fn skip(&mut self) -> Result<(), Error> {
        let (skip, block): (c_int, c_int) = (1, 0);
        // SAFETY: the values outlive the call.
        unsafe {
            self.render(&mut [
                param(MPV_RENDER_PARAM_SKIP_RENDERING, &raw const skip),
                param(MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, &raw const block),
                param(MPV_RENDER_PARAM_INVALID, ptr::null::<c_void>()),
            ])
        }
    }

    /// Draws the newest frame, scaled to `size`, as red, green, blue and an unused byte. Returns
    /// as soon as it is drawn and does not wait for its time. `stride` counts bytes.
    ///
    /// Fast when the start of `pixels` and `stride` are multiples of 64.
    pub fn draw(&mut self, size: [u32; 2], stride: usize, pixels: &mut [u8]) -> Result<(), Error> {
        let invalid = Error(MPV_ERROR_INVALID_PARAMETER);
        let [width, height] = size;
        let needed = stride.checked_mul(height as usize).ok_or(invalid)?;
        let row = (width as usize).checked_mul(4).ok_or(invalid)?;
        if size.contains(&0) || row > stride || !stride.is_multiple_of(4) || needed > pixels.len() {
            return Err(invalid);
        }
        let side = |side: u32| c_int::try_from(side).map_err(|_| invalid);
        let (size, block): ([c_int; 2], c_int) = ([side(width)?, side(height)?], 0);
        // SAFETY: the types are those of the header, the values outlive the call, and `pixels` has
        // room for all rows.
        unsafe {
            self.render(&mut [
                param(MPV_RENDER_PARAM_SW_SIZE, &raw const size),
                param(MPV_RENDER_PARAM_SW_FORMAT, c"rgb0".as_ptr()),
                param(MPV_RENDER_PARAM_SW_STRIDE, &raw const stride),
                param(MPV_RENDER_PARAM_SW_POINTER, pixels.as_mut_ptr()),
                param(MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, &raw const block),
                param(MPV_RENDER_PARAM_INVALID, ptr::null::<c_void>()),
            ])
        }
    }

    /// # Safety
    /// The parameters are complete, have the types of `render.h` and end with the invalid one.
    unsafe fn render(&mut self, params: &mut [mpv_render_param]) -> Result<(), Error> {
        let render = self.handle.functions().mpv_render_context_render;
        // SAFETY: the context is valid, the rest is up to the caller.
        check(unsafe { render(self.ctx.as_ptr(), params.as_mut_ptr()) })
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        // SAFETY: the context is valid and not used again. The callback lives a little longer.
        unsafe { (self.handle.functions().mpv_render_context_free)(self.ctx.as_ptr()) }
    }
}

fn param<T>(kind: c_int, data: *const T) -> mpv_render_param {
    mpv_render_param {
        kind,
        data: data.cast_mut().cast(),
    }
}

unsafe extern "C" fn updated(data: *mut c_void) {
    // SAFETY: `data` is the callback of the context, which is freed after the context.
    let callback = unsafe { &*data.cast::<Callback>() };
    callback();
}
