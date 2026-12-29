//! Desktop shell host for atomic bulk marks and shared multi-selection.
use super::{
    messages::UiMessage,
    shell_ui::{Scope, UiShellMessage},
    tabs::TabState,
    views::components::primitives::couch_button,
};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
use ferrex_core::api::types::collections::{
    CollectionId, CollectionMemberAvailabilityStatus as Availability,
    CollectionMemberKey,
};
use ferrex_core::domain::watch::*;
use ferrex_model::{MediaID, SeasonID};
use ferrex_player_api::channels::{PersonalDelivery, PersonalResult};
use ferrex_player_kit::{
    Kit, action, decision, dialog, dialog::Dialog, notice::News, over, toast,
};
use ferrex_presentation::{
    selection::MultiSelection,
    watch_actions::{self, WatchScopeKind},
};
use iced::{
    Element, Length, Task, keyboard,
    widget::{column, container, row, text},
};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Message {
    Choose(MediaID),
    Open(BulkWatchScope, bool),
    Confirm,
    Retry,
    Close,
    Preview(
        Uuid,
        ContentTaskAuthority,
        PersonalResult<BulkWatchResponse>,
    ),
    Applied(
        Uuid,
        ContentTaskAuthority,
        PersonalResult<BulkWatchResponse>,
        bool,
    ),
    Modifiers(keyboard::Modifiers),
    Select(MediaID),
    SelectMember(CollectionId, CollectionMemberKey),
    MarkSelection(bool),
    SelectionResolved(
        Uuid,
        u64,
        ContentTaskAuthority,
        bool,
        Result<Vec<MediaID>, String>,
    ),
    Clear,
    Move(i32),
    Activate,
}
#[derive(Debug, Clone, Default)]
enum Phase {
    #[default]
    Idle,
    Choosing(BulkWatchScope),
    Resolving,
    Confirm,
    Sending,
    Retryable,
    Unknown,
    Result,
    Error,
}
#[derive(Debug, Default)]
pub struct BulkWatchState {
    phase: Phase,
    authority: Option<ContentTaskAuthority>,
    operation: Option<Uuid>,
    preview: Option<BulkWatchPreviewRequest>,
    request: Option<BulkWatchRequest>,
    response: Option<BulkWatchResponse>,
    error: Option<String>,
    hidden: bool,
    focus: usize,
    pub selection: MultiSelection,
    targets: HashMap<String, MediaID>,
    modifiers: keyboard::Modifiers,
    selection_context: String,
    selection_revision: u64,
    selection_resolution: Option<(Uuid, u64)>,
}
impl From<Message> for UiMessage {
    fn from(value: Message) -> Self {
        Self::BulkWatch(value)
    }
}
fn msg(value: Message) -> DomainMessage {
    DomainMessage::Ui(value.into())
}
fn result(task: Task<DomainMessage>) -> DomainUpdateResult {
    DomainUpdateResult::task(task)
}
fn key(media: MediaID) -> String {
    format!("{media}")
}
fn scope(media: MediaID) -> BulkWatchScope {
    match media {
        MediaID::Series(id) => BulkWatchScope::Series { id: id.0 },
        MediaID::Season(id) => BulkWatchScope::Season { id: id.0 },
        _ => BulkWatchScope::Items { ids: vec![media] },
    }
}
fn kind(scope: &BulkWatchScope) -> WatchScopeKind {
    match scope {
        BulkWatchScope::Series { .. } => WatchScopeKind::Series,
        BulkWatchScope::Season { .. } => WatchScopeKind::Season,
        BulkWatchScope::Items { .. } => WatchScopeKind::Items,
    }
}
pub(crate) fn dialog_open(state: &State) -> bool {
    let b = &state.domains.ui.state.bulk_watch;
    !b.hidden && !matches!(b.phase, Phase::Idle)
}

pub(crate) fn recovery_footer_visible(state: &State) -> bool {
    let b = &state.domains.ui.state.bulk_watch;
    b.hidden && matches!(b.phase, Phase::Unknown)
}
pub fn synchronize(state: &mut State) {
    let stale = state
        .domains
        .ui
        .state
        .bulk_watch
        .authority
        .as_ref()
        .is_some_and(|a| !a.is_current(state));
    if stale {
        state.domains.ui.state.bulk_watch = BulkWatchState::default();
    }
    if !recovery_footer_visible(state) {
        use super::shell_ui::tenfoot::HeaderTarget;
        let shell = &mut state.domains.ui.state.tenfoot_shell;
        if shell.header_focus == Some(HeaderTarget::WatchRecovery) {
            shell.header_focus = None;
        }
        if shell.remembered_header == Some(HeaderTarget::WatchRecovery) {
            shell.remembered_header = Some(HeaderTarget::Home);
        }
    }
    let context = format!(
        "{:?}:{:?}:{:?}:{:?}",
        ContentTaskAuthority::capture(state).map(|a| a.authority),
        state.domains.ui.state.scope,
        state.domains.ui.state.view,
        ferrex_presentation::navigation::series_selection(
            &state.domains.ui.state.navigation.view().top
        )
        .map(|selection| selection.season)
    );
    // The editor owns its own Select controls.
    let editing = matches!(state.domains.ui.state.view,super::types::ViewState::CollectionDetail {collection_id}
        if super::collections::collections_tab(state).and_then(|tab|tab.workspaces.get(&collection_id)).is_some_and(|w|w.is_editing()));
    let b = &mut state.domains.ui.state.bulk_watch;
    if b.selection_context != context || editing && !b.targets.is_empty() {
        b.selection_revision = b.selection_revision.wrapping_add(1);
        b.selection_context = context.clone();
        b.selection.set_context(context);
        if editing {
            b.selection.clear();
        }
        b.targets.clear();
    }
    if b.selection_resolution
        .is_some_and(|(_, revision)| revision != b.selection_revision)
    {
        b.selection_resolution = None;
        b.phase = Phase::Idle;
    }
}
/// Intercept detail activation only for selection gestures on standard desktop.
pub fn intercept(state: &State, message: &UiMessage) -> Option<Message> {
    if matches!(
        message,
        UiMessage::Shell(UiShellMessage::MainWindowUnfocused)
    ) {
        return Some(Message::Modifiers(keyboard::Modifiers::empty()));
    }
    if state.interface_mode.is_tenfoot()
        || state.domains.search.state.presentation.is_open()
    {
        return None;
    }
    if matches!(state.domains.ui.state.scope, Scope::Home)
        && matches!(
            state.domains.ui.state.view,
            super::types::ViewState::Library
        )
    {
        return None;
    }
    let b = &state.domains.ui.state.bulk_watch;
    if !b.modifiers.control() && !b.modifiers.shift() {
        return None;
    }
    let media = match message {
        UiMessage::Collections(
            super::collections::CollectionsMessage::MemberAction {
                collection_id,
                item_key,
                ..
            },
        ) => {
            let workspace = super::collections::collections_tab(state)?
                .workspaces
                .get(collection_id)?;
            if workspace.is_editing() {
                return None;
            }
            return Some(Message::SelectMember(
                *collection_id,
                item_key.clone(),
            ));
        }
        UiMessage::Shell(UiShellMessage::ViewMovieDetails(id))
            if matches!(
                state.domains.ui.state.view,
                super::types::ViewState::Library
            ) =>
        {
            MediaID::Movie(*id)
        }
        UiMessage::Shell(UiShellMessage::ViewTvShow(id))
            if matches!(
                state.domains.ui.state.view,
                super::types::ViewState::Library
            ) =>
        {
            MediaID::Series(*id)
        }
        UiMessage::Shell(UiShellMessage::ViewEpisode(id))
            if matches!(
                state.domains.ui.state.view,
                super::types::ViewState::SeriesDetail { .. }
                    | super::types::ViewState::SeasonDetail { .. }
                    | super::types::ViewState::EpisodeDetail { .. }
            ) =>
        {
            MediaID::Episode(*id)
        }
        UiMessage::Library(
            super::library_ui::LibraryUiMessage::BrowseAction(
                super::library_ui::browse_actions::Message::Start(
                    key,
                    super::library_ui::browse_actions::Action::Details
                    | super::library_ui::browse_actions::Action::Play,
                ),
            ),
        ) => key.media_id,
        UiMessage::Playback(
            super::playback_ui::PlaybackMessage::PlayMediaWithId(media),
        ) if matches!(
            state.domains.ui.state.view,
            super::types::ViewState::Library
        ) =>
        {
            *media
        }
        UiMessage::Playback(
            super::playback_ui::PlaybackMessage::PlaySeriesNextEpisode(id),
        ) if matches!(
            state.domains.ui.state.view,
            super::types::ViewState::Library
        ) =>
        {
            MediaID::Series(*id)
        }
        _ => return None,
    };
    Some(Message::Select(media))
}
fn ordered(state: &State, clicked: MediaID) -> Vec<MediaID> {
    if let MediaID::Episode(id) = clicked {
        let a = &state.domains.ui.state.repo_accessor;
        if let Ok(e) = a.get_episode_yoke(&id) {
            let season = SeasonID(*e.get().season_id.as_uuid());
            if let Ok(mut episodes) = a.get_season_episodes(&season) {
                episodes.sort_by_key(|e| e.episode_number.value());
                return episodes
                    .into_iter()
                    .map(|e| MediaID::Episode(e.id))
                    .collect();
            }
        }
    }
    if let Scope::BrowseAll = state.domains.ui.state.scope {
        if let Some(applied) = super::library_ui::all_libraries::applied(state)
        {
            return applied
                .index
                .groups()
                .into_iter()
                .flatten()
                .map(|k| k.media_id)
                .collect();
        }
    }
    if let TabState::Library(tab) = state.tab_manager.active_tab() {
        if let Some(keys) =
            super::library_ui::scoped_indices::keys(state, tab.library_id)
        {
            return keys.iter().map(|k| k.media_id).collect();
        }
        return tab
            .cached_index_ids
            .iter()
            .map(|id| {
                MediaID::from((
                    *id,
                    match tab.library_type {
                        ferrex_model::LibraryType::Movies => {
                            ferrex_model::VideoMediaType::Movie
                        }
                        ferrex_model::LibraryType::Series => {
                            ferrex_model::VideoMediaType::Series
                        }
                    },
                ))
            })
            .collect();
    }
    vec![clicked]
}
fn activate(state: &mut State, clicked: String, order: Vec<(String, MediaID)>) {
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return;
    };
    let b = &mut state.domains.ui.state.bulk_watch;
    b.authority = Some(authority);
    b.selection_revision = b.selection_revision.wrapping_add(1);
    let selected = b.selection.activate(
        clicked,
        order.iter().map(|(k, _)| k.clone()).collect(),
        b.modifiers.control(),
        b.modifiers.shift(),
    );
    let chosen = selected
        .keys
        .iter()
        .collect::<std::collections::HashSet<_>>();
    b.targets.retain(|k, _| chosen.contains(k));
    b.targets
        .extend(order.into_iter().filter(|(k, _)| chosen.contains(k)));
}

pub(crate) fn member_selected(
    state: &State,
    key: &CollectionMemberKey,
) -> bool {
    state
        .domains
        .ui
        .state
        .bulk_watch
        .targets
        .contains_key(key.as_str())
}

fn push_selected_id(ids: &mut Vec<MediaID>, id: MediaID) -> Result<(), String> {
    if !ids.contains(&id) {
        if ids.len() == MAX_BULK_WATCH_ITEMS {
            return Err("Select at most 500 playable items. Mark a whole series from its detail page.".into());
        }
        ids.push(id);
    }
    Ok(())
}
fn resolve_selection(
    state: &State,
    watched: bool,
) -> Result<Task<DomainMessage>, String> {
    use ferrex_player_api::media_references::ReferenceHydrationRequest;
    use std::collections::HashSet;
    let authority = ContentTaskAuthority::capture(state)
        .filter(|a| a.is_current(state))
        .ok_or("Watch access changed. Reload and try again.")?;
    let grant = authority
        .snapshot
        .clone()
        .ok_or("Watch access is unavailable.")?;
    let b = &state.domains.ui.state.bulk_watch;
    let mut ids = Vec::new();
    let mut reads = Vec::new();
    // Multiple highlighted occurrences of a repeated title still need only one
    // watch update (and at most one series expansion).
    let mut expanded = HashSet::new();
    for key in b.selection.view().keys {
        let media = b
            .targets
            .get(&key)
            .copied()
            .ok_or("Selection changed. Select the items again.")?;
        if let super::types::ViewState::CollectionDetail { collection_id } =
            state.domains.ui.state.view
            && super::collections::member_media::enabled_member(
                state,
                collection_id,
                &key.as_str().into(),
            ) != Some(media)
        {
            return Err("The collection changed. Clear the selection and choose the titles again.".into());
        }
        if !expanded.insert(media) {
            continue;
        }
        match media {
            MediaID::Series(series) => {
                let cache = &state.domains.ui.state.repo_accessor;
                let retained = cache
                    .is_series_backed_by_bundle(&series)
                    .unwrap_or(false)
                    && cache
                        .qualified_media(
                            &grant,
                            None,
                            &[ferrex_player_repository::QualifiedMediaQuery {
                                media_id: media,
                                expected_library: None,
                            }],
                        )
                        .ok()
                        .is_some_and(|value| value.records[0].is_some());
                if retained {
                    for season in cache
                        .get_series_seasons(&series)
                        .map_err(|_| "Reload the selected series' episodes.")?
                        .into_iter()
                        .filter(|s| s.season_number.value() > 0)
                    {
                        for episode in
                            cache.get_season_episodes(&season.id).map_err(
                                |_| "Reload the selected series' episodes.",
                            )?
                        {
                            push_selected_id(
                                &mut ids,
                                MediaID::Episode(episode.id),
                            )?;
                        }
                    }
                    continue;
                }
                let request = ReferenceHydrationRequest {
                    request_id: Uuid::new_v4(),
                    authority: grant.clone(),
                    media_ids: vec![media],
                };
                // Capture every selected read's login before the task is queued.
                let read =
                    state.api_service.hydrate_media_references(request.clone());
                reads.push((series, request, read));
            }
            MediaID::Season(season) => {
                for episode in state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get_season_episodes(&season)
                    .map_err(|_| "Reload the selected season's episodes.")?
                {
                    push_selected_id(&mut ids, MediaID::Episode(episode.id))?;
                }
            }
            MediaID::Movie(_) | MediaID::Episode(_) => {
                push_selected_id(&mut ids, media)?
            }
        }
    }
    let api = state.api_service.clone();
    let personal = state
        .companion_api
        .personal_channel_api()
        .map_err(|e| e.to_string())?;
    let (operation, revision) = b
        .selection_resolution
        .ok_or("Selection changed. Select the items again.")?;
    Ok(Task::perform(
        async move {
            require_bulk_capability(&personal)
                .await
                .map_err(|e| e.to_string())?;
            let mut seen = HashSet::new();
            let mut selected = Vec::new();
            let mut add = |id| -> Result<(), String> {
                if seen.insert(id) {
                    if selected.len() == MAX_BULK_WATCH_ITEMS {
                        return Err("Select at most 500 playable items. Mark a whole series from its detail page.".into());
                    }
                    selected.push(id);
                }
                Ok(())
            };
            for id in ids {
                add(id)?;
            }
            for (series, request, read) in reads {
                let response = read.await.map_err(|e| e.to_string())?;
                request
                    .validate_response(&response)
                    .map_err(|e| e.to_string())?;
                let item = &response.items[0];
                let library = item
                    .library_id
                    .ok_or("The selected series is unavailable.")?;
                if !matches!(&item.media,Some(ferrex_model::Media::Series(value)) if value.id==series)
                {
                    return Err("The selected series is unavailable.".into());
                }
                // Read only: no library synchronization, cache mutation or
                // partial selection is admitted.
                let bundle = crate::domains::library::series::fetch(
                    api.clone(),
                    library,
                    series,
                )
                .await?;
                request
                    .validate_response(&response)
                    .map_err(|e| e.to_string())?;
                let bundle = bundle.model()?;
                for episode in bundle
                    .episodes
                    .into_iter()
                    .filter(|e| e.season_number.value() > 0)
                {
                    add(MediaID::Episode(episode.id))?;
                }
            }
            if selected.is_empty() {
                return Err("No available items in this selection.".into());
            }
            Ok(selected)
        },
        move |response| {
            msg(Message::SelectionResolved(
                operation,
                revision,
                authority.clone(),
                watched,
                response,
            ))
        },
    ))
}

fn valid(r: &BulkWatchResponse) -> bool {
    r.resolved > 0 && r.changed.checked_add(r.unchanged) == Some(r.resolved)
}
async fn require_bulk_capability(
    api: &ferrex_player_api::channels::PersonalChannelApi,
) -> PersonalResult<()> {
    let capabilities = api.capabilities().await?;
    if capabilities.schema_version == 1
        && capabilities
            .personal_channels
            .as_ref()
            .is_some_and(|cap| cap.version == 1 && cap.bulk_watch_commands)
    {
        Ok(())
    } else {
        Err(ferrex_player_api::channels::PersonalChannelError {
            code: ferrex_player_api::channels::PersonalChannelCode::Unsupported,
            delivery: PersonalDelivery::NotDispatched,
            status: None,
            message: None,
        })
    }
}
pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    synchronize(state);
    let busy = matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Sending | Phase::Resolving
    );
    match message {
        Message::Move(delta) => {
            let b = &mut state.domains.ui.state.bulk_watch;
            let count = match b.phase {
                Phase::Choosing(_) => 3,
                Phase::Confirm | Phase::Retryable | Phase::Unknown => 2,
                Phase::Result | Phase::Error => 1,
                _ => 0,
            };
            if count > 0 {
                b.focus = (b.focus as i32 + delta).rem_euclid(count) as usize;
            }
        }
        Message::Activate => {
            if let Some(next) =
                focused_message(&state.domains.ui.state.bulk_watch)
            {
                return update(state, next);
            }
        }
        Message::Modifiers(m) => {
            state.domains.ui.state.bulk_watch.modifiers = m
        }
        Message::Clear => {
            let b = &mut state.domains.ui.state.bulk_watch;
            b.selection_revision = b.selection_revision.wrapping_add(1);
            b.selection.clear();
            b.targets.clear();
        }
        Message::Select(media) => {
            let order = ordered(state, media)
                .into_iter()
                .map(|m| (key(m), m))
                .collect();
            activate(state, key(media), order);
        }
        Message::SelectMember(id, item_key) => {
            let Some(media) = super::collections::member_media::enabled_member(
                state, id, &item_key,
            ) else {
                return result(Task::none());
            };
            let Some(workspace) = super::collections::collections_tab(state)
                .and_then(|tab| tab.workspaces.get(&id))
                .filter(|w| !w.is_editing())
            else {
                return result(Task::none());
            };
            let clicked = item_key.to_string();
            // Resolve the range in display order, before collapsing repeated
            // media. An ordinary Ctrl-click needs only its own occurrence.
            let order = if state.domains.ui.state.bulk_watch.modifiers.shift() {
                let Some(input) = workspace.library_input() else {
                    return result(Task::none());
                };
                input
                    .rows
                    .iter()
                    .filter(|m| {
                        m.availability.status == Availability::Available
                            && !matches!(m.media_id, MediaID::Season(_))
                    })
                    .map(|m| (m.item_key.to_string(), m.media_id))
                    .collect()
            } else {
                vec![(clicked.clone(), media)]
            };
            activate(state, clicked, order);
        }
        Message::MarkSelection(watched) => {
            if busy
                || matches!(
                    state.domains.ui.state.bulk_watch.phase,
                    Phase::Unknown
                )
            {
                state.domains.ui.state.bulk_watch.hidden = false;
                return result(Task::none());
            }
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return result(Task::none());
            };
            let b = &mut state.domains.ui.state.bulk_watch;
            b.phase = Phase::Resolving;
            b.hidden = false;
            b.error = None;
            b.authority = Some(authority);
            b.selection_resolution =
                Some((Uuid::now_v7(), b.selection_revision));
            match resolve_selection(state, watched) {
                Ok(task) => return result(task),
                Err(error) => {
                    let b = &mut state.domains.ui.state.bulk_watch;
                    b.phase = Phase::Error;
                    b.error = Some(error);
                    b.selection_resolution = None;
                }
            }
        }
        Message::SelectionResolved(
            operation,
            revision,
            authority,
            watched,
            response,
        ) => {
            let b = &state.domains.ui.state.bulk_watch;
            if !authority.is_current(state)
                || b.selection_resolution != Some((operation, revision))
                || b.selection_revision != revision
            {
                return result(Task::none());
            }
            let b = &mut state.domains.ui.state.bulk_watch;
            b.selection_resolution = None;
            b.phase = Phase::Idle;
            match response {
                Ok(ids) => {
                    return update(
                        state,
                        Message::Open(BulkWatchScope::Items { ids }, watched),
                    );
                }
                Err(error) => {
                    b.phase = Phase::Error;
                    b.error = Some(error);
                }
            }
        }
        Message::Choose(media) => {
            let b = &mut state.domains.ui.state.bulk_watch;
            if !busy && !matches!(b.phase, Phase::Unknown) {
                b.phase = Phase::Choosing(scope(media));
                b.focus = 0;
                b.hidden = false;
            } else {
                b.hidden = false;
            }
        }
        Message::Open(scope, watched) => {
            if busy
                || matches!(
                    state.domains.ui.state.bulk_watch.phase,
                    Phase::Unknown
                )
            {
                state.domains.ui.state.bulk_watch.hidden = false;
                return result(Task::none());
            }
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return result(Task::none());
            };
            let api = match state.companion_api.personal_channel_api() {
                Ok(api) => api,
                Err(e) => {
                    let b = &mut state.domains.ui.state.bulk_watch;
                    b.phase = Phase::Error;
                    b.error = Some(e.to_string());
                    b.hidden = false;
                    return result(Task::none());
                }
            };
            let request = BulkWatchPreviewRequest {
                version: BULK_WATCH_VERSION,
                scope,
                watched,
            };
            let operation = Uuid::now_v7();
            let b = &mut state.domains.ui.state.bulk_watch;
            b.phase = Phase::Resolving;
            b.hidden = false;
            b.authority = Some(authority.clone());
            b.operation = Some(operation);
            b.preview = Some(request.clone());
            b.request = None;
            b.response = None;
            b.error = None;
            return result(Task::perform(
                async move {
                    require_bulk_capability(&api).await?;
                    api.preview_bulk_watch(&request).await
                },
                move |r| msg(Message::Preview(operation, authority.clone(), r)),
            ));
        }
        Message::Preview(id, authority, outcome) => {
            if !authority.is_current(state)
                || state.domains.ui.state.bulk_watch.operation != Some(id)
            {
                return result(Task::none());
            }
            let b = &mut state.domains.ui.state.bulk_watch;
            match outcome {
                Ok(r) if valid(&r) => {
                    b.phase = Phase::Confirm;
                    b.focus = 1;
                    b.response = Some(r);
                }
                Ok(_) => {
                    b.phase = Phase::Error;
                    b.error=Some("The server returned invalid counts. Reload and try again.".into());
                }
                Err(e) => {
                    b.phase = Phase::Error;
                    b.error = Some(e.to_string());
                }
            }
        }
        Message::Confirm => {
            if !matches!(
                state.domains.ui.state.bulk_watch.phase,
                Phase::Confirm
            ) {
                return result(Task::none());
            }
            let b = &mut state.domains.ui.state.bulk_watch;
            let (Some(p), Some(r)) = (&b.preview, &b.response) else {
                return result(Task::none());
            };
            b.request = Some(BulkWatchRequest {
                version: BULK_WATCH_VERSION,
                command_id: Uuid::now_v7(),
                watched: p.watched,
                scope: p.scope.clone(),
                expected_resolved: Some(r.resolved),
            });
            return send(state, false);
        }
        Message::Retry => {
            let phase = &state.domains.ui.state.bulk_watch.phase;
            if matches!(phase, Phase::Unknown | Phase::Retryable) {
                let was_unknown = matches!(phase, Phase::Unknown);
                return send(state, was_unknown);
            }
        }
        Message::Applied(id, authority, outcome, was_unknown) => {
            if !authority.is_current(state)
                || state.domains.ui.state.bulk_watch.operation != Some(id)
            {
                return result(Task::none());
            }
            let b = &mut state.domains.ui.state.bulk_watch;
            match outcome {
                Ok(r)
                    if valid(&r)
                        && b.request.as_ref().is_some_and(|q| {
                            q.expected_resolved == Some(r.resolved)
                        }) =>
                {
                    b.phase = Phase::Result;
                    b.response = Some(r);
                    b.selection.clear();
                    b.targets.clear();
                    b.focus = 0;
                    state.domains.ui.state.channels.personal.global =
                        Default::default();
                    super::library_ui::all_libraries::invalidate(state);
                    super::views::library_surface::card_summaries::invalidate_content(state);
                    state.tab_manager.mark_tab_needs_refresh(
                        state.tab_manager.active_tab_id(),
                    );
                    let mut refreshed = super::update::update_ui(
                        state,
                        super::playback_ui::PlaybackMessage::Ordinary(
                            super::playback_ui::ordinary::Message::ReadAfterInvalidation,
                        )
                        .into(),
                    );
                    if let Some(media) =
                        state.domains.ui.state.channels.personal.watch_context
                    {
                        let global=super::update::update_ui(state,super::channels::ChannelsMessage::Personal(super::channels::authoring::personal::Message::RefreshWatch(media)).into());
                        refreshed.task =
                            Task::batch([refreshed.task, global.task]);
                        refreshed.events.extend(global.events);
                    }
                    return refreshed;
                }
                Ok(_) => {
                    b.phase = Phase::Unknown;
                    b.error=Some("Could not confirm the watch response. Retry the same action.".into());
                }
                Err(e) => {
                    let retryable = matches!(&e.code,ferrex_player_api::channels::PersonalChannelCode::OtherServer(c) if c=="watch_retry");
                    b.phase = if !was_unknown
                        && retryable
                        && e.delivery == PersonalDelivery::Rejected
                    {
                        Phase::Retryable
                    } else if !was_unknown
                        && !retryable
                        && matches!(
                            e.delivery,
                            PersonalDelivery::Rejected
                                | PersonalDelivery::NotDispatched
                        )
                    {
                        Phase::Error
                    } else {
                        Phase::Unknown
                    };
                    b.error = Some(
                        if matches!(&e.code,ferrex_player_api::channels::PersonalChannelCode::OtherServer(c) if c=="watch_bulk_scope_changed")
                        {
                            "Available episodes changed. Close and confirm the new count.".into()
                        } else if retryable {
                            "Watch state is busy. Retry the same action.".into()
                        } else {
                            e.to_string()
                        },
                    );
                }
            }
        }
        Message::Close => {
            let b = &mut state.domains.ui.state.bulk_watch;
            if !busy {
                if matches!(b.phase, Phase::Unknown) {
                    b.hidden = true;
                    if state.interface_mode.is_tenfoot() {
                        use super::shell_ui::tenfoot::HeaderTarget;
                        state.domains.ui.state.tenfoot_shell.header_focus =
                            Some(HeaderTarget::WatchRecovery);
                        state
                            .domains
                            .ui
                            .state
                            .tenfoot_shell
                            .remembered_header =
                            Some(HeaderTarget::WatchRecovery);
                    }
                } else {
                    b.phase = Phase::Idle;
                    b.request = None;
                }
            }
        }
    }
    result(Task::none())
}
fn send(state: &mut State, was_unknown: bool) -> DomainUpdateResult {
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return result(Task::none());
    };
    let b = &mut state.domains.ui.state.bulk_watch;
    let (Some(request), Some(operation)) = (b.request.clone(), b.operation)
    else {
        return result(Task::none());
    };
    let prepared = state
        .companion_api
        .personal_channel_api()
        .and_then(|api| api.prepare_bulk_watch(&request).map(|p| (api, p)));
    b.phase = Phase::Sending;
    b.hidden = false;
    result(Task::perform(
        async move {
            match prepared {
                Ok((api, p)) => {
                    // Receipt recovery uses its original request even if fresh
                    // capability information temporarily disappears.
                    if !was_unknown {
                        require_bulk_capability(&api).await?;
                    }
                    api.execute(&p).await
                }
                Err(e) => Err(e),
            }
        },
        move |r| {
            msg(Message::Applied(
                operation,
                authority.clone(),
                r,
                was_unknown,
            ))
        },
    ))
}
/// The bar below the titles while some of them are chosen.
fn selection_bar<'a>(
    state: &State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let b = &state.domains.ui.state.bulk_watch;
    let selection = b.selection.view();
    if selection.keys.is_empty() {
        return None;
    }
    let enabled =
        !matches!(b.phase, Phase::Sending | Phase::Resolving | Phase::Unknown);
    let mark = |word, watched| {
        action(kit, word).on_press_maybe(
            enabled.then(|| msg(Message::MarkSelection(watched))),
        )
    };
    let most = if selection.limit_reached {
        "That is as many as go together."
    } else {
        "Ctrl adds one more, Shift everything up to it."
    };
    let bar = decision(
        kit,
        most,
        [
            action(kit, "Clear").on_press(msg(Message::Clear)),
            mark("Mark unwatched", false),
            mark("Mark watched", true).lead(),
        ],
    );
    let count = selection.keys.len();
    Some(bar.summary(format!("{count} selected")).into())
}

/// The question before many titles are marked, and what became of it.
fn question<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Dialog<'a, DomainMessage>> {
    let b = &state.domains.ui.state.bulk_watch;
    let close = || msg(Message::Close);
    let leave = |word: &'static str| {
        action(kit, word).id("bulk-watch-close").on_press(close())
    };
    let why = b.error.as_deref();
    let waits = |words: &'static str| {
        dialog(kit, "Watched or not", close()).waits(words)
    };
    let ask = match &b.phase {
        Phase::Idle => return None,
        Phase::Choosing(scope) => {
            let mark = |watched, id: &'static str| {
                let word = watch_actions::action_label(kind(scope), watched);
                action(kit, word)
                    .id(id)
                    .on_press(msg(Message::Open(scope.clone(), watched)))
            };
            dialog(kit, "Watched or not", close())
                .say("What do you want to mark all of it as?")
                .action(leave("Cancel"))
                .action(mark(false, "bulk-watch-unwatched"))
                .action(mark(true, "bulk-watch-watched"))
                .starts_on("bulk-watch-watched")
                .width(560.0)
        }
        Phase::Resolving => waits("Looking for what can be marked…"),
        Phase::Sending => waits("Marking…"),
        Phase::Confirm => {
            let (preview, found) = (b.preview.as_ref()?, b.response.as_ref()?);
            let words = watch_actions::confirmation(
                kind(&preview.scope),
                preview.watched,
                found.resolved,
                found.changed,
            );
            dialog(kit, words.title, close())
                .say(words.message)
                .action(leave("Cancel"))
                .action(
                    action(kit, words.confirm_label)
                        .lead()
                        .id("bulk-watch-confirm")
                        .on_press(msg(Message::Confirm)),
                )
                .starts_on("bulk-watch-close")
        }
        Phase::Unknown | Phase::Retryable => {
            let words = "The server did not say whether it was done.";
            dialog(kit, "Not confirmed", close())
                .say(why.unwrap_or(words))
                .action(leave("Close"))
                .action(
                    action(kit, "Try again")
                        .lead()
                        .id("bulk-watch-retry")
                        .on_press(msg(Message::Retry)),
                )
                .starts_on("bulk-watch-retry")
        }
        Phase::Result => {
            let done = b.response.as_ref()?;
            let words = watch_actions::result_copy(
                b.request.as_ref()?.watched,
                done.changed,
                done.unchanged,
            );
            dialog(kit, "Done", close())
                .done(words)
                .action(leave("Close"))
                .starts_on("bulk-watch-close")
        }
        Phase::Error => dialog(kit, "That did not work", close())
            .say(why.unwrap_or("Nothing was marked."))
            .action(leave("Close"))
            .starts_on("bulk-watch-close"),
    };
    Some(ask)
}

fn focused_message(b: &BulkWatchState) -> Option<Message> {
    Some(match &b.phase {
        Phase::Choosing(s) => match b.focus {
            0 => Message::Open(s.clone(), true),
            1 => Message::Open(s.clone(), false),
            _ => Message::Close,
        },
        Phase::Confirm => {
            if b.focus == 0 {
                Message::Confirm
            } else {
                Message::Close
            }
        }
        Phase::Unknown | Phase::Retryable => {
            if b.focus == 0 {
                Message::Retry
            } else {
                Message::Close
            }
        }
        Phase::Result | Phase::Error => Message::Close,
        _ => return None,
    })
}

pub fn spatial_input(
    state: &mut State,
    action: crate::common::focus::SpatialAction,
) -> Option<DomainUpdateResult> {
    if state.domains.ui.state.bulk_watch.hidden
        || matches!(state.domains.ui.state.bulk_watch.phase, Phase::Idle)
    {
        return None;
    }
    use crate::common::focus::{SpatialAction, SpatialDirection};
    Some(update(
        state,
        match action {
            SpatialAction::Back => Message::Close,
            SpatialAction::Activate => Message::Activate,
            SpatialAction::Move(
                SpatialDirection::Up | SpatialDirection::Left,
            ) => Message::Move(-1),
            SpatialAction::Move(
                SpatialDirection::Down | SpatialDirection::Right,
            ) => Message::Move(1),
            _ => return Some(result(Task::none())),
        },
    ))
}

/// The same question on the television.
fn couch_question(state: &State) -> Option<Element<'_, UiMessage>> {
    let b = &state.domains.ui.state.bulk_watch;
    if matches!(b.phase, Phase::Idle) {
        return None;
    }
    let sizes = &state.domains.ui.state.size_provider;
    if b.hidden {
        let focused = state.domains.ui.state.tenfoot_shell.header_focus
            == Some(super::shell_ui::tenfoot::HeaderTarget::WatchRecovery);
        let words = "Watch update unconfirmed · Retry same action";
        let again = UiMessage::from(Message::Retry);
        let retry = couch_button(sizes, words, Some(again), focused);
        let mut footer = column![retry].spacing(sizes.scale(8.0));
        if focused {
            footer = footer.push(
                text("Back or Right to return to the page")
                    .size(sizes.scale_font(18.0)),
            );
        }
        return Some(container(footer).padding(sizes.scale(12.0)).into());
    }
    let title = |words: String| text(words).size(sizes.scale_font(30.0));
    let say = |words: String| text(words).size(sizes.scale_font(22.0));
    let answer = |words: String, message: Message, index: usize| {
        let message = UiMessage::from(message);
        couch_button(sizes, words, Some(message), b.focus == index)
    };
    let mut body = column![].spacing(sizes.scale(20.0));
    match &b.phase {
        Phase::Choosing(s) => {
            let mark = |watched, index| {
                let words = watch_actions::action_label(kind(s), watched);
                answer(words, Message::Open(s.clone(), watched), index)
            };
            body = body.push(title("Watch state".into())).push(
                row![mark(true, 0), mark(false, 1)].spacing(sizes.scale(12.0)),
            );
        }
        Phase::Confirm => {
            let (p, r) = (b.preview.as_ref()?, b.response.as_ref()?);
            let c = watch_actions::confirmation(
                kind(&p.scope),
                p.watched,
                r.resolved,
                r.changed,
            );
            body = body.push(title(c.title)).push(say(c.message)).push(answer(
                c.confirm_label,
                Message::Confirm,
                0,
            ));
        }
        Phase::Sending => body = body.push(say("Updating watch state…".into())),
        Phase::Resolving => {
            body = body.push(say("Checking available items…".into()));
        }
        Phase::Unknown | Phase::Retryable => {
            let why = b.error.as_deref().unwrap_or("Watch update unconfirmed");
            body = body.push(say(why.into())).push(answer(
                "Retry same action".into(),
                Message::Retry,
                0,
            ));
        }
        Phase::Result => {
            let r = b.response.as_ref()?;
            body = body.push(say(watch_actions::result_copy(
                b.request.as_ref()?.watched,
                r.changed,
                r.unchanged,
            )));
        }
        Phase::Error => {
            let why =
                b.error.as_deref().unwrap_or("Could not update watch state");
            body = body.push(say(why.into()));
        }
        _ => {}
    }
    if !matches!(b.phase, Phase::Sending | Phase::Resolving) {
        let index = match b.phase {
            Phase::Choosing(_) => 2,
            Phase::Confirm | Phase::Retryable | Phase::Unknown => 1,
            _ => 0,
        };
        let words = if matches!(b.phase, Phase::Confirm) {
            "Cancel"
        } else {
            "Close"
        };
        body = body.push(answer(words.into(), Message::Close, index));
    }
    Some(
        iced::widget::opaque(
            container(
                container(body)
                    .padding(sizes.scale(32.0))
                    .max_width(sizes.scale(760.0))
                    .style(super::theme::Container::Modal.style()),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        )
        .into(),
    )
}

pub fn compose<'a>(
    state: &'a State,
    background: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    // Keep the browse tree in the same child slot across selection and modal
    // visibility, preserving widget-owned scroll, focus and poster state.
    let b = &state.domains.ui.state.bulk_watch;
    let kit = &state.domains.ui.state.size_provider.kit();
    let layer = |page: Element<'a, DomainMessage>,
                 retry: Option<Element<'a, DomainMessage>>| {
        let corner = container(
            retry.unwrap_or_else(|| iced::widget::Space::new().into()),
        )
        .padding(kit.px(18.0))
        .align_right(Length::Fill)
        .align_bottom(Length::Fill);
        iced::widget::Stack::new()
            .push(page)
            .push(corner)
            .width(Length::Fill)
            .height(Length::Fill)
    };
    if !state.interface_mode.is_tenfoot() {
        let page = column![container(background).height(Length::Fill)]
            .push(selection_bar(state, kit));
        let waits = b.hidden && !matches!(b.phase, Phase::Idle);
        let again = waits.then(|| {
            toast(
                kit,
                News::Attention,
                "Watch update unconfirmed. Try the same request again.",
            )
            .id("bulk-watch-retry")
            .on_press_maybe(Some(msg(Message::Retry)))
            .into()
        });
        return over(
            layer(page.into(), again),
            (!waits).then(|| question(state, kit)).flatten(),
        );
    }
    let mut dialog =
        couch_question(state).map(|dialog| dialog.map(DomainMessage::Ui));
    let retry = if b.hidden { dialog.take() } else { None };
    let background = layer(background, retry);
    super::widgets::optional_modal_scope(
        background,
        dialog,
        move |key, _, repeat, composing| {
            if repeat || composing {
                return None;
            }
            match key {
                keyboard::Key::Named(
                    keyboard::key::Named::Escape
                    | keyboard::key::Named::Backspace,
                ) => Some(msg(Message::Close)),
                keyboard::Key::Named(
                    keyboard::key::Named::ArrowUp
                    | keyboard::key::Named::ArrowLeft,
                ) => Some(msg(Message::Move(-1))),
                keyboard::Key::Named(
                    keyboard::key::Named::ArrowDown
                    | keyboard::key::Named::ArrowRight
                    | keyboard::key::Named::Tab,
                ) => Some(msg(Message::Move(1))),
                keyboard::Key::Named(
                    keyboard::key::Named::Enter | keyboard::key::Named::Space,
                ) => Some(msg(Message::Activate)),
                _ => None,
            }
        },
    )
}
/// Whether it is one of the titles that are chosen together. A card shows it
/// with a frame.
pub fn is_selected(state: &State, media: MediaID) -> bool {
    state
        .domains
        .ui
        .state
        .bulk_watch
        .selection
        .view()
        .keys
        .contains(&key(media))
}

#[cfg(test)]
mod tests;
