//! Linux X11 child window fallback for `wgpu` rendering when Wayland is unavailable.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use tauri::WebviewWindow;
use x11::xlib::{
    XCreateSimpleWindow, XDestroyWindow, XMapWindow, XMoveResizeWindow, XSync, XUnmapWindow,
};

use crate::player::error::{PlayerError, PlayerErrorCode};

pub(super) struct X11ChildSurface {
    display: isize,
    window: u64,
}

impl X11ChildSurface {
    pub(super) fn create(window: &WebviewWindow) -> Result<Self, PlayerError> {
        let parent = parent_x11_from_webview(window)?;
        unsafe {
            let display = parent.display as *mut x11::xlib::Display;
            if display.is_null() || parent.window == 0 {
                return Err(native_error(
                    "父窗口无效",
                    Some("X11 display or parent window is null".into()),
                ));
            }

            let child = XCreateSimpleWindow(display, parent.window, 0, 0, 1, 1, 0, 0, 0);
            if child == 0 {
                return Err(native_error(
                    "无法创建视频窗口",
                    Some("XCreateSimpleWindow returned 0".into()),
                ));
            }

            XUnmapWindow(display, child);
            XSync(display, 0);
            tracing::info!(window = child, "X11 fallback child surface created");
            Ok(Self {
                display: parent.display,
                window: child,
            })
        }
    }

    pub(super) fn xid(&self) -> std::os::raw::c_ulong {
        self.window as std::os::raw::c_ulong
    }

    pub(super) fn set_bounds(
        &self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Result<(), PlayerError> {
        unsafe {
            let display = self.display as *mut x11::xlib::Display;
            if width <= 0 || height <= 0 {
                XUnmapWindow(display, self.window);
                return Ok(());
            }
            XMoveResizeWindow(display, self.window, x, y, width as u32, height as u32);
            XMapWindow(display, self.window);
        }
        Ok(())
    }
}

impl Drop for X11ChildSurface {
    fn drop(&mut self) {
        if self.window != 0 {
            unsafe {
                let display = self.display as *mut x11::xlib::Display;
                XDestroyWindow(display, self.window);
            }
            self.window = 0;
        }
    }
}

unsafe impl Send for X11ChildSurface {}
unsafe impl Sync for X11ChildSurface {}

struct ParentX11 {
    display: isize,
    window: u64,
}

fn parent_x11_from_webview(window: &WebviewWindow) -> Result<ParentX11, PlayerError> {
    let window_handle = window
        .window_handle()
        .map_err(|error| native_error("无法获取窗口句柄", Some(error.to_string())))?;
    let display_handle = window
        .display_handle()
        .map_err(|error| native_error("无法获取显示句柄", Some(error.to_string())))?;

    match (window_handle.as_raw(), display_handle.as_raw()) {
        (RawWindowHandle::Xlib(xlib), RawDisplayHandle::Xlib(display)) => {
            let display_ptr = display
                .display
                .map(|ptr| ptr.as_ptr() as isize)
                .unwrap_or(0);
            if display_ptr == 0 {
                return Err(native_error(
                    "父窗口无效",
                    Some("Xlib display pointer is null".into()),
                ));
            }
            Ok(ParentX11 {
                display: display_ptr,
                window: xlib.window,
            })
        }
        (other_window, other_display) => Err(native_error(
            "窗口句柄类型不正确",
            Some(format!(
                "expected Xlib window+display, got window={other_window:?} display={other_display:?}"
            )),
        )),
    }
}

fn native_error(message: &str, details: Option<String>) -> PlayerError {
    PlayerError::new(PlayerErrorCode::NativeWindowError, message, details)
}
