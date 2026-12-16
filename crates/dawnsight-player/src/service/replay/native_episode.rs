//! Additional checks run only by the two-file X11 fixture.
use super::{
    tests::{ticket, until},
    *,
};
pub(super) fn exercise(p: &mut PlayerService) {
    until(p, |p| p.get_position() > 250 && p.get_duration() >= 4000);
    let previous = p.get_position();
    std::thread::sleep(Duration::from_millis(240));
    let (paused, _) = p.pause().unwrap();
    assert!(paused.current_time_ms > previous);
    assert_eq!(paused.current_time_ms, ticket(p).at);
    let home = p.watch_revision().unwrap();
    let sidecar = home.canonical.with_extension("srt");
    until(p, |p| p.backend.as_ref().unwrap().episode_ready(&home));
    p.set_audio_track(2).unwrap();
    if p.backend
        .as_ref()
        .unwrap()
        .replay_tracks()
        .unwrap()
        .subtitle
        .is_none()
    {
        p.set_subtitle("Sidecar", None, sidecar.to_str()).unwrap();
    }
    let tracks = p.backend.as_ref().unwrap().replay_tracks().unwrap();
    assert!(tracks.subtitle.is_some());
    assert_eq!(tracks.audio, Some(2));
    let away = dawnsight_core::media_source::FileRevision::read(std::path::Path::new(
        &std::env::var("DAWNSIGHT_REPLAY_FIXTURE").unwrap(),
    ))
    .unwrap();
    let clip = |file: &dawnsight_core::media_source::FileRevision, ep| EpisodeClip {
        file: file.clone(),
        season: 1,
        episode: ep,
        start_ms: 400,
        end_ms: 1600,
        subtitle: Subtitle::Sidecar(
            dawnsight_core::media_source::FileRevision::read(&file.canonical.with_extension("srt"))
                .unwrap(),
        ),
    };
    let home_path = p.snapshot.current_file.clone();
    let start = ticket(p);
    let at = start.at;
    p.take_played_spans();
    p.start_episode_replay(
        start,
        EpisodeAnchor::Archive(at),
        vec![clip(&away, 1), clip(&home, 2)],
    )
    .unwrap();
    for idx in 0..2 {
        until(p, |p| {
            p.snapshot
                .replay
                .as_ref()
                .is_some_and(|s| s.index == idx && !s.returning)
                && !p.holding_seek()
                && p.get_position() > 530
        });
        let public = p.snapshot();
        assert_eq!(public.current_file, home_path);
        assert_eq!(public.current_time_ms, at);
        assert_eq!(
            public.replay.unwrap().episode_position_ms,
            Some(p.get_position())
        );
        assert_eq!(p.watch_revision().unwrap(), home);
    }
    until(p, |p| !p.replaying());
    assert_eq!(p.get_state(), PlayerState::Paused);
    assert!(p.get_position().abs_diff(at) < 100);
    assert_eq!(p.backend.as_ref().unwrap().replay_tracks().unwrap(), tracks);
    let spans = p.take_played_spans();
    assert!(spans.iter().all(|s| s.replay));
    for file in [&away, &*home] {
        assert!(spans.iter().any(|s| *s.media == *file));
    }
    p.start_episode_replay(ticket(p), EpisodeAnchor::Archive(at), vec![clip(&away, 1)])
        .unwrap();
    let id = p.snapshot.replay.as_ref().unwrap().id;
    p.control_replay(id, ReplayAction::Return).unwrap();
    until(p, |p| !p.replaying());
    assert_eq!(p.snapshot.current_file, home_path);
    assert!(p.get_position().abs_diff(at) < 100);
    // Loss of the original between selection and return must not
    // silently bind the target to the origin. Retry after recovery.
    p.start_episode_replay(ticket(p), EpisodeAnchor::Archive(at), vec![clip(&away, 1)])
        .unwrap();
    until(p, |p| !p.holding_seek() && p.get_position() > 530);
    let id = p.snapshot.replay.as_ref().unwrap().id;
    p.queue
        .as_mut()
        .unwrap()
        .journey
        .as_mut()
        .unwrap()
        .origin
        .canonical = home.canonical.with_extension("offline");
    p.control_replay(id, ReplayAction::Return).unwrap();
    let failed = p.snapshot();
    p.queue.as_mut().unwrap().journey.as_mut().unwrap().origin = (*home).clone();
    assert!(failed.replay.unwrap().restore_failed);
    assert_eq!(failed.status, PlayerState::Paused);
    assert_eq!(failed.current_file, home_path);
    p.control_replay(id, ReplayAction::Return).unwrap();
    until(p, |p| !p.replaying());
    assert!(p.get_position().abs_diff(at) < 100);
    p.play().unwrap();
    p.start_episode_replay(ticket(p), EpisodeAnchor::Archive(at), vec![clip(&away, 1)])
        .unwrap();
    until(p, |p| !p.holding_seek() && p.get_position() > 530);
    let id = p.snapshot.replay.as_ref().unwrap().id;
    p.control_replay(id, ReplayAction::Return).unwrap();
    until(p, |p| !p.replaying());
    assert_eq!(p.get_state(), PlayerState::Playing);
    p.pause().unwrap();
    p.start_episode_replay(ticket(p), EpisodeAnchor::Archive(at), vec![clip(&away, 1)])
        .unwrap();
    until(p, |p| !p.holding_seek() && p.get_position() > 530);
    let id = p.snapshot.replay.as_ref().unwrap().id;
    p.seek(2200).unwrap();
    assert!(p.control_replay(id, ReplayAction::Return).is_err());
    assert_eq!(*p.watch_revision().unwrap(), away);
    assert_eq!(p.snapshot.current_file.as_deref(), away.canonical.to_str());
}
