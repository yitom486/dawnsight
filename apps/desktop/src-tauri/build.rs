fn main() {
    println!("cargo:rustc-check-cfg=cfg(alhazen_local_dmabuf)");
    println!("cargo:rerun-if-env-changed=DAWNSIGHT_LOCAL_DMABUF");
    if std::env::var("DAWNSIGHT_LOCAL_DMABUF").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=alhazen_local_dmabuf");
    }

    // App icons are embedded into the platform binary by the Tauri build.
    // Explicitly watch the directory so changing an icon invalidates the
    // incremental build instead of reusing a binary with stale resources.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build();
}
