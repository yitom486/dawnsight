//! App compat: ytdl implementation lives in `dawnsight-ytdl` (M7).

pub use dawnsight_ytdl::*;

/// Use the same per-resource request policy for initial playback and format changes.
/// Keep the target alive until the player has read its temporary cookie file.
pub fn playback_network_options(target: &YtdlPlayTarget) -> crate::player::NetworkPlaybackOpts {
    crate::player::NetworkPlaybackOpts {
        page_url: Some(target.page_url.clone()),
        referrer: target.headers.referrer.clone(),
        user_agent: target.headers.user_agent.clone(),
        audio_referrer: target.audio_headers.referrer.clone(),
        audio_user_agent: target.audio_headers.user_agent.clone(),
        cookies_file: target.cookies_file().map(std::path::Path::to_path_buf),
    }
}
