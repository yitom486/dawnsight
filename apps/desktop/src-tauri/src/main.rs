// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // MCP child mode must be checked before any GUI/Tauri initialization:
    // agents spawn `dawnsight-app.exe --dawnsight-mcp` as a stdio MCP server, and
    // the GUI writes ANSI logs to stdout that corrupt the protocol stream.
    dawnsight_mcp::run_if_invoked();
    #[cfg(target_os = "linux")]
    prepare_linux_window();
    dawnsight_lib::run()
}

// Native Wayland supports hardware GPU underlay (`wl_subsurface::place_below`)
// beneath transparent WebKitGTK. Fall back to X11 only when no Wayland
// compositor is available.
#[cfg(target_os = "linux")]
fn prepare_linux_window() {
    use std::env;

    let has_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if !has_wayland && env::var_os("DISPLAY").is_some() && env::var_os("GDK_BACKEND").is_none() {
        env::set_var("GDK_BACKEND", "x11");
    }
}
