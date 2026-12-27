use super::*;
use crate::asr::AsrErrorCode;
use dawnsight_media::alhazen_audio::encode_wav_pcm16_mono;

fn finish(mode: Mode) -> Finish {
    Finish {
        mode,
        model_id: None,
        reply: oneshot::channel().0,
    }
}

#[test]
fn wrong_stop_and_late_cancel_cannot_take_the_next_recording() {
    let state = VoiceState::default();
    state.cancel("racing".into());
    assert!(state.begin("racing".into()).is_err());
    assert!(state.begin("".into()).is_err());
    let old = state.begin("first".into()).unwrap();
    assert!(state.begin("second".into()).is_err());
    assert!(state.stop("second", finish(Mode::Audio)).is_err());
    state.cancel("first".into());
    assert!(old.cancelled.load(Ordering::Acquire));
    assert!(matches!(
        old.finish.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    let new = state.begin("second".into()).unwrap();
    drop(old);
    state.cancel("first".into());
    assert!(!new.cancelled.load(Ordering::Acquire));
    state.stop("second", finish(Mode::Audio)).unwrap();
    assert!(state.stop("second", finish(Mode::Local)).is_err());
    assert!(matches!(new.finish.try_recv().unwrap().mode, Mode::Audio));
    state.cancel("second".into());
    assert!(new.cancelled.load(Ordering::Acquire));
}

#[test]
fn shutdown_cancels_current_and_blocks_reopening() {
    let state = VoiceState::default();
    let lease = state.begin("recording".into()).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            assert!(lease
                .finish
                .recv_timeout(Duration::from_millis(500))
                .is_err());
            assert!(lease.cancelled.load(Ordering::Acquire));
            drop(lease);
        });
        state.shutdown();
    });
    assert!(state.begin("late".into()).is_err());
}

#[test]
fn raw_mode_encodes_only_the_normalized_clip_and_never_starts_asr() {
    let wav = encode_wav_pcm16_mono(&[0.2; 8000], 16000).unwrap();
    let flag = AtomicBool::new(false);
    let asr = AsrService::new();
    let request = finish(Mode::Audio);
    let clip = render(wav.clone(), &request, &asr, &flag).unwrap();
    let payload = serde_json::to_value(&clip).unwrap();
    assert_eq!(payload["durationMs"], 500);
    assert!(payload.get("text").is_none());
    assert_eq!(
        STANDARD
            .decode(payload["audioBase64"].as_str().unwrap())
            .unwrap(),
        wav
    );
    assert!(!asr.is_busy());
    flag.store(true, Ordering::Release);
    assert_eq!(
        render(wav, &request, &asr, &flag).err().unwrap().code,
        AsrErrorCode::Cancelled
    );
    assert!(input::Microphone::open(&flag).is_err());
}
