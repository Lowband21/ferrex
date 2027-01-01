//! Desktop adapter for the shared play-intent start rule in `ferrex-presentation`.

use ferrex_core::player_prelude::{MediaID, UserWatchState};
use ferrex_presentation::play_intent::{
    self, ProgressFact, ProgressRow, ResumePolicy, StartChoice,
};

pub(crate) fn resume_policy(state: &crate::state::State) -> ResumePolicy {
    ferrex_player_media::selectors::resume_policy(
        state.domains.media.state.user_watch_state.as_ref(),
    )
}

/// Distinguish a host-supplied bookmark from a deliberate jump. A cold
/// Continue Watching card can outlive both the watch cache and the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Point {
    /// Use the viewer's current saved progress.
    Saved,
    /// Continue Watching supplies the displayed runtime when available.
    Home(Option<f32>),
    /// Play from the last confirmed observation after completion.
    LastPosition,
    /// A deliberate destination, such as a Find result.
    Manual,
    /// A recovered queue can refer to an as-yet unloaded title.
    /// Verify both identities after hydration. Retain the ordinary
    /// end-of-film checks when borrowing a personal bookmark.
    Queue {
        library: ferrex_core::player_prelude::LibraryId,
        file: Option<uuid::Uuid>,
        bookmark: bool,
    },
    /// Reopen the frame held on this file after its presenter failed.
    HeldFrame(uuid::Uuid),
}

impl Point {
    pub(super) fn explicit(self) -> bool {
        matches!(
            self,
            Self::Manual
                | Self::HeldFrame(_)
                | Self::Queue {
                    bookmark: false,
                    ..
                }
        )
    }

    /// Require Begin to verify the cached offset against the current physical
    /// source. The file UUID alone can survive replacement of the video.
    pub(super) fn protected_ms(
        self,
        watch: Option<&UserWatchState>,
        media: MediaID,
        position: Option<f32>,
        duration: f64,
    ) -> Option<u64> {
        let seconds = position?;
        let at = play_intent::ms_from_seconds(f64::from(seconds))?;
        if at == 0 || self.explicit() {
            return None;
        }
        if matches!(self, Self::LastPosition) {
            return Some(at);
        }
        if let Some(item) =
            watch.and_then(|w| w.get_by_media_id(media.as_uuid()))
        {
            if item.ending_file_id.is_some() {
                return Some(at);
            }
            if (item.position - seconds).abs() <= 0.01 {
                return None;
            }
        }
        let Self::Home(disclosed) = self else {
            return None;
        };
        let duration = disclosed
            .filter(|d| d.is_finite() && *d > 0.0)
            .map_or(duration, f64::from);
        let total =
            play_intent::ms_from_seconds(duration).filter(|t| *t > 0)?;
        // This card has no matching cache entry. A more permissive policy
        // must never bypass confirmation of a possible cut-specific point.
        let defaults = ResumePolicy::SERVER_DEFAULT;
        let policy = ferrex_player_media::selectors::resume_policy(watch);
        let remaining = policy.min_remaining_ms.max(defaults.min_remaining_ms);
        let completion = policy.completion_bp.min(defaults.completion_bp);
        (total.saturating_sub(at) < remaining
            || u128::from(at) * 10_000
                >= u128::from(total) * u128::from(completion))
        .then_some(at)
    }
}

/// Only use an edition-specific bookmark for the same selected file.
pub(crate) fn file_id(
    state: &crate::state::State,
    media: MediaID,
) -> Option<uuid::Uuid> {
    // Detail actions reconcile on each UI event. Read only the archived
    // identities, without decoding the title, artwork or file metadata.
    let repo = &state.domains.ui.state.repo_accessor;
    let file = match media {
        MediaID::Movie(_) => {
            let movie = repo.get_movie_yoke(&media).ok()?;
            let movie = movie.get();
            (movie.id.as_uuid() == media.as_uuid()
                && movie.library_id == movie.file.library_id
                && movie.file.media_id.eq_movie(&movie.id))
            .then_some(movie.file.id)?
        }
        MediaID::Episode(_) => {
            let episode = repo.get_episode_yoke(&media).ok()?;
            let episode = episode.get();
            (episode.id.as_uuid() == media.as_uuid()
                && episode.library_id == episode.file.library_id
                && episode.file.media_id.eq_episode(&episode.id))
            .then_some(episode.file.id)?
        }
        _ => return None,
    };
    (!file.is_nil()).then_some(file)
}

pub(crate) fn current_progress(
    state: &crate::state::State,
    media: MediaID,
) -> ProgressFact {
    let watch = state.domains.media.state.user_watch_state.as_ref();
    let selected = watch
        .and_then(|w| w.get_by_media_id(media.as_uuid()))
        .and_then(|item| item.ending_file_id)
        .and_then(|_| file_id(state, media));
    progress_fact(watch, media, selected)
}

/// What the local watch cache knows of `media`'s progress. The desktop always
/// answers from its cache: no watch state, or no row, is no saved progress.
pub(crate) fn progress_fact(
    watch: Option<&UserWatchState>,
    media: MediaID,
    selected: Option<uuid::Uuid>,
) -> ProgressFact {
    let Some(watch) = watch else {
        return ProgressFact::Absent;
    };
    let id = media.as_uuid();
    let completed = watch.completed.contains(id);
    match watch.get_by_media_id(id) {
        Some(item)
            if item.ending_file_id.is_some()
                && item.ending_file_id != selected =>
        {
            ProgressFact::Absent
        }
        Some(item) => ProgressFact::Recorded {
            row: ProgressRow {
                protected_ending: item.ending_file_id.is_some(),
                ..ProgressRow::from_seconds(
                    f64::from(item.position),
                    f64::from(item.duration),
                    completed,
                    false,
                )
            },
        },
        None if completed => ProgressFact::Recorded {
            row: ProgressRow {
                protected_ending: false,
                position_ms: 0,
                duration_ms: None,
                completed: true,
                pending_mutation: false,
            },
        },
        None => ProgressFact::Absent,
    }
}

/// The saved start position for `media` under the shared rule (D2, D9, D16),
/// in seconds; `None` plays from the beginning.
pub(crate) fn saved_start_seconds(
    watch: Option<&UserWatchState>,
    media: MediaID,
    selected: Option<uuid::Uuid>,
) -> Option<f32> {
    match play_intent::start_choice(
        &progress_fact(watch, media, selected),
        &ferrex_player_media::selectors::resume_policy(watch),
    ) {
        StartChoice::Resume { position_ms } => {
            Some(play_intent::seconds_from_ms(position_ms) as f32)
        }
        StartChoice::Beginning => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::player_prelude::{InProgressItem, MovieID};
    use uuid::Uuid;

    #[tokio::test]
    async fn archived_selection_matches_the_file_for_both_movie_and_episode() {
        use crate::domains::ui::views::tenfoot::detail::tests::{
            story_details, story_movie_details,
        };
        use ferrex_core::player_prelude::Media;
        let (state, movie_id) = story_movie_details().await;
        let media = MediaID::Movie(movie_id);
        let Media::Movie(movie) =
            state.domains.ui.state.repo_accessor.get(&media).unwrap()
        else {
            panic!("expected movie")
        };
        assert_eq!(file_id(&state, media), Some(movie.file.id));
        drop(state);

        let (state, series, episodes) = story_details().await;
        let media = MediaID::Episode(episodes[0]);
        let Media::Episode(episode) =
            state.domains.ui.state.repo_accessor.get(&media).unwrap()
        else {
            panic!("expected episode")
        };
        assert_eq!(file_id(&state, media), Some(episode.file.id));
        assert_eq!(file_id(&state, MediaID::Series(series)), None);
    }

    #[test]
    fn a_disclosed_late_point_needs_a_live_confirmation_even_on_a_cold_cache() {
        let media = MediaID::Movie(MovieID::new_uuid());
        let two_hours = Point::Home(Some(7_200.));
        assert_eq!(
            two_hours.protected_ms(None, media, Some(7_150.), 0.),
            Some(7_150_000)
        );
        assert_eq!(
            two_hours.protected_ms(None, media, Some(6_840.), 0.),
            Some(6_840_000)
        );
        assert_eq!(two_hours.protected_ms(None, media, Some(6_839.), 0.), None);
        assert_eq!(
            Point::Home(None).protected_ms(None, media, Some(545.), 600.),
            Some(545_000)
        );
        assert_eq!(
            Point::Manual.protected_ms(None, media, Some(7_150.), 7_200.),
            None
        );
        assert_eq!(
            Point::LastPosition.protected_ms(None, media, Some(120.), 7_200.),
            Some(120_000)
        );
    }

    #[test]
    fn saved_start_respects_the_server_policy_and_the_selected_cut() {
        let media = MediaID::Movie(MovieID::new_uuid());
        let file = Uuid::new_v4();
        let id = *media.as_uuid();
        let mut watch = UserWatchState::new();
        watch.in_progress.insert(
            id,
            InProgressItem {
                media_id: id,
                position: 6_912.,
                duration: 7_200.,
                last_watched: 0,
                ending_file_id: None,
            },
        );
        let saved = |watch: &UserWatchState| {
            saved_start_seconds(Some(watch), media, Some(file))
        };
        assert_eq!(saved(&watch), None);
        watch.resume_policy.completion_threshold = 0.98;
        assert_eq!(saved(&watch), Some(6_912.));
        watch.in_progress.get_mut(&id).unwrap().position = 7_056.;
        assert_eq!(saved(&watch), None);

        // The ordinary minimum remaining time still applies below 98%.
        watch.in_progress.get_mut(&id).unwrap().position = 6_912.;
        watch.resume_policy.resume_min_remaining_seconds = 288.25;
        assert_eq!(saved(&watch), None);
        watch.resume_policy.resume_min_remaining_seconds = 288.;
        assert_eq!(saved(&watch), Some(6_912.));

        let item = watch.in_progress.get_mut(&id).unwrap();
        item.position = 7_150.;
        item.ending_file_id = Some(file);
        assert_eq!(saved(&watch), Some(7_150.));
        assert_eq!(saved_start_seconds(Some(&watch), media, None), None);

        // A protected ending never removes the beginning gates.
        watch.in_progress.get_mut(&id).unwrap().position = 360.;
        watch.resume_policy.resume_min_progress_ratio = 0.06;
        assert_eq!(saved(&watch), None);
        watch.resume_policy.resume_min_progress_ratio = 0.05;
        watch.resume_policy.resume_min_position_seconds = 360.5;
        assert_eq!(saved(&watch), None);
        watch.resume_policy.resume_min_position_seconds = 360.;
        assert_eq!(saved(&watch), Some(360.));

        // A cold card still needs a server check, even with a 98% policy.
        watch.in_progress.clear();
        watch.resume_policy.resume_min_remaining_seconds = 0.;
        assert_eq!(
            Point::Home(Some(7_200.)).protected_ms(
                Some(&watch),
                media,
                Some(6_912.),
                0.
            ),
            Some(6_912_000)
        );
    }

    #[test]
    fn pending_ending_retains_exact_late_position_only_on_the_selected_edition()
    {
        let media = MediaID::Movie(MovieID::new_uuid());
        let file = Uuid::new_v4();
        let id = *media.as_uuid();
        let mut watch = UserWatchState {
            resume_policy: Default::default(),
            in_progress: Default::default(),
            completed: Default::default(),
        };
        watch.in_progress.insert(
            id,
            InProgressItem {
                media_id: id,
                position: 7150.0,
                duration: 7200.0,
                last_watched: 0,
                ending_file_id: Some(file),
            },
        );
        let saved = |watch: &UserWatchState, selected| {
            saved_start_seconds(Some(watch), media, selected)
        };
        assert_eq!(saved(&watch, Some(file)), Some(7150.0));
        assert_eq!(
            Point::Saved.protected_ms(Some(&watch), media, Some(7150.), 7200.),
            Some(7_150_000)
        );
        assert_eq!(
            Point::Manual.protected_ms(Some(&watch), media, Some(7150.), 7200.),
            None
        );
        assert_eq!(saved(&watch, Some(Uuid::new_v4())), None);
        assert_eq!(saved(&watch, None), None);
        for position in [25.0, 120.0, 7200.0] {
            watch.in_progress.get_mut(&id).unwrap().position = position;
            assert_eq!(saved(&watch, Some(file)), None);
        }
        watch.in_progress.get_mut(&id).unwrap().position = 7150.0;
        // A reviewed link can add a badge without clearing this return.
        watch.completed.insert(id);
        assert_eq!(saved(&watch, Some(file)), Some(7150.0));
        assert_eq!(saved(&watch, Some(Uuid::new_v4())), None);
        watch.completed.remove(&id);
        watch.in_progress.get_mut(&id).unwrap().ending_file_id = None;
        assert_eq!(saved(&watch, Some(file)), None);
        // A direct finish clears the pending point.
        watch.in_progress.remove(&id);
        watch.completed.insert(id);
        assert_eq!(saved(&watch, Some(file)), None);
    }
}
