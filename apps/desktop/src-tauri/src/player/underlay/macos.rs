//! The NSView is owned by the UI side of the presenter, never its render loop.
#![allow(deprecated)] // Existing Cocoa bindings.

use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

use cocoa::appkit::NSView;
use cocoa::base::{id, nil, BOOL, NO, YES};
use cocoa::foundation::{NSPoint, NSRect, NSSize};
use objc::{msg_send, sel, sel_impl};
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle};

use super::{native_err, PlayerError, SurfaceBounds};

// libSystem exposes dispatch_get_main_queue() as a macro taking the address
// of _dispatch_main_q. Dispatch directly so teardown needn't retain an AppHandle
// or synchronously wait on the event loop while the UI joins a worker.
unsafe extern "C" {
    fn pthread_main_np() -> c_int;
    static _dispatch_main_q: u8;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
}

fn on_main_thread() -> bool {
    // SAFETY: pthread_main_np is valid on any macOS thread.
    unsafe { pthread_main_np() != 0 }
}

pub(super) fn require_main_thread() -> Result<(), PlayerError> {
    if on_main_thread() {
        Ok(())
    } else {
        Err(native_err(
            "无法调整视频画面",
            "AppKit view access outside the main thread".into(),
        ))
    }
}

pub(super) struct VideoView(NonNull<c_void>);

// SAFETY: The retained reference can be moved during shutdown. All operations
// on the object require the main thread or transfer cleanup to the main queue.
unsafe impl Send for VideoView {}

impl VideoView {
    pub(super) fn create(parent: NonNull<c_void>) -> Result<Self, PlayerError> {
        require_main_thread()?;
        // SAFETY: The parent is the live AppKit window handle from Tauri setup.
        // We own the +1 reference from alloc/init until after the GPU thread exits.
        unsafe {
            let parent = parent.as_ptr() as id;
            let allocated = NonNull::new(NSView::alloc(nil)).ok_or_else(|| {
                native_err("无法创建视频视图", "NSView allocation returned nil".into())
            })?;
            let child = allocated.as_ptr().initWithFrame_(parent.bounds());
            let view = Self(NonNull::new(child.cast()).ok_or_else(|| {
                native_err(
                    "无法创建视频视图",
                    "NSView initialization returned nil".into(),
                )
            })?);
            child.setWantsLayer(YES);
            let _: () = msg_send![child, setHidden: YES];
            // NSWindowBelow places the view underneath the WKWebView.
            let _: () = msg_send![parent, addSubview: child positioned: -1i64 relativeTo: nil];
            Ok(view)
        }
    }

    pub(super) fn raw_handle(&self) -> RawWindowHandle {
        RawWindowHandle::AppKit(AppKitWindowHandle::new(self.0))
    }

    pub(super) fn set_bounds(&self, bounds: SurfaceBounds) -> Result<(), PlayerError> {
        require_main_thread()?;
        // SAFETY: This synchronous Tauri command runs on the UI thread and
        // borrows the presenter, so the view cannot be released mid-update.
        unsafe {
            let view = self.0.as_ptr() as id;
            let parent = view.superview();
            if parent == nil || bounds.width < 2 || bounds.height < 2 {
                let _: () = msg_send![view, setHidden: YES];
                return Ok(());
            }
            let area = parent.bounds();
            let flipped: BOOL = msg_send![parent, isFlipped];
            let top = f64::from(bounds.y);
            let height = f64::from(bounds.height);
            let y = match flipped {
                YES => top,
                _ => area.size.height - top - height,
            };
            let frame = NSRect::new(
                NSPoint::new(area.origin.x + f64::from(bounds.x), area.origin.y + y),
                NSSize::new(f64::from(bounds.width), height),
            );
            let _: () = msg_send![view, setFrame: frame];
            let _: () = msg_send![view, setHidden: NO];
        }
        Ok(())
    }
}

unsafe extern "C" fn release_view(context: *mut c_void) {
    // SAFETY: Drop transfers exactly one alloc/init reference here on the main thread.
    unsafe {
        let view = context as id;
        view.removeFromSuperview();
        let _: () = msg_send![view, release];
    }
}

impl Drop for VideoView {
    fn drop(&mut self) {
        // SAFETY: The surface was dropped before this owner. No other code can
        // access the view through this reference after the handoff.
        unsafe {
            if on_main_thread() {
                release_view(self.0.as_ptr());
            } else {
                dispatch_async_f(
                    (&raw const _dispatch_main_q).cast(),
                    self.0.as_ptr(),
                    release_view,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_appkit_access_on_a_worker_before_touching_the_view() {
        let worker = std::thread::spawn(|| super::require_main_thread().is_err());
        assert!(matches!(worker.join(), Ok(true)));
    }
}
