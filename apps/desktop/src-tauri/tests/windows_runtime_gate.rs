//! This test does not use the player crate. Report native loader errors before
//! other integration tests call into the delay-loaded libmpv.
#[cfg(windows)]
#[path = "common/mpv_runtime.rs"]
mod mpv_runtime;

#[cfg(windows)]
#[test]
fn staged_libmpv_loads_with_the_current_windows_runtime() {
    let _runtime = mpv_runtime::preload_libmpv();
}

#[cfg(not(windows))]
#[test]
fn windows_runtime_gate_is_not_applicable_on_non_windows() {}
