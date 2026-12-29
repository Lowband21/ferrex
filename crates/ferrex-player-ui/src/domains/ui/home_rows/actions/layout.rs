//! Qualified personalized occurrences extend the existing explicit Home actor.
use super::*;
use crate::domains::{
    library::series::{self, SeriesBundle},
    ui::{collection_save, views::library_surface::WideAction},
};
use ferrex_core::{
    api::types::discovery::{
        DiscoveryItem, DiscoveryMediaType, DiscoveryPlaybackHint,
    },
    player_prelude::{EpisodeID, MovieID, SeriesID},
};
use runtime::layout::{self, OccurrenceKey};

/// Remember which control issued the command through asynchronous hydration.
/// A wide card has no poster to turn back or restore after Save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardAction {
    Inline(WideAction),
    Finish,
    Poster(Action),
}

impl CardAction {
    fn action(self) -> Action {
        match self {
            Self::Poster(action) => action,
            Self::Inline(WideAction::Play) | Self::Finish => Action::Play,
            Self::Inline(WideAction::Details) => Action::Details,
            Self::Inline(WideAction::Save) => Action::Save,
        }
    }

    fn resolve(
        self,
        state: &State,
        occurrence: &OccurrenceKey,
    ) -> Option<(MediaID, Option<SeriesID>, Option<f32>)> {
        let (row, item) = layout::row_item(state, occurrence)?;
        if matches!(self, Self::Poster(_))
            != layout::uses_poster_menu(state, row.kind)
        {
            return None;
        }
        if self == Self::Finish
            && (row.kind
                != ferrex_core::api::types::home::HomeRowKind::ContinueWatching
                || !item.playback.is_some_and(|playback| {
                    playback.hint == DiscoveryPlaybackHint::Resume
                })
                || !playback_ui::ordinary::finish::can_offer(state))
        {
            return None;
        }
        target(item, self.action())
    }
}

#[derive(Debug, Clone)]
pub struct Selection {
    visit: Uuid,
    generation: u64,
    occurrence: OccurrenceKey,
    command: CardAction,
    authority: ContentTaskAuthority,
    target: MediaID,
    parent_series: Option<SeriesID>,
    position: Option<f32>,
}
#[derive(Debug, Clone)]
pub struct Read {
    selection: Selection,
    request: ReferenceHydrationRequest,
}
#[derive(Debug, Clone)]
pub struct Response {
    references: ReferenceHydrationResponse,
    bundle: Option<SeriesBundle>,
}

fn target(
    item: &DiscoveryItem,
    action: Action,
) -> Option<(MediaID, Option<SeriesID>, Option<f32>)> {
    match action {
        Action::Details | Action::Watch => Some((item.media_id, None, None)),
        Action::Connections if !matches!(item.media_id, MediaID::Season(_)) => {
            Some((item.media_id, None, None))
        }
        Action::Save
            if matches!(
                item.media_id,
                MediaID::Movie(_) | MediaID::Series(_)
            ) =>
        {
            Some((item.media_id, None, None))
        }
        Action::Play => {
            let playback = item.playback?;
            let target = match playback.target_media_type {
                DiscoveryMediaType::Movie => {
                    MediaID::Movie(MovieID(playback.target_media_id))
                }
                DiscoveryMediaType::Episode => {
                    MediaID::Episode(EpisodeID(playback.target_media_id))
                }
                _ => return None,
            };
            let parent = match (item.media_id, target) {
                (MediaID::Movie(card), MediaID::Movie(id))
                    if card == id
                        && playback.hint
                            != DiscoveryPlaybackHint::NextEpisode =>
                {
                    None
                }
                (MediaID::Episode(card), MediaID::Episode(id))
                    if card == id =>
                {
                    None
                }
                (MediaID::Series(series), MediaID::Episode(_)) => Some(series),
                _ => return None,
            };
            let position = if playback.hint == DiscoveryPlaybackHint::Resume {
                let position = item.watch?.position_seconds?;
                if !position.is_finite() || position < 0.0 {
                    return None;
                }
                Some(position)
            } else if playback.hint == DiscoveryPlaybackHint::NextEpisode {
                // Next Up is untouched in the direct series. Omitting the
                // position would resume this episode's channel watch instead.
                Some(0.0)
            } else {
                None
            };
            Some((target, parent, position))
        }
        _ => None,
    }
}
impl StateData {
    /// Keep the shape of the admitted card while a read blocks all commands.
    /// A placeholder has no message and never starts a second request.
    pub(crate) fn pending_action(
        &self,
        item: &DiscoveryItem,
        action: Action,
    ) -> bool {
        self.flight.is_some() && target(item, action).is_some()
    }
}

fn available(state: &State) -> bool {
    runtime::active(state)
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && !state.domains.search.state.presentation.is_open()
}
fn current(state: &State, selected: &Selection) -> bool {
    available(state)
        && selected.authority.is_current(state)
        && selected.visit == layout::visit(state)
        && selected.generation == layout::generation(state)
        && selected.command.resolve(state, &selected.occurrence)
            == Some((
                selected.target,
                selected.parent_series,
                selected.position,
            ))
}

/// An inline Home command names the exact occurrence and playback target.
/// It does not need an open menu or the identity of an artwork widget.
pub fn wide_action(
    state: &State,
    key: &OccurrenceKey,
    action: WideAction,
) -> Option<UiMessage> {
    command(state, layout::visit(state), key, CardAction::Inline(action))
}

/// A Continue card may represent a series. Bind Finish to the very same
/// episode, occurrence, position and view generation as Resume.
pub fn finish_action(state: &State, key: &OccurrenceKey) -> Option<UiMessage> {
    command(state, layout::visit(state), key, CardAction::Finish)
}

pub fn poster_action(
    state: &State,
    visit: Uuid,
    key: &OccurrenceKey,
    action: Action,
) -> Option<UiMessage> {
    command(state, visit, key, CardAction::Poster(action))
}

impl Message {
    /// Match a native activation against the button on a particular Home visit.
    pub fn is_wide_action(
        &self,
        visit: Uuid,
        key: &OccurrenceKey,
        action: WideAction,
    ) -> bool {
        matches!(self, Self::StartLayout(selected) if selected.visit == visit
            && &selected.occurrence == key && selected.command == CardAction::Inline(action))
    }
}

/// Rendering captures only current UI/authority qualification, never a request
/// UUID, hydration or domain action. None means the leaf advertises no command.
fn command(
    state: &State,
    visit: Uuid,
    occurrence: &OccurrenceKey,
    command: CardAction,
) -> Option<UiMessage> {
    if !available(state)
        || visit != layout::visit(state)
        || state.domains.ui.state.home_rows.actions.flight.is_some()
    {
        return None;
    }
    let (target, parent_series, position) =
        command.resolve(state, occurrence)?;
    let selected = Selection {
        visit,
        generation: layout::generation(state),
        authority: layout::authority(state, occurrence)?,
        occurrence: occurrence.clone(),
        command,
        target,
        parent_series,
        position,
    };
    Some(LibraryUiMessage::HomeAction(Message::StartLayout(selected)).into())
}
pub(super) fn start(
    state: &mut State,
    selection: Selection,
) -> DomainUpdateResult {
    if !current(state, &selection)
        || state.domains.ui.state.home_rows.actions.flight.is_some()
    {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(authority) = selection.authority.snapshot.clone() else {
        return failure(state);
    };
    if matches!(selection.command.action(), Action::Connections) {
        use crate::domains::ui::connections;
        let (cover, backdrop) =
            layout::occurrence(state, &selection.occurrence)
                .map(|item| (item.poster_iid, item.backdrop_iid))
                .unwrap_or_default();
        let command = connections::poster_with_art(
            state,
            selection.target,
            cover,
            backdrop,
        );
        return connections::update(state, command);
    }
    let read = Read {
        request: ReferenceHydrationRequest {
            request_id: Uuid::new_v4(),
            authority,
            media_ids: vec![selection.target],
        },
        selection,
    };
    let references = state
        .api_service
        .hydrate_media_references(read.request.clone());
    let api = state.api_service.clone();
    let captured = read.clone();
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    state.domains.ui.state.home_rows.actions.flight =
        Some(Flight::Layout(read.clone()));
    DomainUpdateResult::task(Task::perform(
        async move {
            let references = references.await.map_err(|e| e.to_string())?;
            read.request
                .validate_response(&references)
                .map_err(|e| e.to_string())?;
            let item = references.items.first().ok_or("Missing title")?;
            let media = item.media.as_ref().ok_or("Title unavailable")?;
            let library =
                item.library_id.ok_or("Title ownership unavailable")?;
            let series = match (read.selection.command.action(), media) {
                (Action::Details, Media::Series(media)) => Some(media.id),
                (Action::Details, Media::Season(media)) => {
                    Some(media.series_id)
                }
                (Action::Details, Media::Episode(media)) => {
                    Some(media.series_id)
                }
                _ => None,
            };
            let bundle = if let Some(series) = series {
                let whole = series::fetch(api, library, series).await?;
                let bundle = whole.archived();
                match read.selection.target {
                    MediaID::Season(id)
                        if !bundle
                            .seasons
                            .iter()
                            .any(|season| season.id.to_uuid() == id.0) =>
                    {
                        return Err("Season is no longer in its parent".into());
                    }
                    MediaID::Episode(id)
                        if !bundle
                            .episodes
                            .iter()
                            .any(|episode| episode.id.to_uuid() == id.0) =>
                    {
                        return Err("Episode is no longer in its parent".into());
                    }
                    _ => {}
                }
                Some(whole)
            } else {
                None
            };
            Ok(Response { references, bundle })
        },
        move |result| {
            DomainMessage::Ui(
                LibraryUiMessage::HomeAction(Message::LayoutLoaded(
                    captured.clone(),
                    result,
                ))
                .into(),
            )
        },
    ))
}
pub(super) fn loaded(
    state: &mut State,
    read: Read,
    result: Result<Response, String>,
) -> DomainUpdateResult {
    if !state.domains.ui.state.home_rows.actions.flight.as_ref().is_some_and(|flight| matches!(flight, Flight::Layout(current) if current.request.request_id == read.request.request_id)) { return DomainUpdateResult::task(Task::none()); }
    state.domains.ui.state.home_rows.actions.flight = None;
    if !current(state, &read.selection) {
        return DomainUpdateResult::task(Task::none());
    }
    let result = result.and_then(|response| {
        read.request.validate_response(&response.references).map_err(|e| e.to_string())?;
        let item = response.references.items.into_iter().next().ok_or("Missing title")?;
        let library = item.library_id.ok_or("Title unavailable")?;
        let media = item.media.ok_or("Title unavailable")?;
        if let Some(parent) = read.selection.parent_series {
            if !matches!(&media, Media::Episode(episode) if episode.series_id == parent) { return Err("Episode parent changed".into()); }
        }
        let series = match &media { Media::Season(media) => Some(media.series_id), _ => None };
        if let Some(bundle) = response.bundle {
            if bundle.library() != library { return Err("Title owner changed".into()); }
            series::install(state, bundle)?;
        } else {
            state.domains.library.state.repo_accessor.upsert(media, &library).map_err(|e| e.to_string())?;
        }
        Ok(series)
    });
    let Ok(series) = result else {
        return failure(state);
    };
    match read.selection.target {
        MediaID::Movie(id) => {
            state.domains.ui.state.movie_yoke_cache.remove(&id.0);
        }
        MediaID::Series(id) => {
            state.domains.ui.state.series_yoke_cache.remove(&id.0);
        }
        MediaID::Season(id) => {
            state.domains.ui.state.season_yoke_cache.remove(&id.0);
        }
        MediaID::Episode(id) => {
            state.domains.ui.state.episode_yoke_cache.remove(&id.0);
        }
    }
    if read.selection.command == CardAction::Finish {
        let last_watched = layout::row_item(state, &read.selection.occurrence)
            .and_then(|(_, item)| item.watch?.last_watched_epoch_seconds);
        return DomainUpdateResult::task(
            playback_ui::ordinary::finish::from_home(
                state,
                read.selection.target,
                read.selection.position,
                last_watched,
            ),
        );
    }
    match (read.selection.command.action(), read.selection.target) {
        (Action::Details, MediaID::Movie(id)) => shell_ui::update_shell_ui(
            state,
            UiShellMessage::ViewMovieDetails(id),
        ),
        (Action::Details, MediaID::Series(id)) => {
            shell_ui::update_shell_ui(state, UiShellMessage::ViewTvShow(id))
        }
        (Action::Details, MediaID::Season(id)) => series
            .map(|series| {
                shell_ui::update_shell_ui(
                    state,
                    UiShellMessage::ViewSeason(series, id),
                )
            })
            .unwrap_or_else(|| failure(state)),
        (Action::Details, MediaID::Episode(id)) => {
            shell_ui::update_shell_ui(state, UiShellMessage::ViewEpisode(id))
        }
        // Exploration never requests reference hydration.
        (Action::Connections, _) => failure(state),
        (Action::Watch, media) => crate::domains::ui::bulk_watch::update(
            state,
            crate::domains::ui::bulk_watch::Message::Choose(media),
        ),
        (Action::Save, media) => {
            let command =
                if matches!(read.selection.command, CardAction::Inline(_)) {
                    CollectionSaveMessage::Open(media)
                } else {
                    CollectionSaveMessage::OpenFromPoster(
                        media,
                        layout::poster_key(
                            read.selection.visit,
                            &read.selection.occurrence,
                        ),
                    )
                };
            collection_save::update(state, command)
        }
        (Action::Play, id) => {
            if let Some(position) = read.selection.position {
                let duration =
                    layout::row_item(state, &read.selection.occurrence)
                        .and_then(|(_, item)| item.watch?.duration_seconds);
                playback_ui::update::launch_at(
                    state,
                    id,
                    position,
                    playback_ui::start::Point::Home(duration),
                )
            } else {
                playback_ui::update_playback_ui(
                    state,
                    PlaybackMessage::PlayMediaWithId(id),
                )
            }
        }
    }
}
