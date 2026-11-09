//! Desktop adapter for the shared play-intent start rule in `ferrex-presentation`.

use ferrex_core::player_prelude::{MediaID, UserWatchState};
use ferrex_presentation::play_intent::{
    self, ProgressFact, ProgressRow, StartChoice,
};

/// The saved start position for `media` under the shared rule (D2), in seconds.
///
/// Resumes when a position above zero is recorded and the item is not
/// completed; a known duration clamps it and an unknown one does not.
pub(crate) fn saved_start_seconds(
    watch: Option<&UserWatchState>,
    media: MediaID,
) -> Option<f32> {
    let fact = match watch {
        None => ProgressFact::Unread,
        Some(watch) => {
            let id = media.as_uuid();
            match watch.get_by_media_id(id) {
                Some(item) => ProgressFact::Recorded {
                    row: ProgressRow::from_seconds(
                        f64::from(item.position),
                        f64::from(item.duration),
                        watch.completed.contains(id),
                        false,
                    ),
                },
                None => ProgressFact::Absent,
            }
        }
    };
    match play_intent::start_choice(&fact) {
        StartChoice::Resume { position_ms } => {
            Some(play_intent::seconds_from_ms(position_ms) as f32)
        }
        StartChoice::Beginning => None,
    }
}
