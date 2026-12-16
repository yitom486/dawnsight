//! Private, paused local file changes within a replay. Never use open_media:
//! that path starts playback immediately, before the target has been checked.
use super::*;
use dawnsight_core::media_source::FileRevision;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subtitle {
    Embedded(i64),
    Sidecar(FileRevision),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tracks {
    pub(crate) audio: Option<i64>,
    pub(crate) subtitle: Option<Subtitle>,
    pub(crate) visible: bool,
}

fn invalid_track() -> PlayerError {
    PlayerError::playback(Some("cannot verify local replay track"))
}

impl LibMpvPlayer {
    pub(crate) fn replay_tracks(&self) -> Result<Tracks, PlayerError> {
        let mut tracks = Tracks {
            audio: None,
            subtitle: None,
            visible: self
                .mpv
                .get_property("sub-visibility")
                .map_err(map_playback_error)?,
        };
        for i in 0..track_list_count(&self.mpv)? {
            let prop = |key: &str| format!("track-list/{i}/{key}");
            let selected: bool = self
                .mpv
                .get_property(&prop("selected"))
                .map_err(map_playback_error)?;
            if !selected {
                continue;
            }
            let kind: String = self
                .mpv
                .get_property(&prop("type"))
                .map_err(map_playback_error)?;
            let index = || {
                self.mpv
                    .get_property::<i64>(&prop("ff-index"))
                    .map_err(map_playback_error)
            };
            match kind.as_str() {
                "audio" => {
                    // A different input cannot safely restore an external stream by index.
                    if self
                        .mpv
                        .get_property::<bool>(&prop("external"))
                        .map_err(map_playback_error)?
                    {
                        return Err(invalid_track());
                    }
                    tracks.audio = Some(index()?);
                }
                "sub" => {
                    if tracks.subtitle.is_some() {
                        return Err(invalid_track());
                    }
                    let external: bool = self
                        .mpv
                        .get_property(&prop("external"))
                        .map_err(map_playback_error)?;
                    tracks.subtitle = Some(if external {
                        let path: String = self
                            .mpv
                            .get_property(&prop("external-filename"))
                            .map_err(map_playback_error)?;
                        Subtitle::Sidecar(
                            FileRevision::read(Path::new(&path)).map_err(|_| invalid_track())?,
                        )
                    } else {
                        Subtitle::Embedded(index()?)
                    });
                }
                _ => {}
            }
        }
        Ok(tracks)
    }

    pub(crate) fn load_episode(&self, file: &FileRevision, at: u64) -> Result<(), PlayerError> {
        self.pause()?;
        self.drain_diagnostic_events();
        self.loaded.store(false, Ordering::Relaxed);
        let options = format!(
            "start={}.{:03},aid=auto,sid=no,sub-auto=no,audio-file-auto=no",
            at / 1000,
            at % 1000
        );
        self.mpv
            .command(
                "loadfile",
                &[&mpv_path_string(&file.canonical), "replace", "-1", &options],
            )
            .map_err(map_load_error)
    }

    pub(crate) fn episode_ready(&self, file: &FileRevision) -> bool {
        self.loaded.load(Ordering::Relaxed)
            && self
                .mpv
                .get_property::<String>("path")
                .is_ok_and(|p| p == mpv_path_string(&file.canonical))
            && self.duration_ms().is_ok_and(|d| d > 0)
            && self.waiting().is_ok_and(|w| !w)
    }

    pub(crate) fn select_replay_subtitle(&self, subtitle: &Subtitle) -> Result<(), PlayerError> {
        match subtitle {
            Subtitle::Embedded(i) => {
                let id = find_sid_by_ff_index(&self.mpv, *i)?.ok_or_else(invalid_track)?;
                self.mpv
                    .set_property("sid", id)
                    .map_err(map_playback_error)?;
                set_sub_visibility(&self.mpv, true)
            }
            Subtitle::Sidecar(file) => {
                if FileRevision::read(&file.canonical).ok().as_ref() != Some(file) {
                    return Err(invalid_track());
                }
                self.set_external_subtitle(&mpv_path_string(&file.canonical))
            }
        }
    }

    pub(crate) fn restore_tracks(&self, tracks: &Tracks) -> Result<(), PlayerError> {
        if let Some(i) = tracks.audio {
            let id = find_aid_by_ff_index(&self.mpv, i)?.ok_or_else(invalid_track)?;
            self.mpv
                .set_property("aid", id)
                .map_err(map_playback_error)?;
        } else {
            self.mpv
                .set_property("aid", "no")
                .map_err(map_playback_error)?;
        }
        if let Some(sub) = &tracks.subtitle {
            self.select_replay_subtitle(sub)?;
        }
        set_sub_visibility(&self.mpv, tracks.visible)
    }
}
