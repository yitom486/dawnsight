//! Native GPU underlay video surface for `alhazen-core`.
//!
//! Places a `wgpu` rendering surface *beneath* the transparent Tauri WebView so
//! React components (subtitles, glass HUD, dialogs, AI overlays) composite
//! directly over live hardware-decoded video:
//! - Linux Wayland: `wl_subsurface::place_below` + empty input region + `wgpu` Vulkan/GLES
//! - Linux X11 (fallback): child X11 window + `wgpu` (`is_true_underlay = false`)
//! - macOS: `NSView` added via `NSWindowBelow` beneath `WKWebView` + `wgpu` Metal
//! - Windows: child HWND beneath/hosted for `wgpu` DX12 (DirectComposition upgrade in M3)

mod presenter;
#[cfg(target_os = "linux")]
mod wayland;

use std::sync::Mutex;

use dawnsight_player::AlhazenFrameSource;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use tauri::WebviewWindow;

#[cfg(target_os = "macos")]
use self::presenter::SurfaceHook;
use self::presenter::{GpuPresenter, NoopHook, SurfaceBounds};
use crate::player::error::{PlayerError, PlayerErrorCode};

pub struct UnderlaySurface {
    presenter: Mutex<Option<GpuPresenter>>,
    true_underlay: bool,
    #[cfg(target_os = "linux")]
    x11_fallback: Option<crate::player::mpv::window::VideoSurface>,
}

impl UnderlaySurface {
    pub fn create(
        window: &WebviewWindow,
        frame_source: AlhazenFrameSource,
    ) -> Result<Self, PlayerError> {
        let win_handle = window
            .window_handle()
            .map_err(|err| native_err("无法获取窗口句柄", err.to_string()))?;
        let disp_handle = window
            .display_handle()
            .map_err(|err| native_err("无法获取显示句柄", err.to_string()))?;

        match (disp_handle.as_raw(), win_handle.as_raw()) {
            #[cfg(target_os = "linux")]
            (RawDisplayHandle::Wayland(wd), RawWindowHandle::Wayland(ww)) => {
                let (hook, raw_display, raw_window) =
                    wayland::WaylandUnderlayHook::create(wd.display.as_ptr(), ww.surface.as_ptr())?;
                let presenter =
                    GpuPresenter::spawn(raw_display, raw_window, frame_source, Box::new(hook))?;
                Ok(Self {
                    presenter: Mutex::new(Some(presenter)),
                    true_underlay: true,
                    x11_fallback: None,
                })
            }
            #[cfg(target_os = "linux")]
            (RawDisplayHandle::Xlib(xd), RawWindowHandle::Xlib(_)) => {
                let parent = crate::player::mpv::window::parent_handle_from_webview(window)?;
                let child = crate::player::mpv::window::VideoSurface::create(parent)?;
                let xid = child.wid_i64() as std::os::raw::c_ulong;
                let raw_window =
                    RawWindowHandle::Xlib(raw_window_handle::XlibWindowHandle::new(xid));
                let presenter = GpuPresenter::spawn(
                    RawDisplayHandle::Xlib(xd),
                    raw_window,
                    frame_source,
                    Box::new(NoopHook),
                )?;
                tracing::info!("linux X11 fallback wgpu surface created (underlay=false)");
                Ok(Self {
                    presenter: Mutex::new(Some(presenter)),
                    true_underlay: false,
                    x11_fallback: Some(child),
                })
            }
            #[cfg(target_os = "macos")]
            (RawDisplayHandle::AppKit(ad), RawWindowHandle::AppKit(aw)) => {
                let (hook, raw_window) = create_macos_underlay(aw.ns_view.as_ptr())?;
                let presenter = GpuPresenter::spawn(
                    RawDisplayHandle::AppKit(ad),
                    raw_window,
                    frame_source,
                    hook,
                )?;
                Ok(Self {
                    presenter: Mutex::new(Some(presenter)),
                    true_underlay: true,
                })
            }
            #[cfg(windows)]
            (RawDisplayHandle::Windows(wd), RawWindowHandle::Win32(ww)) => {
                let presenter = GpuPresenter::spawn(
                    RawDisplayHandle::Windows(wd),
                    RawWindowHandle::Win32(ww),
                    frame_source,
                    Box::new(NoopHook),
                )?;
                Ok(Self {
                    presenter: Mutex::new(Some(presenter)),
                    true_underlay: true,
                })
            }
            (other_d, other_w) => Err(native_err(
                "当前平台暂不支持原生 GPU 视频表面",
                format!("display={other_d:?}, window={other_w:?}"),
            )),
        }
    }

    /// True when React overlays composite directly above live video pixels.
    pub fn is_true_underlay(&self) -> bool {
        self.true_underlay
    }

    pub fn set_bounds(
        &self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        scale: f64,
    ) -> Result<(), PlayerError> {
        let log_x = x.round() as i32;
        let log_y = y.round() as i32;
        let log_w = width.round().max(0.0) as u32;
        let log_h = height.round().max(0.0) as u32;

        #[cfg(target_os = "linux")]
        if let Some(child) = self.x11_fallback.as_ref() {
            let to_px = |v: f64| (v * scale).round() as i32;
            child.set_bounds(to_px(x), to_px(y), to_px(width), to_px(height))?;
        }

        if let Ok(guard) = self.presenter.lock() {
            if let Some(presenter) = guard.as_ref() {
                presenter.set_bounds(SurfaceBounds {
                    x: log_x,
                    y: log_y,
                    width: log_w,
                    height: log_h,
                    scale,
                });
            }
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.presenter.lock() {
            if let Some(mut presenter) = guard.take() {
                presenter.shutdown();
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn create_macos_underlay(
    parent_ns_view: *mut std::ffi::c_void,
) -> Result<(Box<dyn SurfaceHook>, RawWindowHandle), PlayerError> {
    use cocoa::appkit::NSView;
    use cocoa::base::{id, nil, NO, YES};
    use cocoa::foundation::{NSPoint, NSRect, NSSize};
    use objc::{class, msg_send, sel, sel_impl};
    use raw_window_handle::AppKitWindowHandle;
    use std::ptr::NonNull;

    struct MacOsHook {
        view: isize,
    }
    unsafe impl Send for MacOsHook {}

    impl SurfaceHook for MacOsHook {
        fn on_bounds(&mut self, bounds: SurfaceBounds) {
            unsafe {
                let view: id = self.view as id;
                let parent: id = msg_send![view, superview];
                if parent == nil {
                    return;
                }
                let parent_frame = NSView::frame(parent);
                let y_flipped = parent_frame.size.height - (bounds.y as f64 + bounds.height as f64);
                let frame = NSRect::new(
                    NSPoint::new(bounds.x as f64, y_flipped),
                    NSSize::new(bounds.width as f64, bounds.height as f64),
                );
                let _: () = msg_send![view, setFrame: frame];
                let _: () = msg_send![view, setHidden: NO];
            }
        }

        fn on_hide(&mut self) {
            unsafe {
                let view: id = self.view as id;
                let _: () = msg_send![view, setHidden: YES];
            }
        }
    }

    impl Drop for MacOsHook {
        fn drop(&mut self) {
            if self.view != 0 {
                unsafe {
                    let view: id = self.view as id;
                    let _: () = msg_send![view, removeFromSuperview];
                }
                self.view = 0;
            }
        }
    }

    unsafe {
        let parent: id = parent_ns_view as id;
        if parent == nil {
            return Err(native_err(
                "父视图无效",
                "AppKit parent NSView is null".into(),
            ));
        }
        let child: id = msg_send![class!(NSView), alloc];
        let child: id = msg_send![child, initWithFrame: NSView::frame(parent)];
        let _: () = msg_send![child, setWantsLayer: YES];
        // NSWindowBelow = -1: insert strictly beneath WKWebView so React composites on top!
        let _: () = msg_send![parent, addSubview: child positioned: -1i64 relativeTo: nil];
        let _: () = msg_send![child, setHidden: YES];
        let nn = NonNull::new(child as *mut std::ffi::c_void)
            .ok_or_else(|| native_err("无法创建视频视图", "child NSView is null".into()))?;
        Ok((
            Box::new(MacOsHook {
                view: child as isize,
            }),
            RawWindowHandle::AppKit(AppKitWindowHandle::new(nn)),
        ))
    }
}

fn native_err(message: &str, details: String) -> PlayerError {
    PlayerError::new(PlayerErrorCode::NativeWindowError, message, Some(details))
}
