//! Native GPU underlay video surface for `alhazen-core`.
//!
//! Places a `wgpu` rendering surface *beneath* the transparent Tauri WebView so
//! React components (subtitles, glass HUD, dialogs, AI overlays) composite
//! directly over live hardware-decoded video:
//! - Linux Wayland: `wl_subsurface::place_below` + empty input region + `wgpu` Vulkan/GLES
//! - Linux X11 (fallback): child X11 window + `wgpu` (`is_true_underlay = false`)
//! - macOS: `NSView` added via `NSWindowBelow` beneath `WKWebView` + `wgpu` Metal
//! - Windows: main HWND swapchain behind WebView2, clipped to the video viewport

#[cfg(target_os = "macos")]
mod macos;
mod presenter;
pub(crate) use presenter::history::Reader as VisualReader;
mod viewport;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;

use std::sync::Mutex;

use dawnsight_player::AlhazenFrameSource;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use tauri::WebviewWindow;

use self::presenter::{GpuPresenter, NoopHook, SurfaceBounds};
use crate::player::error::{PlayerError, PlayerErrorCode};

pub struct UnderlaySurface {
    presenter: Mutex<Option<GpuPresenter>>,
    true_underlay: bool,
    #[cfg(windows)]
    hwnd: std::num::NonZeroIsize,
    #[cfg(target_os = "linux")]
    x11_fallback: Option<x11::X11ChildSurface>,
}

impl UnderlaySurface {
    pub fn create(
        window: &WebviewWindow,
        frame_source: AlhazenFrameSource,
    ) -> Result<Self, PlayerError> {
        #[cfg(target_os = "macos")]
        macos::require_main_thread()?;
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
                let child = x11::X11ChildSurface::create(window)?;
                let raw_window =
                    RawWindowHandle::Xlib(raw_window_handle::XlibWindowHandle::new(child.xid()));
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
                let view = macos::VideoView::create(aw.ns_view)?;
                let presenter = GpuPresenter::spawn(
                    RawDisplayHandle::AppKit(ad),
                    view.raw_handle(),
                    frame_source,
                    Box::new(NoopHook),
                    view,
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
                    hwnd: ww.hwnd,
                })
            }
            (other_d, other_w) => Err(native_err(
                "当前平台暂不支持原生 GPU 视频表面",
                format!("display={other_d:?}, window={other_w:?}"),
            )),
        }
    }

    pub(crate) fn visual_reader(&self) -> Option<VisualReader> {
        self.presenter.lock().ok()?.as_ref()?.history.clone()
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
        #[cfg(target_os = "linux")]
        if let Some(child) = self.x11_fallback.as_ref() {
            let to_px = |v: f64| (v * scale).round() as i32;
            child.set_bounds(to_px(x), to_px(y), to_px(width), to_px(height))?;
        }

        if let Ok(guard) = self.presenter.lock() {
            if let Some(presenter) = guard.as_ref() {
                #[cfg(windows)]
                let bounds = {
                    let client = client_size(self.hwnd)?;
                    SurfaceBounds {
                        client,
                        viewport: viewport::Viewport::from_logical(
                            client,
                            [x, y, width, height],
                            scale,
                        ),
                    }
                };
                #[cfg(not(windows))]
                let bounds = SurfaceBounds {
                    x: x.round() as i32,
                    y: y.round() as i32,
                    width: width.round().max(0.0) as u32,
                    height: height.round().max(0.0) as u32,
                    scale,
                };
                presenter.set_bounds(bounds)?;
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

#[cfg(windows)]
fn client_size(hwnd: std::num::NonZeroIsize) -> Result<(u32, u32), PlayerError> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    let mut rect = RECT::default();
    // SAFETY: The UI command borrows the live Tauri window. Read its physical
    // client area in the same DPI context as the reported WebView scale.
    unsafe { GetClientRect(HWND(hwnd.get() as *mut _), &mut rect) }
        .map_err(|error| native_err("无法读取窗口大小", error.to_string()))?;
    Ok((rect.right.max(0) as u32, rect.bottom.max(0) as u32))
}

fn native_err(message: &str, details: String) -> PlayerError {
    PlayerError::new(PlayerErrorCode::NativeWindowError, message, Some(details))
}
