//! Explicit in-memory authoring/runtime authority for native channel evidence.
//! Uses production transitions, but does not emulate a database, provider,
//! series expansion, authentication server, or decoded watch-state persistence.
use std::collections::{HashMap, HashSet};

use chrono::Utc;
use ferrex_core::{
    api::types::channels::*,
    application::channels::{
        apply_channel_command, channel_content_hash, channel_lineup_hash,
        new_channel_session,
    },
};
use ferrex_model::MediaID;
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use uuid::Uuid;

use super::channels::ChannelFixtureEffect;
use crate::channels::ChannelWriteError;

/// The preview is the finite, explicitly typed catalog. Manual movie/episode
/// selections may be reordered/subsetted; no series/history expansion is implied.
#[derive(Debug, Clone)]
pub struct ChannelAcceptanceConfig {
    pub owner_id: Uuid,
    pub device_id: Uuid,
    pub accepted_preview: ChannelPreview,
    pub definitions: Vec<ChannelDefinition>,
    pub mode: ChannelModeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelAcceptanceWriteRequest {
    Save(SaveChannelRequest),
    Update {
        id: Uuid,
        request: UpdateChannelRequest,
    },
}

#[derive(Debug, Clone)]
pub struct ChannelAcceptanceSnapshot {
    pub definitions: Vec<ChannelDefinition>,
    pub mode: ChannelModeResponse,
}

#[derive(Debug, Clone)]
pub(super) struct ChannelAcceptanceFixture {
    pub owner_id: Uuid,
    device_id: Uuid,
    template: ChannelPreview,
    pub definitions: Vec<ChannelDefinition>,
    pub mode: ChannelModeResponse,
    previews: HashMap<Uuid, ChannelPreview>,
    runtime_catalog: HashSet<MediaID>,
    available: HashSet<MediaID>,
    pub writes: Vec<ChannelAcceptanceWriteRequest>,
    pub requests: Vec<ChannelCommandRequest>,
    pub effects: Vec<ChannelFixtureEffect>,
    write_receipts:
        HashMap<Uuid, (ChannelAcceptanceWriteRequest, ChannelDefinition)>,
    command_receipts:
        HashMap<Uuid, (ChannelCommandRequest, ChannelCommandResponse)>,
    pub lose_next_save_response: bool,
    pub item_navigation: bool,
}

fn invalid(detail: impl Into<String>) -> RepositoryError {
    RepositoryError::UpdateFailed(detail.into())
}

fn rejected(status: u16, detail: &str) -> ChannelWriteError {
    ChannelWriteError::Rejected {
        status,
        detail: detail.into(),
    }
}

fn preview_hash(preview: &ChannelPreview) -> RepositoryResult<String> {
    channel_content_hash(&serde_json::json!({
        "schema_version": CHANNEL_SCHEMA_VERSION,
        "request": preview.request,
        "lineup_hash": channel_lineup_hash(&preview.entries).map_err(|e| invalid(e.to_string()))?,
        "authoring_provenance": preview.authoring_provenance,
    })).map_err(|e| invalid(e.to_string()))
}

impl ChannelAcceptanceFixture {
    pub fn new(config: ChannelAcceptanceConfig) -> RepositoryResult<Self> {
        let preview = &config.accepted_preview;
        let ChannelSource::Manual { media_ids } = &preview.request.source
        else {
            return Err(invalid(
                "Acceptance fixture requires an explicit Manual movie/episode catalog",
            ));
        };
        let catalog = preview
            .entries
            .iter()
            .map(|entry| entry.media_id)
            .collect::<HashSet<_>>();
        // Seeded guide definitions declare their own concrete runtime media;
        // they do not widen the authoring preview's finite selection catalog.
        let runtime_catalog = catalog
            .iter()
            .copied()
            .chain(
                config
                    .definitions
                    .iter()
                    .flat_map(|d| d.preview.entries.iter().map(|e| e.media_id)),
            )
            .collect::<HashSet<_>>();
        let definition_ids = config
            .definitions
            .iter()
            .map(|d| d.id)
            .collect::<HashSet<_>>();
        let session_ids = config
            .mode
            .sessions
            .iter()
            .map(|s| s.id)
            .collect::<HashSet<_>>();
        let session_channels = config
            .mode
            .sessions
            .iter()
            .map(|s| s.channel_id)
            .collect::<HashSet<_>>();
        if config.owner_id.is_nil()
            || config.device_id.is_nil()
            || preview.schema_version != CHANNEL_SCHEMA_VERSION
            || preview.entries.is_empty()
            || preview.entries.len() > CHANNEL_MAX_ENTRIES
            || preview.request.policy.max_entries == 0
            || preview.request.policy.max_entries as usize > CHANNEL_MAX_ENTRIES
            || preview.entries.len()
                > preview.request.policy.max_entries as usize
            || media_ids.len() != catalog.len()
            || catalog.len() != preview.entries.len()
            || media_ids.iter().copied().collect::<HashSet<_>>() != catalog
            || preview.entries.iter().any(|entry| {
                !matches!(
                    entry.media_id,
                    MediaID::Movie(_) | MediaID::Episode(_)
                ) || entry.source_media_id != entry.media_id
                    || entry.locked
                    || entry.occurrence_id.is_nil()
            })
            || preview
                .entries
                .iter()
                .map(|e| e.occurrence_id)
                .collect::<HashSet<_>>()
                .len()
                != preview.entries.len()
            || preview.content_hash != preview_hash(preview)?
            || definition_ids.len() != config.definitions.len()
            || session_ids.len() != config.mode.sessions.len()
            || session_channels != definition_ids
            || config.mode.mode.active_channel_id.is_some()
            || config.mode.mode.device_id.is_some()
            || config.definitions.iter().any(|d| {
                d.schema_version != CHANNEL_SCHEMA_VERSION
                    || d.revision == 0
                    || d.preview.schema_version != CHANNEL_SCHEMA_VERSION
                    || !matches!(
                        &d.preview.request.source,
                        ChannelSource::Manual { .. }
                    )
                    || d.preview.entries.iter().any(|e| {
                        !matches!(
                            e.media_id,
                            MediaID::Movie(_) | MediaID::Episode(_)
                        ) || e.locked
                            || e.source_media_id != e.media_id
                    })
            })
            || config.mode.sessions.iter().any(|s| {
                s.status != ChannelSessionStatus::Paused
                    || s.ticket.is_some()
                    || s.cursor > s.lineup.entries.len()
                    || s.lineup.entries.len() > CHANNEL_MAX_ENTRIES
                    || s.lineup
                        .entries
                        .iter()
                        .any(|e| !runtime_catalog.contains(&e.media_id))
                    || s.lineup
                        .entries
                        .iter()
                        .map(|e| e.occurrence_id)
                        .collect::<HashSet<_>>()
                        .len()
                        != s.lineup.entries.len()
            })
        {
            return Err(invalid(
                "Invalid acceptance fixture: use a hash-bound concrete catalog and unique, inactive paused sessions",
            ));
        }
        for definition in &config.definitions {
            if definition.preview.content_hash
                != preview_hash(&definition.preview)?
            {
                return Err(invalid(
                    "Seeded definition preview hash differs from its content",
                ));
            }
        }
        for session in &config.mode.sessions {
            if session.lineup.content_hash
                != channel_lineup_hash(&session.lineup.entries)
                    .map_err(|e| invalid(e.to_string()))?
            {
                return Err(invalid(
                    "Seeded session lineup hash differs from its content",
                ));
            }
        }
        Ok(Self {
            owner_id: config.owner_id,
            device_id: config.device_id,
            template: config.accepted_preview.clone(),
            definitions: config.definitions,
            mode: config.mode,
            previews: HashMap::from([(
                preview.preview_id,
                config.accepted_preview.clone(),
            )]),
            available: runtime_catalog.clone(),
            runtime_catalog,
            writes: Vec::new(),
            requests: Vec::new(),
            effects: Vec::new(),
            write_receipts: HashMap::new(),
            command_receipts: HashMap::new(),
            lose_next_save_response: false,
            item_navigation: false,
        })
    }

    pub fn preview(
        &mut self,
        request: ChannelPreviewRequest,
    ) -> RepositoryResult<ChannelPreview> {
        let ChannelSource::Manual { media_ids } = &request.source else {
            return Err(invalid(
                "This isolated fixture supports explicit movie/episode authoring only",
            ));
        };
        if request.title.trim().is_empty()
            || request.title.len() > 200
            || request.policy.max_entries == 0
            || request.policy.max_entries as usize > CHANNEL_MAX_ENTRIES
            || media_ids.len() > CHANNEL_MAX_ENTRIES
            || request.library_id != self.template.request.library_id
            || request.additional_library_ids
                != self.template.request.additional_library_ids
            || media_ids.iter().any(|id| {
                !self.template.entries.iter().any(|e| e.media_id == *id)
            })
        {
            return Err(invalid(
                "Preview is outside this finite isolated catalog or library scope",
            ));
        }
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        let mut warnings = Vec::new();
        for id in media_ids {
            if !seen.insert(*id) {
                continue;
            }
            let original = self
                .template
                .entries
                .iter()
                .find(|e| e.media_id == *id)
                .expect("validated catalog");
            if !self.available.contains(id) {
                warnings.push(format!(
                    "{} is unavailable and was omitted.",
                    original.title
                ));
                continue;
            }
            if entries.len() == request.policy.max_entries as usize {
                warnings
                    .push("Lineup was limited to the requested size.".into());
                break;
            }
            let mut entry = original.clone();
            entry.occurrence_id = Uuid::now_v7();
            entries.push(entry);
        }
        if entries.is_empty() {
            warnings.push("This channel has no playable entries; adjust its selection before starting.".into());
        }
        let mut preview = ChannelPreview {
            collection_source: None,
            preview_id: Uuid::now_v7(),
            schema_version: CHANNEL_SCHEMA_VERSION,
            expires_at: Utc::now().timestamp() + 30 * 60,
            content_hash: String::new(),
            request,
            entries,
            warnings,
            // Explicit fixture metadata belongs to the evidence, not trusted
            // proposal provenance. Manual authoring does not acquire locks.
            authoring_provenance: None,
        };
        preview.content_hash = preview_hash(&preview)?;
        self.previews.insert(preview.preview_id, preview.clone());
        Ok(preview)
    }

    pub fn write(
        &mut self,
        request: ChannelAcceptanceWriteRequest,
    ) -> Result<ChannelDefinition, ChannelWriteError> {
        self.writes.push(request.clone());
        let (command_id, preview_id) = match &request {
            ChannelAcceptanceWriteRequest::Save(r) => {
                (r.command_id, r.preview_id)
            }
            ChannelAcceptanceWriteRequest::Update { request: r, .. } => {
                (r.command_id, r.preview_id)
            }
        };
        // Like repository save_inner: exact receipt precedes expiry and
        // availability. Retry can commit a previously uncommitted write.
        if let Some((original, definition)) =
            self.write_receipts.get(&command_id)
        {
            return if original == &request {
                Ok(definition.clone())
            } else {
                Err(rejected(
                    409,
                    "Command ID was already used with different input",
                ))
            };
        }
        // The real repository uses one command receipt namespace.
        if self.command_receipts.contains_key(&command_id) {
            return Err(rejected(
                409,
                "Command ID was already used for a runtime command",
            ));
        }
        let preview = self
            .previews
            .get(&preview_id)
            .filter(|p| p.expires_at > Utc::now().timestamp())
            .ok_or_else(|| {
                rejected(
                    409,
                    "Preview expired or is unavailable; preview again",
                )
            })?
            .clone();
        if preview
            .entries
            .iter()
            .any(|e| !self.available.contains(&e.media_id))
        {
            return Err(rejected(
                409,
                "A preview entry is unavailable; preview again",
            ));
        }
        let definition = match &request {
            ChannelAcceptanceWriteRequest::Save(_) => {
                let definition = ChannelDefinition {
                    collection_source_state: None,
                    id: Uuid::now_v7(),
                    schema_version: CHANNEL_SCHEMA_VERSION,
                    revision: 1,
                    preview,
                    archived: false,
                };
                self.mode.sessions.push(new_channel_session(&definition));
                self.definitions.push(definition.clone());
                definition
            }
            ChannelAcceptanceWriteRequest::Update { id, request: r } => {
                let definition = self
                    .definitions
                    .iter_mut()
                    .find(|d| d.id == *id)
                    .ok_or_else(|| rejected(404, "Channel was not found"))?;
                if definition.revision != r.expected_revision {
                    return Err(rejected(409, "Channel revision changed"));
                }
                definition.revision += 1;
                definition.preview = preview;
                // No runtime lineup replacement until a guarded inactive Start.
                definition.clone()
            }
        };
        self.write_receipts
            .insert(command_id, (request, definition.clone()));
        if std::mem::take(&mut self.lose_next_save_response) {
            Err(ChannelWriteError::Unknown(
                "Isolated fixture lost a committed Save response".into(),
            ))
        } else {
            Ok(definition)
        }
    }

    pub fn archive(
        &mut self,
        id: Uuid,
        request: ArchiveChannelRequest,
    ) -> RepositoryResult<ChannelDefinition> {
        if self.mode.mode.active_channel_id == Some(id) {
            return Err(invalid("Exit this channel before archiving it"));
        }
        let definition = self
            .definitions
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| invalid("Channel was not found"))?;
        if definition.revision != request.expected_revision {
            return Err(invalid("Channel revision changed"));
        }
        definition.revision += 1;
        definition.archived = request.archived;
        Ok(definition.clone())
    }

    pub fn command(
        &mut self,
        request: ChannelCommandRequest,
    ) -> RepositoryResult<ChannelCommandResponse> {
        self.requests.push(request.clone());
        if request.device_id != self.device_id {
            return Err(invalid("Fixture device authority differs"));
        }
        if let Some((original, response)) =
            self.command_receipts.get(&request.command_id)
        {
            if original != &request {
                return Err(invalid(
                    "Command ID was already used with different input",
                ));
            }
            if response.mode != self.mode.mode {
                return Err(invalid(
                    "Command committed but playback state advanced; reload current mode",
                ));
            }
            return Ok(response.clone());
        }
        if self.write_receipts.contains_key(&request.command_id) {
            return Err(invalid(
                "Command ID was already used for an authoring write",
            ));
        }
        let mut next = self.mode.clone();
        let target = match &request.command {
            ChannelCommand::Start { channel_id }
            | ChannelCommand::Resume { channel_id }
            | ChannelCommand::Switch { channel_id, .. } => Some(*channel_id),
            _ => None,
        };
        if let Some(id) = target {
            let definition = self
                .definitions
                .iter()
                .find(|d| d.id == id)
                .ok_or_else(|| invalid("Channel was not found"))?;
            if definition.archived {
                return Err(invalid("Archived channels cannot start"));
            }
            let session = next
                .sessions
                .iter_mut()
                .find(|s| s.channel_id == id)
                .ok_or_else(|| invalid("Channel session was not found"))?;
            if matches!(&request.command, ChannelCommand::Start { .. })
                && next.mode.active_channel_id != Some(id)
                && matches!(
                    session.status,
                    ChannelSessionStatus::Paused
                        | ChannelSessionStatus::Exhausted
                )
                && session.lineup.definition_revision != definition.revision
            {
                if request.expected_definition_revision
                    != Some(definition.revision)
                {
                    return Err(invalid(
                        "Channel definition changed; review the updated lineup before starting",
                    ));
                }
                let revision = session.revision;
                *session = new_channel_session(definition);
                session.revision = revision;
            }
        }
        if let ChannelCommand::Advance {
            ticket,
            reason: ChannelAdvanceReason::Unavailable,
            ..
        } = &request.command
        {
            if self.available.contains(&ticket.media_id) {
                return Err(invalid("Item is available; use explicit skip"));
            }
        }
        let mut transition =
            apply_channel_command(&mut next.mode, &mut next.sessions, &request)
                .map_err(|e| invalid(e.to_string()))?;
        if let Some(ticket) = &transition.response.directive {
            if !self.available.contains(&ticket.media_id) {
                let session = next
                    .sessions
                    .iter_mut()
                    .find(|s| s.id == ticket.session_id)
                    .expect("transition ticket session");
                session.status = ChannelSessionStatus::NeedsAttention;
                transition.response.session = Some(session.clone());
                transition.response.directive = None;
            }
        }
        self.mode = next;
        self.effects.push(ChannelFixtureEffect {
            command_id: request.command_id,
            directive: transition.response.directive.clone(),
            watch_observation: transition.watch_observation,
        });
        self.command_receipts
            .insert(request.command_id, (request, transition.response.clone()));
        Ok(transition.response)
    }

    pub fn expire(&mut self, id: Uuid) -> bool {
        if let Some(preview) = self.previews.get_mut(&id) {
            preview.expires_at = 0;
            true
        } else {
            false
        }
    }

    pub fn set_available(
        &mut self,
        id: MediaID,
        available: bool,
    ) -> RepositoryResult<()> {
        if !self.runtime_catalog.contains(&id) {
            return Err(invalid(
                "Media is outside this finite isolated catalog",
            ));
        }
        if available {
            self.available.insert(id);
        } else {
            self.available.remove(&id);
        }
        Ok(())
    }
}

impl super::TestApiService {
    /// Explicitly opt into this finite fixture for the existing stub user.
    /// It cannot coexist with the upcoming-only authority.
    pub fn set_channel_acceptance_fixture(
        &self,
        config: ChannelAcceptanceConfig,
    ) -> RepositoryResult<()> {
        let fixture = ChannelAcceptanceFixture::new(config)?;
        let mut state = self.inner.write().expect("lock poisoned");
        if state.channel_fixture.is_some() {
            return Err(invalid(
                "Acceptance and upcoming-only fixtures are mutually exclusive",
            ));
        }
        if state.current_user.as_ref().map(|u| u.id) != Some(fixture.owner_id) {
            return Err(invalid(
                "Acceptance fixture owner differs from the stub user",
            ));
        }
        state.channel_acceptance = Some(fixture);
        Ok(())
    }

    /// Evidence readback remains separate from the production API reads.
    pub fn channel_acceptance_snapshot(
        &self,
    ) -> Option<ChannelAcceptanceSnapshot> {
        self.inner
            .read()
            .expect("lock poisoned")
            .channel_acceptance
            .as_ref()
            .map(|f| ChannelAcceptanceSnapshot {
                definitions: f.definitions.clone(),
                mode: f.mode.clone(),
            })
    }
    pub fn channel_acceptance_save_requests(
        &self,
    ) -> Vec<ChannelAcceptanceWriteRequest> {
        self.inner
            .read()
            .expect("lock poisoned")
            .channel_acceptance
            .as_ref()
            .map(|f| f.writes.clone())
            .unwrap_or_default()
    }
    pub fn channel_acceptance_command_requests(
        &self,
    ) -> Vec<ChannelCommandRequest> {
        self.inner
            .read()
            .expect("lock poisoned")
            .channel_acceptance
            .as_ref()
            .map(|f| f.requests.clone())
            .unwrap_or_default()
    }
    pub fn channel_acceptance_effects(&self) -> Vec<ChannelFixtureEffect> {
        self.inner
            .read()
            .expect("lock poisoned")
            .channel_acceptance
            .as_ref()
            .map(|f| f.effects.clone())
            .unwrap_or_default()
    }
    /// Advertise navigation on every guide reload during this visit.
    /// Keep the older command path available to compatibility fixtures.
    pub fn enable_channel_acceptance_item_navigation(
        &self,
    ) -> RepositoryResult<()> {
        let mut state = self.inner.write().expect("lock poisoned");
        state
            .channel_acceptance
            .as_mut()
            .ok_or_else(|| invalid("Acceptance fixture is not configured"))?
            .item_navigation = true;
        Ok(())
    }
    /// The next newly committed write loses its response once; receipt replay
    /// does not commit or lose another response. No controller events are injected.
    pub fn lose_next_channel_acceptance_save_response(
        &self,
    ) -> RepositoryResult<()> {
        let mut state = self.inner.write().expect("lock poisoned");
        state
            .channel_acceptance
            .as_mut()
            .ok_or_else(|| invalid("Acceptance fixture is not configured"))?
            .lose_next_save_response = true;
        Ok(())
    }
    pub fn expire_channel_acceptance_preview(
        &self,
        id: Uuid,
    ) -> RepositoryResult<bool> {
        let mut state = self.inner.write().expect("lock poisoned");
        Ok(state
            .channel_acceptance
            .as_mut()
            .ok_or_else(|| invalid("Acceptance fixture is not configured"))?
            .expire(id))
    }
    pub fn set_channel_acceptance_available(
        &self,
        id: MediaID,
        available: bool,
    ) -> RepositoryResult<()> {
        let mut state = self.inner.write().expect("lock poisoned");
        state
            .channel_acceptance
            .as_mut()
            .ok_or_else(|| invalid("Acceptance fixture is not configured"))?
            .set_available(id, available)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_model::{LibraryId, MovieID};

    fn fixture() -> ChannelAcceptanceFixture {
        let ids = [
            MediaID::Movie(MovieID(Uuid::new_v4())),
            MediaID::Movie(MovieID(Uuid::new_v4())),
        ];
        let mut preview = ChannelPreview {
            collection_source: None,
            preview_id: Uuid::new_v4(),
            schema_version: CHANNEL_SCHEMA_VERSION,
            expires_at: Utc::now().timestamp() + 1800,
            content_hash: String::new(),
            request: ChannelPreviewRequest {
                title: "Isolated accepted lineup".into(),
                library_id: LibraryId(Uuid::new_v4()),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: ids.to_vec(),
                },
                policy: ChannelPolicy::default(),
            },
            entries: ids
                .iter()
                .enumerate()
                .map(|(i, id)| ChannelEntry {
                    occurrence_id: Uuid::new_v4(),
                    media_id: *id,
                    title: format!("Diagnostic clip {i}"),
                    duration_ms: None,
                    resume_position_ms: 0,
                    source_media_id: *id,
                    locked: false,
                })
                .collect(),
            warnings: vec![],
            authoring_provenance: None,
        };
        preview.content_hash = preview_hash(&preview).unwrap();
        ChannelAcceptanceFixture::new(ChannelAcceptanceConfig {
            owner_id: Uuid::new_v4(),
            device_id: Uuid::new_v4(),
            accepted_preview: preview,
            definitions: vec![],
            mode: ChannelModeResponse::default(),
        })
        .unwrap()
    }
    fn save(f: &mut ChannelAcceptanceFixture) -> ChannelDefinition {
        f.write(ChannelAcceptanceWriteRequest::Save(SaveChannelRequest {
            command_id: Uuid::new_v4(),
            preview_id: f.template.preview_id,
        }))
        .unwrap()
    }
    fn command(
        f: &ChannelAcceptanceFixture,
        command: ChannelCommand,
    ) -> ChannelCommandRequest {
        let id = match &command {
            ChannelCommand::Start { channel_id }
            | ChannelCommand::Resume { channel_id } => Some(*channel_id),
            _ => f.mode.mode.active_channel_id,
        };
        ChannelCommandRequest {
            command_id: Uuid::new_v4(),
            expected_mode_revision: f.mode.mode.revision,
            expected_session_revision: id
                .and_then(|id| {
                    f.mode.sessions.iter().find(|s| s.channel_id == id)
                })
                .map(|s| s.revision),
            expected_definition_revision: id
                .and_then(|id| f.definitions.iter().find(|d| d.id == id))
                .map(|d| d.revision),
            device_id: f.device_id,
            command,
        }
    }

    #[test]
    fn committed_loss_replays_before_expiry_availability_and_rejects_changed_payload()
     {
        let mut f = fixture();
        let request = ChannelAcceptanceWriteRequest::Save(SaveChannelRequest {
            command_id: Uuid::new_v4(),
            preview_id: f.template.preview_id,
        });
        f.lose_next_save_response = true;
        assert!(matches!(
            f.write(request.clone()),
            Err(ChannelWriteError::Unknown(_))
        ));
        let committed = f.definitions[0].clone();
        assert!(f.expire(f.template.preview_id));
        f.set_available(f.template.entries[0].media_id, false)
            .unwrap();
        assert_eq!(f.write(request.clone()).unwrap(), committed);
        assert_eq!(f.definitions.len(), 1);
        assert_eq!(f.mode.sessions.len(), 1);
        let ChannelAcceptanceWriteRequest::Save(mut changed) = request else {
            unreachable!()
        };
        changed.preview_id = Uuid::new_v4();
        assert!(matches!(
            f.write(ChannelAcceptanceWriteRequest::Save(changed)),
            Err(ChannelWriteError::Rejected { status: 409, .. })
        ));
        assert!(f.effects.is_empty());
    }

    #[test]
    fn uncommitted_rejection_requires_new_preview_and_does_not_mutate() {
        let mut f = fixture();
        let expired = f.template.preview_id;
        f.expire(expired);
        assert!(matches!(
            f.write(ChannelAcceptanceWriteRequest::Save(SaveChannelRequest {
                command_id: Uuid::new_v4(),
                preview_id: expired
            })),
            Err(ChannelWriteError::Rejected { .. })
        ));
        assert!(f.definitions.is_empty());
        assert!(f.mode.sessions.is_empty());
        let fresh = f.preview(f.template.request.clone()).unwrap();
        assert_ne!(fresh.preview_id, expired);
        assert_ne!(
            fresh.entries[0].occurrence_id,
            f.template.entries[0].occurrence_id
        );
        let definition = f
            .write(ChannelAcceptanceWriteRequest::Save(SaveChannelRequest {
                command_id: Uuid::new_v4(),
                preview_id: fresh.preview_id,
            }))
            .unwrap();
        assert_eq!(definition.preview, fresh);
        let mut outside = fresh.request;
        outside.source = ChannelSource::Manual {
            media_ids: vec![MediaID::Movie(MovieID(Uuid::new_v4()))],
        };
        assert!(f.preview(outside).is_err());
    }

    #[test]
    fn update_keeps_pinned_resume_and_only_reviewed_inactive_start_installs_revision()
     {
        let mut f = fixture();
        let definition = save(&mut f);
        f.command(command(
            &f,
            ChannelCommand::Start {
                channel_id: definition.id,
            },
        ))
        .unwrap();
        f.command(command(&f, ChannelCommand::Exit { observation: None }))
            .unwrap();
        let pinned = f.mode.sessions[0].lineup.clone();
        let mut request = f.template.request.clone();
        if let ChannelSource::Manual { media_ids } = &mut request.source {
            media_ids.reverse();
        }
        let fresh = f.preview(request).unwrap();
        let updated = f
            .write(ChannelAcceptanceWriteRequest::Update {
                id: definition.id,
                request: UpdateChannelRequest {
                    command_id: Uuid::new_v4(),
                    preview_id: fresh.preview_id,
                    expected_revision: definition.revision,
                },
            })
            .unwrap();
        assert_eq!(f.mode.sessions[0].lineup, pinned);
        f.command(command(
            &f,
            ChannelCommand::Resume {
                channel_id: definition.id,
            },
        ))
        .unwrap();
        assert_eq!(f.mode.sessions[0].lineup, pinned);
        f.command(command(&f, ChannelCommand::Exit { observation: None }))
            .unwrap();
        let before = f.mode.clone();
        let mut stale = command(
            &f,
            ChannelCommand::Start {
                channel_id: definition.id,
            },
        );
        stale.expected_definition_revision = Some(1);
        assert!(f.command(stale).is_err());
        assert_eq!(f.mode, before);
        f.command(command(
            &f,
            ChannelCommand::Start {
                channel_id: definition.id,
            },
        ))
        .unwrap();
        assert_eq!(
            f.mode.sessions[0].lineup.definition_revision,
            updated.revision
        );
        assert_eq!(f.mode.sessions[0].lineup.entries, fresh.entries);
    }

    #[test]
    fn unavailable_start_retains_ticket_without_load_or_invented_watch_and_fences_replay()
     {
        let mut f = fixture();
        let definition = save(&mut f);
        f.set_available(definition.preview.entries[0].media_id, false)
            .unwrap();
        let start = command(
            &f,
            ChannelCommand::Start {
                channel_id: definition.id,
            },
        );
        let response = f.command(start.clone()).unwrap();
        assert!(response.directive.is_none());
        let session = response.session.unwrap();
        assert_eq!(session.status, ChannelSessionStatus::NeedsAttention);
        let ticket = session.ticket.unwrap();
        f.command(start.clone()).unwrap();
        assert_eq!(f.effects.len(), 1);
        let next = f
            .command(command(
                &f,
                ChannelCommand::Advance {
                    ticket: ticket.clone(),
                    reason: ChannelAdvanceReason::Unavailable,
                    observation: None,
                },
            ))
            .unwrap();
        assert_ne!(next.directive.unwrap().occurrence_id, ticket.occurrence_id);
        assert!(f.effects.iter().all(|e| e.watch_observation.is_none()));
        assert!(f.command(start).is_err());
        let before = f.mode.clone();
        let mut wrong_device =
            command(&f, ChannelCommand::Exit { observation: None });
        wrong_device.device_id = Uuid::new_v4();
        assert!(f.command(wrong_device).is_err());
        assert_eq!(f.mode, before);
    }
}
