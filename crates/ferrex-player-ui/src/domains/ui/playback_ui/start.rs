//! Desktop adapter for the shared play-intent start rule in `ferrex-presentation`.

use ferrex_core::player_prelude::{MediaID, UserWatchState};
use ferrex_presentation::play_intent::{
    self, ProgressFact, ProgressRow, ResumePolicy, StartChoice,
};

/// The resume thresholds (D9). No server response carries them yet, so the
/// desktop uses the server's defaults; this is the one place to replace once
/// the server delivers the policy as data.
pub(crate) const RESUME_POLICY: ResumePolicy = ResumePolicy::SERVER_DEFAULT;

/// What the local watch cache knows of `media`'s progress. The desktop always
/// answers from its cache: no watch state, or no row, is no saved progress.
pub(crate) fn progress_fact(
    watch: Option<&UserWatchState>,
    media: MediaID,
) -> ProgressFact {
    let Some(watch) = watch else {
        return ProgressFact::Absent;
    };
    let id = media.as_uuid();
    let completed = watch.completed.contains(id);
    match watch.get_by_media_id(id) {
        Some(item) => ProgressFact::Recorded {
            row: ProgressRow::from_seconds(
                f64::from(item.position),
                f64::from(item.duration),
                completed,
                false,
            ),
        },
        None if completed => ProgressFact::Recorded {
            row: ProgressRow {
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
) -> Option<f32> {
    match play_intent::start_choice(
        &progress_fact(watch, media),
        &RESUME_POLICY,
    ) {
        StartChoice::Resume { position_ms } => {
            Some(play_intent::seconds_from_ms(position_ms) as f32)
        }
        StartChoice::Beginning => None,
    }
}
