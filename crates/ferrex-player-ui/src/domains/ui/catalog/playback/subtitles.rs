//! Fetch file subtitles off the video startup path. Only the exact playback
//! attempt may see them. Temporary files are dropped with its video input.
use super::*;
use ferrex_player_playback::{
    contract::PlaybackFilePath, state::PlayerDomainState,
};
use std::io::Write;

#[derive(Default)]
pub struct SubtitleFiles(Vec<(tempfile::TempPath, PlaybackFilePath)>);

impl std::fmt::Debug for SubtitleFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubtitleFiles")
            .field("count", &self.0.len())
            .finish()
    }
}

pub(super) fn fetch(session: &Session) -> Task<DomainMessage> {
    let id = session.id;
    let connection = session.connection.clone();
    let plan = session.plan.clone();
    let part = session.part.clone();
    let clip = session
        .active
        .as_ref()
        .and_then(|s| s.playback.clip_start_ms.zip(s.playback.duration_ms));
    Task::perform(
        async move {
            let files = connection.subtitle_files(&plan, &part).await;
            let tracks = tokio::task::spawn_blocking(move || {
                SubtitleFiles::prepare(files, clip)
            })
            .await
            .unwrap_or_default();
            Arc::new(tracks)
        },
        move |tracks| msg(Message::TextFiles(id, tracks)),
    )
}

pub(in crate::domains::ui::catalog) fn attach(
    state: &mut State,
    id: Uuid,
    files: Arc<SubtitleFiles>,
) {
    let Some(session) = state
        .catalog
        .pending
        .as_mut()
        .filter(|s| s.id == id && s.active.is_some() && !s.attached)
    else {
        return;
    };
    session.subtitles = Some(files);
    activate(session, &mut state.domains.player.state);
}

pub(super) fn activate(session: &mut Session, player: &mut PlayerDomainState) {
    let Some(tracks) = &session.subtitles else {
        return;
    };
    if !session.attached && session.last_ok.elapsed() < Duration::from_secs(7) {
        session.attached = tracks.apply(player, session.attempt);
    }
}

impl SubtitleFiles {
    pub(in crate::domains::ui::catalog) fn prepare(
        files: Vec<CatalogTextFile>,
        clip: Option<(u64, u64)>,
    ) -> Self {
        let mut ready = Self::default();
        for file in files {
            let ext = match file.format.as_str() {
                "srt" => ".srt",
                "ass" => ".ass",
                "ssa" => ".ssa",
                "vtt" => ".vtt",
                _ => continue,
            };
            let Ok(mut tmp) = tempfile::Builder::new()
                .prefix("ferrex-")
                .suffix(ext)
                .tempfile()
            else {
                continue;
            };
            if tmp
                .write_all(file.contents.as_bytes())
                .and_then(|_| tmp.flush())
                .is_err()
            {
                continue;
            }
            let keep = tmp.into_temp_path();
            let mut title = file
                .title
                .unwrap_or_else(|| file.format.to_ascii_uppercase());
            for (include, label) in [
                (file.forced, " · Forced"),
                (file.sdh, " · SDH"),
                (file.commentary, " · Commentary"),
            ] {
                if include {
                    title.push_str(label);
                }
            }
            let language = file.language.unwrap_or_else(|| "und".into());
            let value = PlaybackFilePath::new(keep.to_path_buf())
                .with_subtitle_info(title, language, clip);
            ready.0.push((keep, value));
        }
        ready
    }

    pub(in crate::domains::ui::catalog) fn apply(
        &self,
        player: &mut PlayerDomainState,
        attempt: u64,
    ) -> bool {
        if self.0.is_empty() {
            return true;
        }
        if player.untitled != Some(Untitled::Catalog)
            || player.playback_attempt != attempt
            || !player.playback_snapshot().is_some_and(|s| {
                s.generation == player.playback_generation
                    && matches!(
                        s.state,
                        PlaybackState::Playing | PlaybackState::Paused
                    )
            })
        {
            return false;
        }
        let Some(video) = &mut player.video_opt else {
            return false;
        };
        for (_, track) in &self.0 {
            let _ = video.add_external_subtitle(track.clone(), false);
        }
        true
    }
}
