//! Immutable authoring write identity. Restoration and playback authority stay separate.
// The feature facade lives in desktop-owned leaves. The foundation still owns
// its ChannelsState/message/route/effect registration; this does not enable it.
#[path = "personal.rs"]
pub mod personal;
use super::*;
use ferrex_player_auth::AuthenticationFlow;
use std::sync::Arc;

// Both kinds use the UTF-8 length of the name sent to the server.
pub(super) const TITLE_MAX_BYTES: usize = 200;
pub(super) const SHORTEN_TITLE: &str = "Choose a shorter channel name.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    epoch: Uuid,
    server: String,
    pub(super) user: Option<Uuid>,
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
impl ChannelsState {
    /// An earlier save can still need verification after the editable draft
    /// was discarded. Its own immutable preview is enough to render review.
    pub(crate) fn lineup_form_open(&self) -> bool {
        self.draft.is_some() || self.save_attempt.is_some()
    }

    pub(crate) fn has_lineup_changes(&self) -> bool {
        self.lineup_form_open() || self.upcoming.is_some()
    }

    pub(super) fn saved_status(
        &self,
        definition: &ChannelDefinition,
        status: &str,
    ) -> String {
        if self.last_saved_definition.as_ref() == Some(definition)
            && self.runtime_notice.is_none()
        {
            format!("Lineup saved · {status}")
        } else {
            status.to_owned()
        }
    }

    pub(super) fn reviewing_update(&self) -> bool {
        match &self.save_attempt {
            Some(save) => matches!(save.payload, Payload::Update(..)),
            None => self.draft.as_ref().is_some_and(|d| d.editing.is_some()),
        }
    }

    pub(crate) fn review_preview(&self) -> Option<&ChannelPreview> {
        self.save_attempt
            .as_ref()
            .map(|s| &s.preview)
            .or_else(|| self.draft.as_ref().and(self.preview.as_ref()))
    }

    pub(crate) fn guide_save_checks(
        &self,
    ) -> impl Iterator<Item = &SaveAttempt> {
        self.unresolved_saves.iter().filter(|save| {
            !self.has_lineup_changes()
                && self.authoring_scope.as_ref() == Some(&save.scope)
        })
    }

    /// Read-only until the viewer explicitly retries or verifies that save.
    pub(super) fn open_save_check(&mut self, scope: &Scope, id: Uuid) -> bool {
        if self.busy
            || self.has_lineup_changes()
            || self.commands.pending.is_some()
            || self.authoring_scope.as_ref() != Some(scope)
        {
            return false;
        }
        let Some(index) = self.unresolved_saves.iter().position(|a| {
            a.scope == *scope
                && a.id == id
                && matches!(a.phase, Phase::Unknown | Phase::ReadbackRequired)
        }) else {
            return false;
        };
        self.begin_editor();
        self.save_attempt = Some(self.unresolved_saves.remove(index));
        self.open_lineup();
        true
    }

    /// Closing a separate review returns the exact save to the guide.
    /// A live request or a save tied to an open draft keeps its original owner.
    pub(super) fn close_save_check(&mut self) {
        if !self.busy
            && let Some(attempt) = self.save_attempt.take_if(|a| {
                (self.draft.is_none()
                    || self.draft_generation != a.draft_generation)
                    && matches!(
                        a.phase,
                        Phase::Unknown | Phase::ReadbackRequired
                    )
            })
        {
            self.unresolved_saves.push(attempt);
            self.error = None;
        }
    }
}

impl SaveAttempt {
    /// A result may finish the original editor or an explicit standalone
    /// review. It must never replace a different draft or its selection.
    pub(super) fn owns_review(&self, state: &ChannelsState) -> bool {
        self.draft_generation == state.draft_generation
            || (state.personal_finite
                && state.draft.is_none()
                && state.upcoming.is_none())
    }

    pub(super) fn retry_label(&self) -> &'static str {
        if self.returned.is_some() {
            "Verify saved channel"
        } else {
            "Retry save"
        }
    }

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
                        "The server replied about another channel.".into()
                    );
                }
                request
                    .expected_revision
                    .checked_add(1)
                    .ok_or("Couldn’t check the channel version.")?
            }
        };
        if definition.id.is_nil()
            || definition.archived
            || definition.schema_version != self.preview.schema_version
            || definition.revision != expected_revision
            || definition.preview != self.preview
        {
            return Err(
                "The saved channel differs from the lineup you reviewed."
                    .into(),
            );
        }
        Ok(())
    }
    pub fn verify(
        &self,
        definitions: &[ChannelDefinition],
        mode: &ChannelModeResponse,
    ) -> Result<(), String> {
        let returned = self
            .returned
            .as_ref()
            .ok_or("The server hasn’t confirmed which channel it saved.")?;
        self.validate_returned(returned)?;
        let current = definitions
            .iter()
            .find(|d| d.id == returned.id)
            .ok_or("Couldn’t find the saved channel. Verify the save again.")?;
        if current != returned {
            return Err("This channel changed after you saved. Review the current channel before you play it.".into());
        }
        let session = mode
            .sessions
            .iter()
            .find(|s| s.channel_id == returned.id)
            .ok_or("Couldn’t find the play order for this channel. Verify the save again.")?;
        let hash = ferrex_core::application::channels::channel_lineup_hash(
            &session.lineup.entries,
        )
        .map_err(|_| "Couldn’t check the saved play order.")?;
        if session.id.is_nil() || session.lineup.content_hash != hash {
            return Err(
                "The saved play order couldn’t be verified. Check it again before playing.".into()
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
                return Err("This channel has started or changed since you saved. Review the current channel before playing.".into());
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
            item_libraries: [(media, library)].into(),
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
            expires_at: i64::MAX,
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
    #[tokio::test]
    async fn the_name_limit_counts_the_trimmed_bytes_we_send_without_truncating_the_draft()
     {
        let (mut state, _, _) = fixture();
        let name = "🍿".repeat(50);
        update(&mut state, ChannelsMessage::Title(format!("  {name}   ")));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert_eq!(draft.request().unwrap().title, name);
        let too_long = format!("{name}a");
        update(&mut state, ChannelsMessage::Title(too_long.clone()));
        update(&mut state, ChannelsMessage::Preview);
        let s = &state.domains.ui.state.channels;
        assert!(s.preview_request.is_none() && !s.busy);
        assert_eq!(s.draft.as_ref().unwrap().title, too_long);
        assert_eq!(s.draft.as_ref().unwrap().hint(), s.error);
        assert!(s.error.is_some());
    }

    #[tokio::test]
    async fn rechecking_an_accepted_selection_keeps_required_sources_and_exact_revision()
     {
        let (mut state, mut definition, _) = fixture();
        let s = &mut state.domains.ui.state.channels;
        definition.preview.request.source = ChannelSource::Proposal {
            proposal_id: Uuid::new_v4(),
        };
        definition.preview.authoring_provenance =
            Some(serde_json::json!({"selection": "v1"}));
        s.definitions = vec![definition.clone()];
        let mut draft = s.draft.clone().unwrap();
        draft.editing = Some((definition.id, definition.revision));
        draft.original_source = Some(definition.preview.request.source.clone());
        let mut refreshed = definition.preview.clone();
        refreshed.request.title = "Rename".into();
        refreshed.entries[0].occurrence_id = Uuid::new_v4();
        assert!(s.matches_programming(&draft, &refreshed));
        refreshed.entries[0].locked = false;
        assert!(!s.matches_programming(&draft, &refreshed));
        refreshed.entries[0].locked = true;
        let removed = refreshed.authoring_provenance.take();
        assert!(!s.matches_programming(&draft, &refreshed));
        refreshed.authoring_provenance = removed;
        s.definitions[0].revision += 1;
        assert!(!s.matches_programming(&draft, &refreshed));
    }

    #[tokio::test]
    async fn changing_one_simple_rule_keeps_its_siblings_and_opaque_sources_need_explicit_replacement()
     {
        let (mut state, mut definition, _) = fixture();
        let mut filter = state
            .domains
            .ui
            .state
            .channels
            .draft
            .as_ref()
            .unwrap()
            .clone();
        filter.manual = false;
        filter.genre = "Comedy".into();
        filter.max_runtime = "90".into();
        filter.filter_title = "Coast".into();
        definition.preview.request = filter.request().unwrap();
        let s = &mut state.domains.ui.state.channels;
        s.selected = Some(definition.id);
        s.definitions = vec![definition.clone()];
        s.draft = None;
        update(&mut state, ChannelsMessage::Edit);
        update(&mut state, ChannelsMessage::Runtime("80".into()));
        filter.max_runtime = "80".into();
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .draft
                .as_ref()
                .unwrap()
                .request(),
            filter.request()
        );
        let proposal = ChannelSource::Proposal {
            proposal_id: Uuid::new_v4(),
        };
        definition.preview.request.source = proposal.clone();
        let s = &mut state.domains.ui.state.channels;
        s.definitions = vec![definition];
        s.draft = None;
        update(&mut state, ChannelsMessage::Edit);
        update(&mut state, ChannelsMessage::Manual(true));
        update(&mut state, ChannelsMessage::Genre("Ignored".into()));
        update(&mut state, ChannelsMessage::Title("Renamed".into()));
        let s = &state.domains.ui.state.channels;
        let kept = s.draft.as_ref().unwrap().request().unwrap();
        assert_eq!(kept.title, "Renamed");
        assert_eq!(kept.source, proposal);
        update(
            &mut state,
            ChannelsMessage::Lineup(lineup::Action::AskToReplace),
        );
        let token = state.domains.ui.state.channels.draft_generation;
        update(
            &mut state,
            ChannelsMessage::Lineup(lineup::Action::Confirm(
                token,
                lineup::Intent::ReplaceSource,
            )),
        );
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .draft
                .as_ref()
                .unwrap()
                .manual
        );
        update(
            &mut state,
            ChannelsMessage::Lineup(lineup::Action::RestoreSource),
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
                .request()
                .unwrap(),
            kept
        );
    }

    #[tokio::test]
    async fn changing_library_scope_keeps_picks_and_query_but_invalidates_inflight_search()
     {
        let (mut state, definition, _) = fixture();
        let original = definition.preview.request.library_id;
        let library = LibraryId(Uuid::new_v4());
        let row = state
            .domains
            .ui
            .state
            .channels
            .draft
            .as_ref()
            .unwrap()
            .items
            .clone();
        let old = Uuid::new_v4();
        update(&mut state, ChannelsMessage::SearchText("River".into()));
        state.domains.ui.state.channels.lineup.search = Some(old);
        update(&mut state, ChannelsMessage::Library(library));
        let s = &state.domains.ui.state.channels;
        assert_eq!(
            s.draft.as_ref().unwrap().libraries().collect::<Vec<_>>(),
            vec![original, library]
        );
        assert!(s.preview.is_none());
        update(
            &mut state,
            ChannelsMessage::SearchLoaded(old, Err("No matches".into())),
        );
        update(&mut state, ChannelsMessage::Library(original));
        update(&mut state, ChannelsMessage::Library(library));
        let s = &state.domains.ui.state.channels;
        assert_eq!(s.picker_query, "River");
        assert!(s.error.is_none() && s.lineup.search.is_none());
        let draft = s.draft.as_ref().unwrap();
        assert_eq!(draft.items, row);
        assert_eq!(draft.libraries().collect::<Vec<_>>(), vec![library]);
        assert_eq!(draft.missing_library(row[0].0), Some(original));
        assert!(draft.hint().unwrap().contains("Pick 1"));
        update(&mut state, ChannelsMessage::Preview);
        let s = &state.domains.ui.state.channels;
        assert!(!s.busy && s.preview_request.is_none());
        update(&mut state, ChannelsMessage::Manual(false));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert!(draft.request().is_ok());
        assert_eq!(draft.missing_library(row[0].0), None);
        update(&mut state, ChannelsMessage::Manual(true));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert!(draft.request().is_err());
        update(&mut state, ChannelsMessage::Library(original));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert!(draft.request().is_ok());
        assert_eq!(draft.items, row);
    }

    #[tokio::test]
    async fn order_changes_keep_the_library_of_saved_and_new_titles() {
        let (mut state, definition, _) = fixture();
        let original = definition.preview.request.library_id;
        let first = definition.preview.entries[0].media_id;
        let other = LibraryId(Uuid::new_v4());
        let second = MediaID::Movie(MovieID(Uuid::new_v4()));
        let s = &mut state.domains.ui.state.channels;
        s.draft = None;
        s.preview = None;
        s.selected = Some(definition.id);
        s.definitions.push(definition);
        update(&mut state, ChannelsMessage::Edit);
        update(&mut state, ChannelsMessage::Library(other));
        update(&mut state, ChannelsMessage::Library(original));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        // The saved source remains verbatim up to the first content edit.
        assert!(draft.original_source.is_some());
        assert_eq!(draft.missing_library(first), Some(original));
        assert!(draft.request().is_err());
        let item = CollectionPickerItem {
            media_id: second,
            title: "New movie".into(),
            subtitle: None,
            media_kind: CollectionMediaKind::Movie,
            library_id: Some(other),
        };
        state
            .domains
            .ui
            .state
            .channels
            .picker_results
            .push(item.clone());
        update(&mut state, ChannelsMessage::Add(item));
        update(&mut state, ChannelsMessage::Move(1, true));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert_eq!(draft.items[0].0, second);
        assert!(draft.hint().unwrap().contains("Pick 2"));
        update(
            &mut state,
            ChannelsMessage::AllLibraries(vec![original, other]),
        );
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert_eq!(
            draft.request().unwrap().source,
            ChannelSource::Manual {
                media_ids: vec![second, first]
            }
        );
        update(&mut state, ChannelsMessage::Library(other));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert_eq!(draft.missing_library(second), Some(other));
        update(&mut state, ChannelsMessage::Remove(0));
        let draft = state.domains.ui.state.channels.draft.as_ref().unwrap();
        assert!(!draft.item_libraries.contains_key(&second));
        assert_eq!(
            draft.request().unwrap().source,
            ChannelSource::Manual {
                media_ids: vec![first]
            }
        );
    }

    #[tokio::test]
    async fn an_old_move_request_cannot_take_over_another_selection() {
        let (mut state, mut definition, _) = fixture();
        let channel = definition.id;
        let refused = Uuid::new_v4();
        let s = &mut state.domains.ui.state.channels;
        s.takeover_offer = Some((channel, refused));
        s.personal_finite = true;
        s.draft = None;
        s.available = true;
        s.device_id = Uuid::new_v4();
        s.selected = Some(channel);
        s.definitions.push(definition.clone());
        let command = lineup::takeover(s).unwrap();
        definition.id = Uuid::new_v4();
        s.selected = Some(definition.id);
        s.definitions.push(definition);
        assert!(lineup::takeover(s).is_none());
        state.domains.ui.state.view = ViewState::Channels;
        update(&mut state, command);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
    }

    #[tokio::test]
    async fn late_picker_answers_and_stale_discard_do_not_change_another_draft()
    {
        let (mut state, _, _) = fixture();
        let old = Uuid::new_v4();
        state.domains.ui.state.channels.lineup.search = Some(old);
        update(&mut state, ChannelsMessage::SearchText("River".into()));
        update(
            &mut state,
            ChannelsMessage::SearchLoaded(old, Err("Late failure".into())),
        );
        assert!(state.domains.ui.state.channels.error.is_none());
        update(&mut state, ChannelsMessage::Cancel);
        let original = state.domains.ui.state.channels.draft_generation;
        update(&mut state, ChannelsMessage::Lineup(lineup::Action::Keep));
        update(&mut state, ChannelsMessage::Title("Kept".into()));
        update(&mut state, ChannelsMessage::Select(Uuid::new_v4()));
        update(&mut state, ChannelsMessage::Cancel);
        update(
            &mut state,
            ChannelsMessage::Lineup(lineup::Action::Confirm(
                original,
                lineup::Intent::Discard,
            )),
        );
        let s = &state.domains.ui.state.channels;
        assert_eq!(s.draft.as_ref().unwrap().title, "Kept");
        let latest = s.draft_generation;
        update(
            &mut state,
            ChannelsMessage::Lineup(lineup::Action::Confirm(
                latest,
                lineup::Intent::Discard,
            )),
        );
        assert!(state.domains.ui.state.channels.draft.is_none());
        assert!(state.domains.ui.state.channels.save_attempt.is_none());
    }

    #[tokio::test]
    async fn expired_review_blocks_a_new_save_but_keeps_its_draft_and_allows_receipt_recovery()
     {
        let (mut state, _, _) = fixture();
        state
            .domains
            .ui
            .state
            .channels
            .preview
            .as_mut()
            .unwrap()
            .expires_at = 1;
        update(&mut state, ChannelsMessage::Save);
        let s = &mut state.domains.ui.state.channels;
        assert!(s.save_attempt.is_none() && s.save_command_id.is_none());
        assert!(s.draft.is_some());
        s.preview.as_mut().unwrap().expires_at = i64::MAX;
        let sent = pending(&mut state);
        let s = &mut state.domains.ui.state.channels;
        s.preview.as_mut().unwrap().expires_at = 1;
        let attempt = s.save_attempt.as_mut().unwrap();
        attempt.phase = Phase::Unknown;
        s.busy = false;
        update(&mut state, ChannelsMessage::Save);
        let retry = state
            .domains
            .ui
            .state
            .channels
            .save_attempt
            .as_ref()
            .unwrap();
        assert_eq!(retry.id, sent.id);
        assert_eq!(retry.phase, Phase::Pending);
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
    async fn only_the_original_account_can_reopen_a_parked_verification_and_it_never_saves_twice()
     {
        let (mut state, definition, mode) = fixture();
        let attempt = pending(&mut state);
        update(
            &mut state,
            ChannelsMessage::Saved(attempt.id, Ok(definition.clone())),
        );
        update(
            &mut state,
            ChannelsMessage::SaveVerified(attempt.id, Err("offline".into())),
        );
        let s = &mut state.domains.ui.state.channels;
        s.close_save_check();
        assert!(
            s.unresolved_saves.is_empty(),
            "the current draft still owns this save"
        );
        s.draft = None;
        s.preview = None;
        s.draft_generation = Uuid::new_v4();
        s.close_save_check();
        let mut other = attempt.scope.clone();
        other.epoch = Uuid::new_v4();
        assert!(!s.open_save_check(&other, attempt.id));
        assert!(!s.open_save_check(&attempt.scope, Uuid::new_v4()));
        assert_eq!(s.guide_save_checks().count(), 1);
        assert!(s.open_save_check(&attempt.scope, attempt.id));
        assert_eq!(s.review_preview(), Some(&attempt.preview));
        assert!(s.commands.pending.is_none() && !s.busy);
        update(&mut state, ChannelsMessage::Save);
        let s = &mut state.domains.ui.state.channels;
        s.close_save_check();
        let verification = s.save_attempt.as_ref().unwrap();
        assert_eq!(verification.phase, Phase::Verifying);
        assert_eq!(verification.payload, attempt.payload);
        update(
            &mut state,
            ChannelsMessage::SaveVerified(
                attempt.id,
                Ok((vec![definition.clone()], mode)),
            ),
        );
        let s = &state.domains.ui.state.channels;
        assert_eq!(s.selected, Some(definition.id));
        assert!(!s.has_lineup_changes() && s.unresolved_saves.is_empty());
        assert!(s.commands.pending.is_none());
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
                    "private/connection-detail".into(),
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
        assert!(!s.error.as_deref().unwrap().contains("private/"));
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
    async fn archiving_a_lineup_is_bound_to_the_selection_revision_and_prompt()
    {
        let (mut state, definition, mode) = fixture();
        let id = definition.id;
        let s = &mut state.domains.ui.state.channels;
        s.personal_finite = true;
        s.draft = None;
        s.preview = None;
        s.selected = Some(id);
        s.definitions = vec![definition];
        s.available = true;
        s.mode = mode;
        s.offer_archive();
        let old = s.lineup.archive.unwrap().token;
        assert!(s.archive_request.is_none());
        lineup::update(s, lineup::Action::Keep);
        assert!(s.lineup.archive.is_none());
        s.offer_archive();
        let current = s.lineup.archive.unwrap().token;
        assert!(s.take_archive(old).is_none());
        s.definitions[0].revision += 1;
        assert!(s.take_archive(current).is_none());
        s.offer_archive();
        let current = s.lineup.archive.unwrap().token;
        s.mode.mode.active_channel_id = Some(id);
        assert!(s.take_archive(current).is_none());
        assert!(!s.can_archive());
        s.mode.mode.active_channel_id = None;
        s.offer_archive();
        let current = s.lineup.archive.unwrap().token;
        s.selected = None;
        assert!(s.take_archive(current).is_none());
        s.selected = Some(id);
        s.offer_archive();
        let current = s.lineup.archive.unwrap().token;
        let (channel, request) = s.take_archive(current).unwrap();
        assert_eq!(channel, id);
        assert_eq!(request.expected_revision, s.definitions[0].revision);
        assert!(request.archived);
        assert!(s.take_archive(current).is_none());
    }

    #[tokio::test]
    async fn saved_order_review_never_replaces_the_current_run_or_approves_a_later_revision()
     {
        use lineup::OrderAction;
        let (mut state, mut definition, mut mode) = fixture();
        let id = definition.id;
        mode.sessions[0].has_started = true;
        let run = mode.sessions[0].clone();
        definition.revision += 1;
        definition.preview.entries[0].title = "New first title".into();
        definition.preview.entries[0].occurrence_id = Uuid::new_v4();
        let s = &mut state.domains.ui.state.channels;
        s.personal_finite = true;
        s.draft = None;
        s.preview = None;
        s.selected = Some(id);
        s.definitions = vec![definition];
        s.available = true;
        s.device_id = Uuid::new_v4();
        s.mode = mode;
        let first = s.saved_order().unwrap();
        assert!(s.choose_order(OrderAction::Start(first)).is_none());
        assert!(s.choose_order(OrderAction::Review(first)).is_none());
        assert!(s.displayed_session().is_none());
        assert_eq!(s.mode.sessions[0], run);
        assert!(s.commands.pending.is_none());
        assert!(s.choose_order(OrderAction::Cancel(first)).is_none());
        assert_eq!(s.displayed_session(), Some(&run));
        assert!(s.choose_order(OrderAction::Start(first)).is_none());
        s.choose_order(OrderAction::Review(first));
        s.mode.sessions[0].revision += 1;
        assert!(s.choose_order(OrderAction::Start(first)).is_none());
        let second = s.saved_order().unwrap();
        s.choose_order(OrderAction::Review(second));
        s.definitions[0].revision += 1;
        assert!(s.choose_order(OrderAction::Start(second)).is_none());
        let current = s.saved_order().unwrap();
        s.choose_order(OrderAction::Review(current));
        assert_eq!(
            s.choose_order(OrderAction::Start(current)),
            Some(ChannelCommand::Start { channel_id: id })
        );
        assert!(s.choose_order(OrderAction::Start(current)).is_none());
        s.mode.mode.active_channel_id = Some(id);
        assert!(s.saved_order().is_none());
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
        update(&mut state, ChannelsMessage::Start);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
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
            assert!(
                !state
                    .domains
                    .ui
                    .state
                    .channels
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("review preview")
            );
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
                Ok((
                    vec![],
                    ChannelModeResponse::default(),
                    Uuid::new_v4(),
                    Default::default(),
                )),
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
                Ok((
                    vec![],
                    ChannelModeResponse::default(),
                    Uuid::new_v4(),
                    Default::default(),
                )),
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
                Ok((
                    vec![],
                    ChannelModeResponse::default(),
                    Uuid::new_v4(),
                    Default::default(),
                )),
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
