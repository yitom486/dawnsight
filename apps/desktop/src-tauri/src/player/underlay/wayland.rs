//! Linux Wayland native underlay subsurface (`wl_subsurface::place_below`).
//!
//! Creates a desynchronized child `wl_surface` positioned strictly *beneath*
//! GTK3/WebKitGTK's transparent `wl_surface`, with an empty input region so
//! every mouse/touch/wheel event flows directly to React on top.

use std::ffi::c_void;
use std::ptr::NonNull;

use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use wayland_backend::sys::client::{Backend, ObjectId};
use wayland_client::protocol::{
    wl_compositor::WlCompositor, wl_region::WlRegion, wl_registry::WlRegistry,
    wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use super::presenter::{SurfaceBounds, SurfaceHook};
use crate::player::error::{PlayerError, PlayerErrorCode};

#[derive(Default)]
struct RegistryGlobals {
    compositor: Option<WlCompositor>,
    subcompositor: Option<WlSubcompositor>,
}

impl Dispatch<WlRegistry, ()> for RegistryGlobals {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wayland_client::protocol::wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor =
                        Some(registry.bind::<WlCompositor, _, _>(name, version.min(4), qh, ()));
                }
                "wl_subcompositor" => {
                    state.subcompositor =
                        Some(registry.bind::<WlSubcompositor, _, _>(name, version.min(1), qh, ()));
                }
                _ => {}
            }
        }
    }
}

macro_rules! ignore_dispatch {
    ($($ty:ty),*) => {
        $(
            impl Dispatch<$ty, ()> for RegistryGlobals {
                fn event(
                    _: &mut Self,
                    _: &$ty,
                    _: <$ty as Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {}
            }
        )*
    };
}

ignore_dispatch!(
    WlCompositor,
    WlSubcompositor,
    WlSurface,
    WlSubsurface,
    WlRegion
);

pub(super) struct WaylandUnderlayHook {
    conn: Connection,
    video_surface: WlSurface,
    subsurface: WlSubsurface,
    parent_surface: WlSurface,
}

impl WaylandUnderlayHook {
    pub(super) fn create(
        display_ptr: *mut c_void,
        parent_surface_ptr: *mut c_void,
    ) -> Result<(Self, RawDisplayHandle, RawWindowHandle), PlayerError> {
        if display_ptr.is_null() || parent_surface_ptr.is_null() {
            return Err(native_error("Wayland 显示或窗口句柄为空"));
        }

        // SAFETY: `display_ptr` is GTK's live `wl_display`; `from_foreign_display`
        // creates its own `wl_event_queue` and never closes GTK's display.
        let backend = unsafe { Backend::from_foreign_display(display_ptr.cast()) };
        let conn = Connection::from_backend(backend);
        let mut queue = conn.new_event_queue::<RegistryGlobals>();
        let qh = queue.handle();
        let mut globals = RegistryGlobals::default();

        let _registry = conn.display().get_registry(&qh, ());
        queue
            .roundtrip(&mut globals)
            .map_err(|err| native_error(&format!("wayland registry roundtrip: {err}")))?;

        let compositor = globals
            .compositor
            .ok_or_else(|| native_error("compositor global missing"))?;
        let subcompositor = globals
            .subcompositor
            .ok_or_else(|| native_error("wl_subcompositor global missing"))?;

        // SAFETY: `parent_surface_ptr` is GTK's live `wl_surface` proxy.
        let parent_id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), parent_surface_ptr.cast()) }
                .map_err(|err| native_error(&format!("parent wl_surface id: {err}")))?;
        let parent_surface = WlSurface::from_id(&conn, parent_id)
            .map_err(|err| native_error(&format!("wrap parent wl_surface: {err}")))?;

        let video_surface = compositor.create_surface(&qh, ());
        // Empty input region -> all pointer & scroll input hits transparent React WebView above.
        let empty_region = compositor.create_region(&qh, ());
        video_surface.set_input_region(Some(&empty_region));
        empty_region.destroy();

        let subsurface = subcompositor.get_subsurface(&video_surface, &parent_surface, &qh, ());
        // Place strictly BELOW GTK/WebKitGTK's transparent window surface.
        subsurface.place_below(&parent_surface);
        // Desynchronized commits let the GPU presenter push 60/120fps frames independently.
        subsurface.set_desync();
        video_surface.commit();
        let _ = conn.flush();

        let video_ptr = NonNull::new(video_surface.id().as_ptr().cast::<c_void>())
            .ok_or_else(|| native_error("video wl_surface ptr null"))?;
        let display_nn =
            NonNull::new(display_ptr).ok_or_else(|| native_error("wl_display ptr null"))?;

        let raw_display = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display_nn));
        let raw_window = RawWindowHandle::Wayland(WaylandWindowHandle::new(video_ptr));

        tracing::info!("wayland underlay wl_subsurface (place_below + desync) created");
        Ok((
            Self {
                conn,
                video_surface,
                subsurface,
                parent_surface,
            },
            raw_display,
            raw_window,
        ))
    }
}

impl SurfaceHook for WaylandUnderlayHook {
    fn on_bounds(&mut self, bounds: SurfaceBounds) {
        self.subsurface.place_below(&self.parent_surface);
        self.subsurface.set_position(bounds.x, bounds.y);
        let scale = bounds.scale.round().max(1.0) as i32;
        self.video_surface.set_buffer_scale(scale);
        self.video_surface.commit();
        let _ = self.conn.flush();
    }

    fn on_hide(&mut self) {
        self.video_surface.attach(None, 0, 0);
        self.video_surface.commit();
        let _ = self.conn.flush();
    }
}

impl Drop for WaylandUnderlayHook {
    fn drop(&mut self) {
        self.subsurface.destroy();
        self.video_surface.destroy();
        let _ = self.conn.flush();
    }
}

fn native_error(details: &str) -> PlayerError {
    PlayerError::new(
        PlayerErrorCode::NativeWindowError,
        "无法创建 Wayland 原生视频底层表面",
        Some(details.to_string()),
    )
}
