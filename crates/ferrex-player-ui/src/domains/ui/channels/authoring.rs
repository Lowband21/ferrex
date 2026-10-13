//! Immutable authoring write identity. Restoration and playback authority stay separate.
// The feature facade lives in desktop-owned leaves. The foundation still owns
// its ChannelsState/message/route/effect registration; this does not enable it.
#[path = "personal.rs"]
pub mod personal;
use super::*;
use ferrex_player_auth::AuthenticationFlow;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    epoch: Uuid,
    server: String,
    user: Option<Uuid>,
    authenticated: (bool, bool),
    api: usize,
    auth: usize,
}
impl Scope {
    pub fn capture(state: &State) -> Self {
        Self {
            epoch: state.domains.ui.state.channels.epoch,
            server: state.server_url.clone(),
            user: match &state.domains.auth.state.auth_flow {
                AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
                _ => None,
            },
            authenticated: (
                state.is_authenticated,
                state.domains.auth.state.is_authenticated,
            ),
            api: Arc::as_ptr(&state.api_service) as *const () as usize,
            auth: Arc::as_ptr(&state.domains.auth.state.auth_service)
                as *const () as usize,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    Create(SaveChannelRequest),
    Update(Uuid, UpdateChannelRequest),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Pending,
    Unknown,
    Verifying,
    ReadbackRequired,
}
#[derive(Debug, Clone)]
pub struct SaveAttempt {
    pub id: Uuid,
    pub scope: Scope,
    pub preview: ChannelPreview,
    pub payload: Payload,
    pub phase: Phase,
    pub returned: Option<ChannelDefinition>,
    pub draft_generation: Uuid,
    pub was_unknown: bool,
}
impl SaveAttempt {
    pub fn new(
        scope: Scope,
        preview: ChannelPreview,
        editing: Option<(Uuid, u64)>,
        command: Uuid,
        draft_generation: Uuid,
    ) -> Self {
        let payload = match editing {
            Some((id, expected_revision)) => Payload::Update(
                id,
                UpdateChannelRequest {
                    preview_id: preview.preview_id,
                    command_id: command,
                    expected_revision,
                },
            ),
            None => Payload::Create(SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: command,
            }),
        };
        Self {
            id: Uuid::new_v4(),
            scope,
            preview,
            payload,
            phase: Phase::Pending,
            returned: None,
            draft_generation,
            was_unknown: false,
        }
    }
    pub fn validate_returned(
        &self,
        definition: &ChannelDefinition,
    ) -> Result<(), String> {
        let expected_revision = match &self.payload {
            Payload::Create(_) => 1,
            Payload::Update(id, request) => {
                if definition.id != *id {
                    return Err(
                        "Save returned a different channel identity".into()
                    );
                }
                request
                    .expected_revision
                    .checked_add(1)
                    .ok_or("Invalid channel revision")?
            }
        };
        if definition.id.is_nil()
            || definition.archived
            || definition.schema_version != self.preview.schema_version
            || definition.revision != expected_revision
            || definition.preview != self.preview
        {
            return Err("Save response does not match the accepted preview and revision".into());
        }
        Ok(())
    }
    pub fn verify(
        &self,
        definitions: &[ChannelDefinition],
        mode: &ChannelModeResponse,
    ) -> Result<(), String> {
        let returned =
            self.returned.as_ref().ok_or("Save identity is not known")?;
        self.validate_returned(returned)?;
        let current = definitions
            .iter()
            .find(|d| d.id == returned.id)
            .ok_or("Saved channel was not found during readback")?;
        if current != returned {
            return Err("Save returned a committed revision, but the current definition differs. Reload and review before starting.".into());
        }
        let session = mode
            .sessions
            .iter()
            .find(|s| s.channel_id == returned.id)
            .ok_or("Saved session was not found during readback")?;
        let hash = ferrex_core::application::channels::channel_lineup_hash(
            &session.lineup.entries,
        )
        .map_err(|e| e.to_string())?;
        if session.id.is_nil() || session.lineup.content_hash != hash {
            return Err(
                "Saved session lineup hash does not match its entries".into()
            );
        }
        if matches!(self.payload, Payload::Create(_)) {
            if session.lineup.definition_revision != returned.revision
                || session.lineup.entries != self.preview.entries
                || session.status != ChannelSessionStatus::Paused
                || session.has_started
                || session.ticket.is_some()
                || session.cursor != 0
                || session.position_ms
                    != self
                        .preview
                        .entries
                        .first()
                        .map_or(0, |e| e.resume_position_ms)
                || mode.mode.active_channel_id == Some(returned.id)
            {
                return Err("Channel was saved, but its session is no longer the accepted stopped lineup. Review before starting.".into());
            }
        }
        // Update intentionally retains the prior pinned session, including active playback.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::application::channels::new_channel_session;
    use ferrex_model::MovieID;
    use ferrex_player_api::testing::TestApiService;

    fn fixture() -> (State, ChannelDefinition, ChannelModeResponse) {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let library = LibraryId(Uuid::new_v4());
        let media = MediaID::Movie(MovieID(Uuid::new_v4()));
        let draft = ChannelDraft {
            editing: None,
            title: "Accepted channel".into(),
            library_id: library,
            additional_library_ids: vec![],
            manual: true,
            items: vec![(media, "Movie".into())],
            genre: String::new(),
            max_runtime: String::new(),
            filter_title: String::new(),
            policy: ChannelPolicy::default(),
            original_source: None,
        };
        let preview = ChannelPreview {
            collection_source: None,
            preview_id: Uuid::new_v4(),
            schema_version: CHANNEL_SCHEMA_VERSION,
            expires_at: 1,
            content_hash: "accepted-content".into(),
            request: draft.request().unwrap(),
            entries: vec![ChannelEntry {
                occurrence_id: Uuid::new_v4(),
                media_id: media,
                source_media_id: media,
                title: "Movie".into(),
                duration_ms: None,
                resume_position_ms: 42_000,
                locked: true,
            }],
            warnings: vec![],
            authoring_provenance: None,
        };
        state.domains.ui.state.channels = ChannelsState {
            epoch: Uuid::new_v4(),
            server_url: Some(state.server_url.clone()),
            draft: Some(draft),
            preview: Some(preview.clone()),
            ..Default::default()
        };
        let definition = ChannelDefinition {
            collection_source_state: None,
            id: Uuid::new_v4(),
            schema_version: CHANNEL_SCHEMA_VERSION,
            revision: 1,
            preview,
            archived: false,
        };
        let mode = ChannelModeResponse {
            mode: ChannelMode::default(),
            sessions: vec![new_channel_session(&definition)],
        };
        (state, definition, mode)
    }
    fn pending(state: &mut State) -> SaveAttempt {
        update(state, ChannelsMessage::Save);
        state
            .domains
            .ui
            .state
            .channels
            .save_attempt
            .clone()
            .unwrap()
    }

    #[tokio::test]
    async fn pending_and_unknown_save_reject_queued_draft_mutations_and_keep_receipt()
     {
        let (mut state, _, _) = fixture();
        let attempt = pending(&mut state);
        let original = state
            .domains
            .ui
            .state
            .channels
            .draft
            .as_ref()
            .unwrap()
            .request()
            .unwrap();
        for message in [
            ChannelsMessage::Title("New title".into()),
            ChannelsMessage::Genre("Comedy".into()),
            ChannelsMessage::Library(LibraryId(Uuid::new_v4())),
            ChannelsMessage::Manual(false),
            ChannelsMessage::Cancel,
            ChannelsMessage::New(LibraryId(Uuid::new_v4())),
        ] {
            update(&mut state, message);
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .draft
                    .as_ref()
                    .unwrap()
                    .request()
                    .unwrap(),
                original
            );
        }
        update(
            &mut state,
            ChannelsMessage::Saved(
                attempt.id,
                Err(ferrex_player_api::channels::ChannelWriteError::Unknown(
                    "connection lost".into(),
                )),
            ),
        );
        update(
            &mut state,
            ChannelsMessage::Title("Unknown write cannot be replaced".into()),
        );
        let s = &state.domains.ui.state.channels;
        assert_eq!(s.save_attempt.as_ref().unwrap().payload, attempt.payload);
        assert_eq!(s.save_attempt.as_ref().unwrap().phase, Phase::Unknown);
        assert_eq!(s.draft.as_ref().unwrap().request().unwrap(), original);
    }

    #[tokio::test]
    async fn exact_retry_then_readonly_verification_and_late_success_cannot_erase_new_draft()
     {
        let (mut state, definition, mode) = fixture();
        let attempt = pending(&mut state);
        update(
            &mut state,
            ChannelsMessage::Saved(
                attempt.id,
                Err(ferrex_player_api::channels::ChannelWriteError::Unknown(
                    "lost response".into(),
                )),
            ),
        );
        update(&mut state, ChannelsMessage::Save);
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .save_attempt
                .as_ref()
                .unwrap()
                .payload,
            attempt.payload
        );
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition.clone())),
        );
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Err("readback offline".into()),
            ),
        );
        update(&mut state, ChannelsMessage::Save);
        let retry = state
            .domains
            .ui
            .state
            .channels
            .save_attempt
            .as_ref()
            .unwrap();
        assert_eq!(retry.phase, Phase::Verifying);
        assert_eq!(retry.returned.as_ref(), Some(&definition));
        assert_eq!(retry.payload, attempt.payload);
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Ok((vec![definition.clone()], mode)),
            ),
        );
        assert!(state.domains.ui.state.channels.save_attempt.is_none());
        update(&mut state, ChannelsMessage::New(LibraryId(Uuid::new_v4())));
        update(&mut state, ChannelsMessage::Title("A newer draft".into()));
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition)),
        );
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .draft
                .as_ref()
                .unwrap()
                .title,
            "A newer draft"
        );
    }

    #[tokio::test]
    async fn mismatched_readback_retains_attempt_and_draft_without_calling_it_saved()
     {
        let (mut state, definition, mut mode) = fixture();
        let attempt = pending(&mut state);
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition.clone())),
        );
        mode.sessions[0].lineup.entries[0].media_id =
            MediaID::Movie(MovieID(Uuid::new_v4()));
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Ok((vec![definition], mode)),
            ),
        );
        let s = &state.domains.ui.state.channels;
        assert_eq!(
            s.save_attempt.as_ref().unwrap().phase,
            Phase::ReadbackRequired
        );
        assert!(s.draft.is_some());
        assert!(s.selected.is_none());
        assert!(s.error.is_some());
    }

    #[tokio::test]
    async fn account_api_and_epoch_changes_reject_old_completion_and_clear_old_authority()
     {
        for boundary in 0..3 {
            let (mut state, definition, _) = fixture();
            let attempt = pending(&mut state);
            let epoch = state.domains.ui.state.channels.epoch;
            match boundary {
                0 => {
                    state.api_service =
                        Arc::new(TestApiService::new("http://127.0.0.1:9"))
                }
                1 => state.is_authenticated = true,
                _ => {
                    state.domains.ui.state.channels = ChannelsState {
                        epoch: Uuid::new_v4(),
                        server_url: Some(state.server_url.clone()),
                        ..Default::default()
                    }
                }
            }
            update(
                &mut state,
                ChannelsMessage::Scoped(
                    epoch,
                    Box::new(ChannelsMessage::Saved(
                        attempt.id,
                        Ok(definition),
                    )),
                ),
            );
            let s = &state.domains.ui.state.channels;
            assert!(s.save_attempt.is_none());
            assert!(s.draft.is_none());
            assert!(s.selected.is_none());
        }
    }

    #[tokio::test]
    async fn obsolete_preview_and_archive_completions_do_not_clear_newer_authoring()
     {
        let (mut state, definition, _) = fixture();
        let s = &mut state.domains.ui.state.channels;
        s.preview_request = Some(Uuid::new_v4());
        s.busy = true;
        update(
            &mut state,
            ChannelsMessage::Previewed(
                Uuid::new_v4(),
                Ok(definition.preview.clone()),
            ),
        );
        assert!(state.domains.ui.state.channels.busy);
        state.domains.ui.state.channels.archive_request = Some(definition.id);
        update(
            &mut state,
            ChannelsMessage::Archived(definition.id, Ok(definition)),
        );
        assert!(
            state.domains.ui.state.channels.draft.is_some(),
            "Archive must not complete an authoring Save"
        );
        assert!(state.domains.ui.state.channels.preview.is_some());
    }

    #[tokio::test]
    async fn update_readback_keeps_old_pinned_session_and_start_requires_inactive_paused_or_exhausted()
     {
        let (mut state, mut definition, mode) = fixture();
        let old_session = mode.sessions[0].clone();
        state
            .domains
            .ui
            .state
            .channels
            .draft
            .as_mut()
            .unwrap()
            .editing = Some((definition.id, 1));
        definition.revision = 2;
        let attempt = pending(&mut state);
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition.clone())),
        );
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Ok((vec![definition.clone()], mode)),
            ),
        );
        let s = &state.domains.ui.state.channels;
        assert!(s.save_attempt.is_none());
        assert_eq!(s.mode.sessions[0], old_session);
        assert!(can_install_definition(s, &definition));
        state.domains.ui.state.channels.mode.mode.active_channel_id =
            Some(definition.id);
        update(&mut state, ChannelsMessage::Start);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        assert!(state.domains.ui.state.channels.error.is_some());
        state.domains.ui.state.channels.mode.mode.active_channel_id = None;
        state.domains.ui.state.channels.mode.sessions[0].status =
            ChannelSessionStatus::NeedsAttention;
        update(&mut state, ChannelsMessage::Start);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        state.domains.ui.state.channels.mode.sessions[0].status =
            ChannelSessionStatus::Exhausted;
        assert!(can_install_definition(
            &state.domains.ui.state.channels,
            &definition
        ));
    }
    #[tokio::test]
    async fn definite_initial_rejection_allows_repreview_but_unknown_retry_retains_original_and_newer_draft()
     {
        for status in [400, 409, 410, 422] {
            let (mut state, _, _) = fixture();
            let attempt = pending(&mut state);
            update(&mut state, ChannelsMessage::Saved(attempt.id, Err(ferrex_player_api::channels::ChannelWriteError::Rejected { status, detail: "review preview".into() })));
            assert!(state.domains.ui.state.channels.save_attempt.is_none());
            assert!(state.domains.ui.state.channels.preview.is_none());
            update(&mut state, ChannelsMessage::Save);
            assert!(
                state.domains.ui.state.channels.save_attempt.is_none(),
                "Rejected preview cannot authorize a new command before Preview"
            );
            update(
                &mut state,
                ChannelsMessage::Title("Corrected draft".into()),
            );
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .draft
                    .as_ref()
                    .unwrap()
                    .title,
                "Corrected draft"
            );
        }
        let (mut state, definition, mode) = fixture();
        let attempt = pending(&mut state);
        update(
            &mut state,
            ChannelsMessage::Saved(
                attempt.id,
                Err(ferrex_player_api::channels::ChannelWriteError::Unknown(
                    "timeout".into(),
                )),
            ),
        );
        update(&mut state, ChannelsMessage::Save);
        update(
            &mut state,
            ChannelsMessage::Saved(
                attempt.id,
                Err(ferrex_player_api::channels::ChannelWriteError::Rejected {
                    status: 409,
                    detail: "latest retry rejected".into(),
                }),
            ),
        );
        assert!(state.domains.ui.state.channels.save_attempt.is_none());
        assert_eq!(
            state.domains.ui.state.channels.unresolved_saves[0].payload,
            attempt.payload
        );
        update(&mut state, ChannelsMessage::New(LibraryId(Uuid::new_v4())));
        update(
            &mut state,
            ChannelsMessage::Title("A separate newer draft".into()),
        );
        let mut newer_preview = definition.preview.clone();
        newer_preview.preview_id = Uuid::new_v4();
        state.domains.ui.state.channels.preview = Some(newer_preview.clone());
        update(&mut state, ChannelsMessage::RetryRetainedSave(attempt.id));
        update(
            &mut state,
            ChannelsMessage::Saved(
                attempt.id,
                Err(ferrex_player_api::channels::ChannelWriteError::Rejected {
                    status: 410,
                    detail: "old preview expired".into(),
                }),
            ),
        );
        assert_eq!(
            state.domains.ui.state.channels.preview.as_ref(),
            Some(&newer_preview)
        );
        state.domains.ui.state.channels.upcoming =
            Some(UpcomingDraft::new(&mode.sessions[0]));
        let retained_upcoming = state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .id;
        update(&mut state, ChannelsMessage::RetryRetainedSave(attempt.id));
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .save_attempt
                .as_ref()
                .unwrap()
                .payload,
            attempt.payload
        );
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition.clone())),
        );
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Ok((vec![definition], mode)),
            ),
        );
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .draft
                .as_ref()
                .unwrap()
                .title,
            "A separate newer draft"
        );
        assert!(state.domains.ui.state.channels.selected.is_none());
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .upcoming
                .as_ref()
                .unwrap()
                .id,
            retained_upcoming
        );
    }

    #[tokio::test]
    async fn changed_readback_can_review_current_channel_without_claiming_exact_preview_or_erasing_newer_draft()
     {
        let (mut state, definition, mode) = fixture();
        let attempt = pending(&mut state);
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition.clone())),
        );
        let mut current = definition.clone();
        current.revision += 1;
        current.preview.request.title = "A newer saved revision".into();
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Ok((vec![current.clone()], mode.clone())),
            ),
        );
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .save_attempt
                .as_ref()
                .unwrap()
                .phase,
            Phase::ReadbackRequired
        );
        // A retained recovery may coexist with a newer draft; receipt identity does not own it.
        state.domains.ui.state.channels.draft_generation = Uuid::new_v4();
        state
            .domains
            .ui
            .state
            .channels
            .draft
            .as_mut()
            .unwrap()
            .title = "Keep my new draft".into();
        update(&mut state, ChannelsMessage::ReviewSaved);
        update(
            &mut state,
            ChannelsMessage::SaveReviewed(
                attempt.id,
                Ok((vec![current.clone()], mode)),
            ),
        );
        let s = &state.domains.ui.state.channels;
        assert!(s.save_attempt.is_none());
        assert_eq!(s.last_saved_definition.as_ref(), Some(&definition));
        assert_eq!(s.definitions[0], current);
        assert_eq!(s.draft.as_ref().unwrap().title, "Keep my new draft");
        assert!(s.runtime_notice.as_ref().unwrap().contains("may differ"));
    }
    #[tokio::test]
    async fn header_refresh_and_delayed_old_list_cannot_erase_verified_save_or_release_busy()
     {
        let (mut state, definition, mode) = fixture();
        let attempt = pending(&mut state);
        update(&mut state, ChannelsMessage::Open);
        assert!(
            state.domains.ui.state.channels.refresh_request.is_none(),
            "Header may navigate but cannot start competing authoring read"
        );
        assert!(state.domains.ui.state.channels.busy);
        let old_read = Uuid::new_v4();
        update(
            &mut state,
            ChannelsMessage::Loaded(
                old_read,
                Ok((vec![], ChannelModeResponse::default(), Uuid::new_v4())),
            ),
        );
        assert!(state.domains.ui.state.channels.busy);
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition.clone())),
        );
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Ok((vec![definition.clone()], mode)),
            ),
        );
        update(
            &mut state,
            ChannelsMessage::Loaded(
                old_read,
                Ok((vec![], ChannelModeResponse::default(), Uuid::new_v4())),
            ),
        );
        assert_eq!(
            state.domains.ui.state.channels.definitions,
            vec![definition]
        );
        assert!(state.domains.ui.state.channels.selected.is_some());
        // Two ordinary header refreshes have independent identities; the superseded one cannot clear busy.
        update(&mut state, ChannelsMessage::Refresh);
        let first = state.domains.ui.state.channels.refresh_request.unwrap();
        update(&mut state, ChannelsMessage::Refresh);
        let second = state.domains.ui.state.channels.refresh_request.unwrap();
        assert_ne!(first, second);
        update(
            &mut state,
            ChannelsMessage::Loaded(
                first,
                Ok((vec![], ChannelModeResponse::default(), Uuid::new_v4())),
            ),
        );
        assert!(state.domains.ui.state.channels.busy);
        assert_eq!(
            state.domains.ui.state.channels.refresh_request,
            Some(second)
        );
    }
}

pub fn changes_authoring(message: &ChannelsMessage) -> bool {
    matches!(
        message,
        ChannelsMessage::Select(_)
            | ChannelsMessage::New(_)
            | ChannelsMessage::Edit
            | ChannelsMessage::EditDraft
            | ChannelsMessage::Cancel
            | ChannelsMessage::Title(_)
            | ChannelsMessage::Genre(_)
            | ChannelsMessage::Runtime(_)
            | ChannelsMessage::FilterTitle(_)
            | ChannelsMessage::Manual(_)
            | ChannelsMessage::Library(_)
            | ChannelsMessage::AllLibraries(_)
            | ChannelsMessage::Add(_)
            | ChannelsMessage::Remove(_)
            | ChannelsMessage::Move(..)
            | ChannelsMessage::Preview
            | ChannelsMessage::SearchText(_)
            | ChannelsMessage::Search
    )
}
pub fn can_install_definition(
    s: &ChannelsState,
    definition: &ChannelDefinition,
) -> bool {
    s.mode.mode.active_channel_id.is_none()
        && s.mode
            .sessions
            .iter()
            .find(|session| session.channel_id == definition.id)
            .is_some_and(|session| {
                matches!(
                    session.status,
                    ChannelSessionStatus::Paused
                        | ChannelSessionStatus::Exhausted
                )
            })
}
