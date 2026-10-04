//! Opt-in upcoming-edit fixture using the production pure transition boundary.
//! This fixture neither prepares new sessions nor authorizes playback.
use std::collections::{HashMap, HashSet};

use ferrex_core::{
    api::types::channels::*, application::channels::apply_channel_command,
};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use uuid::Uuid;

/// Effects from a newly accepted fixture command, excluding receipt replays.
#[derive(Debug, Clone)]
pub struct ChannelFixtureEffect {
    pub command_id: Uuid,
    pub directive: Option<ChannelPlaybackTicket>,
    pub watch_observation: Option<ChannelPlaybackObservation>,
}

#[derive(Debug, Clone)]
pub(super) struct ChannelFixture {
    pub definitions: Vec<ChannelDefinition>,
    pub mode: ChannelModeResponse,
    pub requests: Vec<ChannelCommandRequest>,
    pub effects: Vec<ChannelFixtureEffect>,
    receipts: HashMap<Uuid, (ChannelCommandRequest, ChannelCommandResponse)>,
}

impl ChannelFixture {
    pub fn new(
        definitions: Vec<ChannelDefinition>,
        mode: ChannelModeResponse,
    ) -> RepositoryResult<Self> {
        let definition_ids =
            definitions.iter().map(|d| d.id).collect::<HashSet<_>>();
        let session_ids =
            mode.sessions.iter().map(|s| s.id).collect::<HashSet<_>>();
        let session_channels = mode
            .sessions
            .iter()
            .map(|s| s.channel_id)
            .collect::<HashSet<_>>();
        if definition_ids.len() != definitions.len()
            || session_ids.len() != mode.sessions.len()
            || session_channels.len() != mode.sessions.len()
            || definitions.iter().any(|d| {
                d.schema_version != CHANNEL_SCHEMA_VERSION
                    || d.preview.schema_version != CHANNEL_SCHEMA_VERSION
            })
            || mode.sessions.iter().any(|s| {
                !definition_ids.contains(&s.channel_id)
                    || s.status != ChannelSessionStatus::Paused
                    || s.lineup.entries.len() > CHANNEL_MAX_ENTRIES
                    || s.cursor > s.lineup.entries.len()
                    || s.lineup
                        .entries
                        .iter()
                        .map(|e| e.occurrence_id)
                        .collect::<HashSet<_>>()
                        .len()
                        != s.lineup.entries.len()
            })
            || mode.mode.active_channel_id.is_some_and(|id| {
                !session_channels.contains(&id) || mode.mode.device_id.is_none()
            })
        {
            return Err(RepositoryError::UpdateFailed(
                "Invalid channel fixture: use unique versioned definitions and existing paused sessions with valid occurrence identities".into(),
            ));
        }
        Ok(Self {
            definitions,
            mode,
            requests: Vec::new(),
            effects: Vec::new(),
            receipts: HashMap::new(),
        })
    }

    pub fn command(
        &mut self,
        request: ChannelCommandRequest,
    ) -> RepositoryResult<ChannelCommandResponse> {
        self.requests.push(request.clone());
        if !matches!(&request.command, ChannelCommand::ApplyUpcoming { .. }) {
            return Err(RepositoryError::UpdateFailed(
                "This channel fixture supports ApplyUpcoming only; playback and session preparation are unavailable".into(),
            ));
        }
        if let Some((original, response)) =
            self.receipts.get(&request.command_id)
        {
            if original != &request {
                return Err(RepositoryError::UpdateFailed(
                    "Channel conflict: command ID was already used with different input".into(),
                ));
            }
            if response.mode != self.mode.mode {
                return Err(RepositoryError::UpdateFailed(
                    "Channel conflict: command already committed but state has advanced; reload current mode".into(),
                ));
            }
            return Ok(response.clone());
        }

        let mut next = self.mode.clone();
        let transition =
            apply_channel_command(&mut next.mode, &mut next.sessions, &request)
                .map_err(|error| {
                    RepositoryError::UpdateFailed(error.to_string())
                })?;
        // Fail closed if the production transition ever gives upcoming edits
        // playback effects: this fixture must never load media or write watch state.
        if transition.response.directive.is_some()
            || transition.watch_observation.is_some()
        {
            return Err(RepositoryError::UpdateFailed(
                "Unexpected playback effect from upcoming-edit fixture".into(),
            ));
        }
        self.mode = next;
        self.effects.push(ChannelFixtureEffect {
            command_id: request.command_id,
            directive: transition.response.directive.clone(),
            watch_observation: transition.watch_observation,
        });
        self.receipts
            .insert(request.command_id, (request, transition.response.clone()));
        Ok(transition.response)
    }
}
