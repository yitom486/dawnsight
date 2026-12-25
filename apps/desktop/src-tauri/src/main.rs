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

// Run before GTK calls setlocale(LC_ALL, "") and before spawning threads.
// libmpv requires the literal C numeric locale, even on UTF-8 desktops.
#[cfg(target_os = "linux")]
fn prepare_linux_window() {
    use std::env;

    if let Some(all) = env::var_os("LC_ALL").filter(|value| !value.is_empty()) {
        // LC_ALL takes precedence over LC_NUMERIC. Preserve all other
        // categories, including messages and character encoding.
        for category in [
            "LC_ADDRESS",
            "LC_COLLATE",
            "LC_CTYPE",
            "LC_IDENTIFICATION",
            "LC_MEASUREMENT",
            "LC_MESSAGES",
            "LC_MONETARY",
            "LC_NAME",
            "LC_PAPER",
            "LC_TELEPHONE",
            "LC_TIME",
        ] {
            env::set_var(category, &all);
        }
        env::remove_var("LC_ALL");
    }
    env::set_var("LC_NUMERIC", "C");

    // Native Wayland supports hardware GPU underlay (`wl_subsurface::place_below`)
    // beneath transparent WebKitGTK. Only force XWayland when using legacy libmpv
    // or when no Wayland compositor is present.
    let use_mpv = env::var("DAWNSIGHT_PLAYER")
        .map(|v| v.eq_ignore_ascii_case("mpv"))
        .unwrap_or(false);
    let has_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if (use_mpv || !has_wayland)
        && env::var_os("DISPLAY").is_some()
        && env::var_os("GDK_BACKEND").is_none()
    {
        env::set_var("GDK_BACKEND", "x11");
    }
}
