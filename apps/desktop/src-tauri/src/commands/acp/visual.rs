//! Ordinary chat only. The WebView selects a player revision, never a file
//! or an evidence interval to capture independently of the live player.
use super::{AcpClientSettings, AcpError, AppState, PromptImage};
use crate::mcp::{replay::ReplayOffer, DawnsightMcpSnapshot};
use crate::state::watch::{media_key, open_library_database};

pub(super) fn authorize(settings: &AcpClientSettings) -> Result<bool, AcpError> {
    let clips = settings
        .allow_video_clips
        .unwrap_or_else(|| std::env::var(crate::mcp::VIDEO_CLIPS_ENV).as_deref() == Ok("1"));
    if !settings.vision_capable || !clips {
        return Err(AcpError::visual_unavailable(
            "请先在 AI 设置中启用画面能力并允许发送视频片段",
        ));
    }
    Ok(clips)
}

pub(super) fn prepare(
    state: &AppState,
    snapshot: &DawnsightMcpSnapshot,
    revision: u64,
    settings: &AcpClientSettings,
    recall: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(u64, ReplayOffer, Vec<PromptImage>), AcpError> {
    let clips = authorize(settings)?;
    let stale = || AcpError::visual_unavailable("播放位置或视频已变化，请重新选择画面");
    let anchor = snapshot.anchor.as_ref().ok_or_else(stale)?;
    let active = || {
        state
            .with_player(|p| {
                let s = p.snapshot();
                Ok(p.local_media().and_then(|(epoch, media)| {
                    (s.revision == revision
                        && s.replay.is_none()
                        && media.playback_target() == anchor.media_path
                        && s.current_time_ms >= anchor.position_ms)
                        .then_some((epoch, media, p.watch_revision()?, p.visual_epoch()))
                }))
            })
            .map_err(|_| stale())?
            .ok_or_else(stale)
    };
    let (epoch, media, file, visual) = active()?;
    state
        .flush_watched()
        .map_err(|_| AcpError::visual_unavailable("无法保存观看记录，请稍后重试"))?;
    let unavailable = || AcpError::visual_unavailable("无法核实已看范围，请稍后重试");
    let coverage = || {
        open_library_database()
            .map_err(|_| unavailable())?
            .watched(&media_key(&file))
            .map_err(|_| unavailable())
    };
    let (offer, frames) = ReplayOffer::visual_question_with_history(
        snapshot,
        &media,
        &file,
        &coverage()?,
        clips,
        recall,
        cancel,
        |start, end| {
            let ticket = visual.as_ref()?;
            let reader = state.with_surface(|s| Ok(s.visual_reader())).ok()??;
            reader.sample(ticket, start, end, cancel)
        },
    )
    .map_err(|reason| AcpError::visual_unavailable(reason.message()))?;
    if !offer.visual_covered(&coverage()?) {
        return Err(unavailable());
    }
    let (current, _, version, current_visual) = active()?;
    if current != epoch
        || version != file
        || visual
            .as_ref()
            .is_some_and(|id| current_visual.as_ref().is_none_or(|now| !id.matches(now)))
    {
        return Err(stale());
    }
    let images = frames
        .into_iter()
        .map(|data| PromptImage {
            mime_type: "image/jpeg".into(),
            data,
        })
        .collect();
    Ok((epoch, offer, images))
}
