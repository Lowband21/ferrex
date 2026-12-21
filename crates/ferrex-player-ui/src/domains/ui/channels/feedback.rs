//! Translate failures at the operation that failed. A server response or
//! transport diagnostic can include private URLs, identifiers and raw JSON.
//! Its wording must never tell us whether a save went through.
use ferrex_player_api::channels::ChannelWriteError;
use ferrex_player_foundation::repository::RepositoryError;

#[derive(Clone, Copy)]
pub(super) enum Read {
    Guide,
    Programme,
    Preview,
    Verification,
}

impl Read {
    pub(super) fn failure(self, error: RepositoryError) -> String {
        use Read::*;
        let status = match error {
            RepositoryError::HttpStatus { status, .. } => Some(status),
            RepositoryError::NotFound { .. } => Some(404),
            _ => None,
        };
        match (self, status) {
            (_, Some(401)) => "Sign in again to use Channels.",
            (_, Some(403)) => "Your account no longer has access. Refresh channels to check availability.",
            (_, Some(429)) => "The server is busy. Wait a moment and try again.",
            (Guide, Some(404)) => "Channels are unavailable on this server.",
            (Guide, _) => "Couldn’t load channels. Check your connection and try again.",
            (Programme, _) => "Couldn’t check your saved place. Refresh the channel before continuing.",
            (Preview, Some(404 | 410)) => "Part of this lineup is no longer available. Check the source and selected libraries.",
            (Preview, Some(400 | 409 | 422)) => "Couldn’t build this lineup. Check the selected libraries and any required titles, then review it again.",
            (Preview, _) => "Couldn’t load the preview. Your draft is here. Check your connection and try again.",
            (Verification, _) => "Couldn’t check the saved lineup. Check your connection and verify it again.",
        }.to_owned()
    }
}

pub(super) fn archive(error: RepositoryError) -> String {
    match error {
        RepositoryError::HttpStatus { status: 401, .. } => "Sign in again to check this channel.",
        RepositoryError::HttpStatus { status: 409, .. } => "Refresh this channel. If it’s active, exit it before archiving.",
        _ => "Couldn’t confirm the change. Refresh the guide to see whether the channel is archived.",
    }.to_owned()
}

pub(super) fn save(error: &ChannelWriteError) -> String {
    match error {
        ChannelWriteError::Unavailable => "Saving channels is unavailable on this server.",
        ChannelWriteError::Rejected { status: 404 | 410, .. } => "This preview or its source is no longer available. Check the source and review the lineup again.",
        ChannelWriteError::Rejected { status: 409, .. } => "The lineup changed or its preview expired. Check the channel and review the lineup again.",
        ChannelWriteError::Rejected { .. } => "The server declined this save. Check the draft and review the lineup again.",
        ChannelWriteError::Unknown(_) => "The save may have gone through. Retry save checks the same request and won’t create a second copy.",
    }.to_owned()
}
