//! Focus for a window that exists already. winit uses a token only for new windows.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use winit::window::Window;

struct Globals;

impl Dispatch<WlRegistry, GlobalListContents> for Globals {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Globals: XdgActivationV1);

/// Asks the compositor to focus the window. False when it cannot be asked.
pub fn activate(window: &Window, token: &str) -> bool {
    let (Ok(display), Ok(surface)) = (window.display_handle(), window.window_handle()) else {
        return false;
    };
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) =
        (display.as_raw(), surface.as_raw())
    else {
        return false;
    };
    // SAFETY: the display belongs to the event loop, which outlives this call. A guest does not
    // close it.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    // SAFETY: the surface belongs to `window`, which outlives this call.
    let surface =
        unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let Ok(surface) = surface.map(|id| WlSurface::from_id(&connection, id)) else {
        return false;
    };
    let (Ok(surface), Ok((globals, queue))) =
        (surface, registry_queue_init::<Globals>(&connection))
    else {
        return false;
    };
    let Ok(activation) = globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ()) else {
        return false;
    };
    activation.activate(token.to_owned(), &surface);
    activation.destroy();
    connection.flush().is_ok()
}
