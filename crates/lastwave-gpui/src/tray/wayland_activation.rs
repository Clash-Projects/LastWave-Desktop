//! Present the GPUI surface using the token supplied by the desktop tray host.
//! GPUI 0.2's activate_window requests a fresh token using its last mouse serial,
//! which does not represent a click in the desktop's tray and can be rejected.

use gpui::Window;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::{
    backend::{Backend, ObjectId},
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry, wl_surface},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1;

struct Activation;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Activation {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(Activation: ignore xdg_activation_v1::XdgActivationV1);

pub(super) fn activate(window: &Window, token: &str) -> Result<(), String> {
    let display = HasDisplayHandle::display_handle(window).map_err(|e| e.to_string())?;
    let surface = HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) =
        (display.as_raw(), surface.as_raw())
    else {
        return Err("window does not use Wayland".into());
    };

    // SAFETY: GPUI owns both pointers. This function runs on its UI thread with
    // a borrowed live Window. All borrowed proxies and the foreign backend are
    // dropped before returning; the backend does not disconnect GPUI's display.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let (globals, queue) =
        registry_queue_init::<Activation>(&connection).map_err(|e| e.to_string())?;
    let activation: xdg_activation_v1::XdgActivationV1 = globals
        .bind(&queue.handle(), 1..=1, ())
        .map_err(|e| e.to_string())?;
    // SAFETY: the raw handle above identifies this window's live wl_surface.
    let id = unsafe {
        ObjectId::from_ptr(
            wl_surface::WlSurface::interface(),
            surface.surface.as_ptr().cast(),
        )
    }
    .map_err(|e| e.to_string())?;
    let surface = wl_surface::WlSurface::from_id(&connection, id).map_err(|e| e.to_string())?;
    activation.activate(token.to_owned(), &surface);
    activation.destroy();
    connection.flush().map_err(|e| e.to_string())
}
