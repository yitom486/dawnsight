//! Runtime initialization and libmpv-removal hygiene gates for Dawnsight.

use std::fs;
use std::path::{Path, PathBuf};

use dawnsight_lib::player::PlayerService;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("locate workspace root")
        .to_path_buf()
}

#[test]
fn alhazen_headless_backend_attaches_without_external_player_runtime() {
    let mut player = PlayerService::new();
    let frames = player
        .attach_headless_alhazen_backend()
        .expect("headless alhazen backend should attach without native player DLLs");
    assert!(!frames.has_media());
    assert!(!frames.is_playing());
    player.shutdown();
    assert!(player.is_shutdown());
}

#[test]
fn workspace_contains_no_libmpv_crates_or_staged_assets() {
    let root = repo_root();
    for rel in [
        "Cargo.toml",
        "Cargo.lock",
        "crates/dawnsight-player/Cargo.toml",
        "apps/desktop/src-tauri/Cargo.toml",
        "apps/desktop/src-tauri/tauri.conf.json",
        "apps/desktop/src-tauri/tauri.linux.conf.json",
        "apps/desktop/src-tauri/tauri.macos.conf.json",
        "apps/desktop/src-tauri/tauri.windows.conf.json",
    ] {
        let path = root.join(rel);
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let lower = text.to_ascii_lowercase();
        assert!(
            !lower.contains("libmpv2"),
            "{rel} must not depend on libmpv2 / libmpv2-sys"
        );
        assert!(
            !lower.contains("native/mpv"),
            "{rel} must not reference native/mpv resources"
        );
    }

    assert!(
        !root.join("apps/desktop/src-tauri/native/mpv").exists(),
        "apps/desktop/src-tauri/native/mpv should be deleted"
    );
    assert!(
        !root.join("apps/desktop/src-tauri/native/osc").exists(),
        "apps/desktop/src-tauri/native/osc should be deleted"
    );
}

#[test]
fn desktop_overrides_keep_the_video_underlay_visible() {
    use tauri_utils::config::{parse::read_from, Config};
    use tauri_utils::platform::Target;

    let desktop = Path::new(env!("CARGO_MANIFEST_DIR"));
    for target in [Target::Windows, Target::MacOS, Target::Linux] {
        let (merged, _) = read_from(target, desktop).expect("read platform configuration");
        let config: Config = serde_json::from_value(merged).expect("parse Tauri configuration");
        let window = config
            .app
            .windows
            .iter()
            .find(|window| window.label == "main")
            .expect("main window");
        assert!(window.transparent, "{target} would cover the video surface");
        if target == Target::MacOS {
            // tauri-build also checks that the matching Cargo feature is set.
            assert!(
                config.app.macos_private_api,
                "WKWebView would draw an opaque background"
            );
        }
    }
}

#[test]
fn tauri_asset_rewriting_keeps_script_order_and_nonce_policy() {
    use tauri_utils::assets::{SCRIPT_NONCE_TOKEN, STYLE_NONCE_TOKEN};
    use tauri_utils::config::DisabledCspModificationKind;
    use tauri_utils::html2::{
        append_script_to_head, inject_csp, inject_nonce_token, parse_doc, serialize_doc,
    };

    let doc = parse_doc(
        r#"<style>.test{color:blue}</style><script src="/app.js"></script><script src="https://example.org/app.js"></script><script src="http://example.org/own.js" nonce="keep"></script>"#.to_owned(),
    );
    inject_nonce_token(&doc, &DisabledCspModificationKind::Flag(false));
    inject_nonce_token(&doc, &DisabledCspModificationKind::Flag(false));
    inject_csp(&doc, "default-src 'self'");
    append_script_to_head(&doc, "if (x < y) boot()");
    let html = String::from_utf8(serialize_doc(&doc)).unwrap();
    assert!(html.starts_with("<html><head><script>if (x < y) boot()</script>"));
    assert_eq!(html.matches(SCRIPT_NONCE_TOKEN).count(), 1);
    assert_eq!(html.matches(STYLE_NONCE_TOKEN).count(), 1);
    assert!(html.contains(r#"src="http://example.org/own.js" nonce="keep""#));
    assert!(html.contains(r#"<script src="/app.js"></script>"#));
    assert!(html.contains(r#"http-equiv="Content-Security-Policy" content="default-src 'self'""#));

    let disabled = parse_doc("<style>body{margin:0}</style>".to_owned());
    inject_nonce_token(&disabled, &DisabledCspModificationKind::Flag(true));
    assert!(!disabled.html().contains("nonce="));
}
