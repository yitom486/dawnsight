//! Local Alhazen fork API selection flags for `dawnsight-player`.

use std::env;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(alhazen_local_dmabuf)");
    println!("cargo:rerun-if-env-changed=DAWNSIGHT_LOCAL_DMABUF");
    if env::var("DAWNSIGHT_LOCAL_DMABUF").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=alhazen_local_dmabuf");
    }

    println!("cargo:rerun-if-env-changed=DAWNSIGHT_LOCAL_SUBTITLES");
    if env::var("DAWNSIGHT_LOCAL_SUBTITLES").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=alhazen_local_subtitles");
    }

    println!("cargo:rerun-if-env-changed=DAWNSIGHT_LOCAL_AUDIO_TRACKS");
    if env::var("DAWNSIGHT_LOCAL_AUDIO_TRACKS").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=alhazen_local_audio_tracks");
    }
}
