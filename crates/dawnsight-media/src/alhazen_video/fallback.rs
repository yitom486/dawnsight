//! Some platform decoders accept a stream at open time but reject its first pictures.
//! Offline sessions drive the decoder directly, outside the player's fallback loop.

use std::collections::VecDeque;

use alhazen_core::demux::Codec;
use alhazen_core::{Error, Result};

use super::{DecodedFrame, OutputPrefs, Packet, Registry, StreamInfo, VideoDecoder};

const MAX_PACKETS: usize = 32;
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn for_startup(
    backend: &str,
    decoder: Box<dyn VideoDecoder>,
    stream: &StreamInfo,
    prefs: OutputPrefs,
) -> Box<dyn VideoDecoder> {
    if backend == "native" || !matches!(stream.codec, Codec::H264 | Codec::Hevc) {
        return decoder;
    }
    Box::new(FirstFrame {
        decoder,
        probe: Some(Probe {
            stream: stream.clone(),
            prefs,
            prefix: Prefix::default(),
        }),
        replay: Prefix::default(),
    })
}

#[derive(Default)]
struct Prefix {
    packets: VecDeque<Packet>,
    bytes: usize,
    eof: bool,
}

impl Prefix {
    fn push(&mut self, packet: &Packet) -> bool {
        if self.packets.len() == MAX_PACKETS || packet.data.len() > MAX_BYTES - self.bytes {
            return false;
        }
        self.bytes += packet.data.len();
        self.packets.push_back(packet.clone());
        true
    }
}

struct Probe {
    stream: StreamInfo,
    prefs: OutputPrefs,
    prefix: Prefix,
}

struct FirstFrame {
    decoder: Box<dyn VideoDecoder>,
    // The first delivered frame commits the hardware path. No replay after that point.
    probe: Option<Probe>,
    replay: Prefix,
}

impl FirstFrame {
    fn recover(&mut self, error: Error) -> Result<()> {
        let Some(probe) = self.probe.take() else {
            return Err(error);
        };
        tracing::debug!(%error, "retrying offline video startup with native decoding");
        self.decoder = Registry::empty_with_native().open_video_decoder_from(
            "native",
            &probe.stream,
            2,
            probe.prefs,
        )?;
        self.replay = probe.prefix;
        Ok(())
    }
}

impl VideoDecoder for FirstFrame {
    fn send_packet(&mut self, packet: &Packet) -> Result<()> {
        if !self.replay.packets.is_empty() {
            return self.replay.push(packet).then_some(()).ok_or_else(|| {
                Error::Decode("drain pending pictures before sending more packets".into())
            });
        }
        if self.probe.as_mut().is_some_and(|p| !p.prefix.push(packet)) {
            self.probe = None;
        }
        self.decoder
            .send_packet(packet)
            .or_else(|error| self.recover(error))
    }

    fn receive_frame(&mut self) -> Result<Option<DecodedFrame>> {
        // Drain each packet before submitting the next. Buffer only compressed
        // input, even if several full-size pictures are ready during recovery.
        loop {
            match self.decoder.receive_frame() {
                Ok(Some(frame)) => {
                    self.probe = None;
                    return Ok(Some(frame));
                }
                // A platform decoder may drain successfully without ever
                // producing a picture. An empty stream has nothing to retry.
                Ok(None)
                    if self
                        .probe
                        .as_ref()
                        .is_some_and(|p| p.prefix.eof && !p.prefix.packets.is_empty()) =>
                {
                    self.recover(Error::Decode("no picture on drain".into()))?;
                }
                Ok(None) => {
                    if let Some(packet) = self.replay.packets.pop_front() {
                        self.replay.bytes -= packet.data.len();
                        self.decoder.send_packet(&packet)?;
                    } else if std::mem::take(&mut self.replay.eof) {
                        self.decoder.send_eof();
                    } else {
                        return Ok(None);
                    }
                }
                Err(error) => self.recover(error)?,
            }
        }
    }

    fn send_eof(&mut self) {
        if let Some(probe) = &mut self.probe {
            probe.prefix.eof = true;
        }
        if self.replay.packets.is_empty() {
            self.decoder.send_eof();
        } else {
            self.replay.eof = true;
        }
    }

    fn discard_output_before(&mut self, pts: std::time::Duration) {
        // Only suppress output. Keep the compressed startup prefix intact
        // in case the driver rejects this stream and it needs a full replay.
        self.decoder.discard_output_before(pts);
    }

    fn flush(&mut self) {
        self.decoder.flush();
        self.replay = Prefix::default();
        if let Some(probe) = &mut self.probe {
            probe.prefix = Prefix::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alhazen_core::demux::{Demuxer, Mp4Demuxer, StreamKind};
    use alhazen_core::source::MemorySource;
    use std::time::Duration;

    // Accept the first N packets, then report failure on the next send or on drain.
    // Only the platform side is simulated. Recovery uses the real software decoder.
    struct Driver {
        accepts: usize,
        eof: bool,
        picture: bool,
    }

    impl VideoDecoder for Driver {
        fn send_packet(&mut self, _: &Packet) -> Result<()> {
            self.accepts = self
                .accepts
                .checked_sub(1)
                .ok_or(Error::Unsupported("driver"))?;
            Ok(())
        }

        fn receive_frame(&mut self) -> Result<Option<DecodedFrame>> {
            if self.eof && self.accepts == 0 {
                return Err(Error::Unsupported("driver"));
            }
            Ok(
                std::mem::take(&mut self.picture).then(|| DecodedFrame::Bgra {
                    width: 1,
                    height: 1,
                    bgra: [0; 4].into(),
                    transfer: alhazen_core::Transfer::Sdr,
                    pts: Duration::ZERO,
                }),
            )
        }

        fn flush(&mut self) {
            self.eof = false;
        }

        fn send_eof(&mut self) {
            self.eof = true;
        }
    }

    fn driver(accepts: usize, picture: bool) -> Box<dyn VideoDecoder> {
        Box::new(Driver {
            accepts,
            eof: false,
            picture,
        })
    }

    fn hevc() -> (StreamInfo, Vec<Packet>) {
        let data = include_bytes!("../../../dawnsight-player/tests/fixtures/hevc_10bit.mp4");
        let mut demuxer =
            Mp4Demuxer::open(Box::new(MemorySource::new(data.to_vec(), "hevc.mp4"))).unwrap();
        let stream = demuxer.streams()[0].clone();
        let packets = std::iter::from_fn(|| {
            demuxer
                .next_packet_for(stream.id)
                .unwrap()
                .map(|p| p.packet)
        })
        .collect();
        (stream, packets)
    }

    #[test]
    fn failed_send_failed_receive_or_empty_drain_replays_each_picture_once() {
        let (stream, packets) = hevc();
        let mut expected = packets.iter().map(|p| p.pts).collect::<Vec<_>>();
        expected.sort_unstable();
        assert_eq!(expected.len(), 30);
        // Fail on the last send, fail while draining, or silently drop the pictures.
        for accepts in [29, 30, 31] {
            let mut decoder = for_startup(
                "vaapi",
                driver(accepts, false),
                &stream,
                OutputPrefs::default(),
            );
            for packet in &packets {
                decoder.send_packet(packet).unwrap();
            }
            decoder.send_eof();
            let actual = std::iter::from_fn(|| decoder.receive_frame().unwrap().map(|f| f.pts()))
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "driver accepted {accepts} packets");
        }
    }

    #[test]
    fn seek_discards_both_the_unconfirmed_prefix_and_unread_replay() {
        let (stream, packets) = hevc();
        let mut decoder = for_startup("nvdec", driver(1, false), &stream, OutputPrefs::default());
        let mut invalid = packets[0].clone();
        invalid.data = vec![0];
        decoder.send_packet(&invalid).unwrap();
        decoder.flush();
        for packet in &packets {
            decoder.send_packet(packet).unwrap();
        }
        decoder.send_eof();
        assert_eq!(
            decoder.receive_frame().unwrap().unwrap().pts(),
            packets[0].pts
        );
        decoder.flush();
        assert!(decoder.receive_frame().unwrap().is_none());
        decoder.send_packet(&packets[0]).unwrap();
        decoder.send_eof();
        assert_eq!(
            decoder.receive_frame().unwrap().unwrap().pts(),
            packets[0].pts
        );
        assert!(decoder.receive_frame().unwrap().is_none());
    }

    fn software_session() -> super::super::VideoSession {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures/hevc_10bit.mp4");
        super::super::VideoSession::open_using(
            &path,
            Registry::empty_with_native(),
            OutputPrefs::default(),
        )
        .unwrap()
    }

    #[test]
    fn visual_retry_discards_incomplete_driver_output_and_restarts_in_software() {
        use super::super::{decode_visual_candidates_inner, sample_with_fallback};
        let sample = |session| {
            decode_visual_candidates_inner(
                session,
                0,
                1000,
                60,
                true,
                Some((854, 480)),
                std::time::Instant::now(),
                Duration::from_secs(5),
                || false,
            )
        };
        let reference = sample(software_session()).unwrap().unwrap();
        for accepts in [2, 100] {
            let mut session = software_session();
            session.hardware = true;
            // One black picture followed by a device error or a silent stall.
            session.decoder = driver(accepts, true);
            let actual = sample_with_fallback(session, || Ok(software_session()), || false, sample)
                .unwrap()
                .unwrap();
            assert_eq!(actual.previews_rgb, reference.previews_rgb);
            assert_eq!(actual.frames.len(), reference.frames.len());
            for (a, b) in actual.frames.iter().zip(&reference.frames) {
                assert_eq!((a.pts_ms, &a.data), (b.pts_ms, &b.data));
            }
        }
    }

    #[test]
    fn visual_retry_stops_on_cancellation_or_software_failure() {
        use super::super::sample_with_fallback;
        let stopped = std::cell::Cell::new(false);
        let mut session = software_session();
        assert!(!session.hardware);
        let failed = sample_with_fallback(
            session,
            || panic!("no second software pass"),
            || false,
            |_| Err(crate::MediaError::internal(None)),
        );
        assert!(failed.is_err());
        session = software_session();
        session.hardware = true;
        let cancelled = sample_with_fallback(
            session,
            || panic!("cancelled before retry"),
            || stopped.get(),
            |_| {
                stopped.set(true);
                Ok(None)
            },
        );
        assert!(cancelled.unwrap().is_none());
    }

    #[test]
    fn no_retry_for_native_other_codecs_or_an_already_visible_picture() {
        let (_, packets) = hevc();
        for (backend, codec, picture) in [
            ("native", Codec::H264, false),
            ("native", Codec::Hevc, false),
            ("vaapi", Codec::Vp9, false),
            ("nvdec", Codec::H264, true),
        ] {
            let stream = StreamInfo::new(1, StreamKind::Video, codec);
            let mut decoder =
                for_startup(backend, driver(0, picture), &stream, OutputPrefs::default());
            assert_eq!(decoder.receive_frame().unwrap().is_some(), picture);
            assert!(matches!(
                decoder.send_packet(&packets[0]),
                Err(Error::Unsupported("driver"))
            ));
        }
    }

    #[test]
    fn exceeding_either_prefix_limit_disables_recovery() {
        let (stream, packets) = hevc();
        let mut decoder = for_startup(
            "nvdec",
            driver(MAX_PACKETS, false),
            &stream,
            OutputPrefs::default(),
        );
        for _ in 0..MAX_PACKETS {
            decoder.send_packet(&packets[0]).unwrap();
        }
        assert!(matches!(
            decoder.send_packet(&packets[0]),
            Err(Error::Unsupported("driver"))
        ));
        let mut large = packets[0].clone();
        large.data = vec![0; MAX_BYTES + 1];
        let mut decoder = for_startup("nvdec", driver(0, false), &stream, OutputPrefs::default());
        assert!(matches!(
            decoder.send_packet(&large),
            Err(Error::Unsupported("driver"))
        ));
    }
}
