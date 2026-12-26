//! Opt-in Linux Alhazen output. Never import or keep a mapped picture.
use super::{DecodedFrame, Duration, Registry};
use alhazen_core::nvdec::NvdecOutput;

struct Skipped;

pub(super) fn skipped(frame: &DecodedFrame) -> bool {
    matches!(frame, DecodedFrame::Native(native) if native.resource::<Skipped>().is_some())
}

pub(super) fn with_readback_filter(
    mut registry: Registry,
    skip: Option<impl Fn(Duration) -> bool + Send + Sync + 'static>,
) -> Registry {
    if let Some(skip) = skip {
        // Register before the decoder is wrapped for stream colour correction.
        // A timestamp-only marker lets NVDEC immediately unmap the picture.
        // None keeps CPU-readable pixels. Other backends ignore this hook.
        let skip = std::sync::Arc::new(skip);
        registry.set_nvdec_output(NvdecOutput::new(move || {
            let skip = skip.clone();
            move |picture| skip(picture.pts).then_some(Skipped)
        }));
    }
    registry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alhazen_video::{
        decode_first_frame_in_range, extract_frames_at_timestamps, VideoSession,
    };
    use std::path::PathBuf;

    #[test]
    #[ignore = "needs Linux NVDEC and DAWNSIGHT_NVDEC_FIXTURE pointing to a 3s 30fps H.264 clip"]
    fn selective_readback_matches_pixels_and_keeps_eof_fallback() {
        let path = PathBuf::from(std::env::var_os("DAWNSIGHT_NVDEC_FIXTURE").unwrap());
        let start = Duration::from_millis(2500);
        let end = Duration::from_millis(2510);
        let mut session =
            VideoSession::open_with_output(&path, Some(move |pts| pts < start || pts >= end))
                .unwrap();
        let mut skipped_count = 0;
        let mut readable = Vec::new();
        loop {
            let packet = session.next_video_packet().unwrap();
            if let Some(ref pkt) = packet {
                session.decoder.send_packet(pkt).unwrap();
            } else {
                session.decoder.send_eof();
            }
            while let Some(frame) = session.decoder.receive_frame().unwrap() {
                if skipped(&frame) {
                    assert!(frame.pts() < start || frame.pts() >= end);
                    skipped_count += 1;
                } else {
                    readable.push(session.frame_to_rgb(&frame).unwrap());
                }
            }
            if packet.is_none() {
                break;
            }
        }
        drop(session);
        eprintln!(
            "NVDEC skipped {skipped_count} pictures, read back {}",
            readable.len()
        );
        assert_eq!((skipped_count, readable.len()), (89, 1));
        let timeout = Duration::from_secs(15);
        let strict =
            |start, end| decode_first_frame_in_range(&path, start, end, timeout, || false).unwrap();
        let selected = strict(2500, 2510).unwrap();
        assert_eq!(selected.pts_ms, 2500);
        assert_eq!(selected.data, readable[0].data);
        assert!(strict(2501, 2533).is_none());
        assert!(strict(2999, 3000).is_none());
        let last = strict(2966, 3000).unwrap();
        let frames = extract_frames_at_timestamps(&path, &[2500, 2999], timeout, || false).unwrap();
        assert_eq!(frames[0].data, selected.data);
        assert_eq!(frames[1].data, last.data);
    }
}
