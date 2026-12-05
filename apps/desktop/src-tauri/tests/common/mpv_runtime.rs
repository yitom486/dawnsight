// Integration-test executables can live under Cargo's build/<hash>/out
// rather than target/debug/deps. Load the same staged DLL that Tauri bundles
// before calling delay-loaded mpv symbols; never fall back to ambient PATH.
#[cfg(windows)]
pub fn preload_libmpv() -> libloading::Library {
    use std::path::PathBuf;

    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let exe = std::env::current_exe().expect("locate Windows test executable");
    let native = manifest.join("native").join("mpv");
    let runtime = native.join("runtime").join("libmpv-2.dll");
    let candidates = [
        runtime,
        native.join("libmpv-2.dll"),
        exe.with_file_name("libmpv-2.dll"),
    ];
    let mut diagnostics = Vec::new();
    for path in candidates {
        if !path.is_file() {
            diagnostics.push(format!("{}: missing", path.display()));
            continue;
        }
        // These paths are in our own integrity-checked build staging area.
        match unsafe { libloading::Library::new(&path) } {
            Ok(library) => {
                eprintln!("native loader: loaded libmpv from {}", path.display());
                return library;
            }
            Err(error) => diagnostics.push(format!("{}: {error}", path.display())),
        }
    }
    panic!(
        "native loader: unable to load staged libmpv DLL:\n{}",
        diagnostics.join("\n")
    );
}
