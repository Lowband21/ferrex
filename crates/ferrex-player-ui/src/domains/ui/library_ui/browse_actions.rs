//! Deliberate Browse actions prepare one typed identity before using native handlers.
use super::{LibraryUiMessage, all_libraries, scoped_indices};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::{
        playback_ui::{self, PlaybackMessage},
        shell_ui::{self, Scope, UiShellMessage},
        tabs::{TabId, TabState},
        types::ViewState,
        views::library_surface::{self, MediaKey, ViewMode},
    },
    state::State,
};
use ferrex_core::player_prelude::{MediaID, MediaIDLike, SeriesBundleResponse};
use ferrex_player_api::media_references::{
    ReferenceHydrationRequest, ReferenceHydrationResponse,
};
use ferrex_player_repository::QualifiedMediaQuery;
use iced::Task;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Details,
    Play,
    Save,
}
#[derive(Debug, Clone)]
pub struct Flight {
    request: ReferenceHydrationRequest,
    authority: ContentTaskAuthority,
    scope: Scope,
    accepted: Uuid,
    media: MediaKey,
    action: Action,
    mode: ViewMode,
    origin: Option<crate::domains::ui::collection_save::OriginContext>,
}
#[derive(Debug, Clone)]
pub struct Response {
    references: ReferenceHydrationResponse,
    series_bundle: Option<rkyv::util::AlignedVec>,
}
#[derive(Debug, Clone)]
pub enum Message {
    Start(MediaKey, Action),
    Loaded(Flight, Result<Response, String>),
}
#[derive(Debug, Default)]
pub struct StateData {
    flight: Option<Flight>,
    authority: Option<ContentTaskAuthority>,
    pub error: Option<(MediaKey, String)>,
}
fn retained(state: &State) -> &StateData {
    &library_surface::retained(state).browse_actions
}
fn retained_mut(state: &mut State) -> &mut StateData {
    &mut library_surface::retained_mut(state).browse_actions
}
fn accepted(state: &State, key: MediaKey) -> Option<Uuid> {
    if !matches!(state.domains.ui.state.view, ViewState::Library) {
        return None;
    }
    match state.domains.ui.state.scope {
        Scope::BrowseAll => all_libraries::applied(state)
            .filter(|a| a.index.groups().iter().any(|g| g.contains(&key)))
            .map(|a| a.request),
        Scope::Library(id) if id == key.library_id => {
            if let Some(index) = scoped_indices::applied(state, id) {
                return index
                    .index
                    .groups()
                    .iter()
                    .any(|g| g.contains(&key))
                    .then_some(index.request);
            }
            // Once the scoped index owns this grid, an old local query
            // cannot stand in for an index that is still being refreshed.
            if library_surface::card_summaries::indexed_browse(state) {
                return None;
            }
            let TabState::Library(tab) =
                state.tab_manager.get_tab(TabId::Library(id))?
            else {
                return None;
            };
            tab.query
                .applied
                .as_ref()
                .filter(|a| {
                    a.authority.is_current(state)
                        && tab.cached_index_ids.contains(key.media_id.as_uuid())
                })
                .map(|a| a.request)
        }
        _ => None,
    }
}
pub(crate) fn wide_poster_key(
    media: MediaKey,
) -> crate::infra::shader_widgets::poster::PosterInstanceKey {
    crate::infra::shader_widgets::poster::PosterInstanceKey::standalone(
        *media.media_id.as_uuid(),
    )
    .with_item_identity(Some(format!(
        "browse:wide:{}:{:?}",
        media.library_id, media.media_id
    )))
}

/// A menu can outlive a filter, library or mode change. Match the whole
/// typed poster identity against the current server index before dispatch.
pub(crate) fn poster_message(
    state: &State,
    poster: &crate::infra::shader_widgets::poster::PosterInstanceKey,
    button: crate::domains::ui::menu::MenuButton,
) -> Option<crate::domains::ui::messages::UiMessage> {
    use crate::domains::ui::{
        bulk_watch,
        menu::MenuButton,
        views::{
            library_surface::{SurfaceId, card_summaries},
            tenfoot::browse,
        },
    };
    if !matches!(state.domains.ui.state.view, ViewState::Library) {
        return None;
    }
    let surface = match state.domains.ui.state.scope {
        Scope::BrowseAll => SurfaceId::BrowseAll,
        Scope::Library(id) => SurfaceId::Library(id),
        _ => return None,
    };
    let mode = library_surface::retained(state).preferences.mode(surface);
    let media = if card_summaries::indexed_browse(state) {
        let index = match surface {
            SurfaceId::BrowseAll => &all_libraries::applied(state)?.index,
            SurfaceId::Library(id) => {
                &scoped_indices::applied(state, id)?.index
            }
            _ => return None,
        };
        let media =
            index.groups().into_iter().flatten().copied().find(|key| {
                key.media_id.as_uuid() == &poster.media_id
                    && match mode {
                        ViewMode::Wide => wide_poster_key(*key) == *poster,
                        ViewMode::Posters => {
                            browse::poster_key(*key) == *poster
                        }
                    }
            })?;
        let card = card_summaries::lookup(
            state,
            media.media_id,
            Some(media.library_id),
        )?;
        if card.library_id != Some(media.library_id) || card.summary.is_none() {
            return None;
        }
        media
    } else {
        // Wide local library cards have a typed key but no server index.
        use ferrex_core::player_prelude::{MovieID, SeriesID};
        let SurfaceId::Library(library_id) = surface else {
            return None;
        };
        if mode != ViewMode::Wide {
            return None;
        }
        [
            MediaID::Movie(MovieID(poster.media_id)),
            MediaID::Series(SeriesID(poster.media_id)),
        ]
        .into_iter()
        .map(|media_id| MediaKey {
            library_id,
            media_id,
        })
        .find(|key| {
            wide_poster_key(*key) == *poster
                && accepted(state, *key).is_some()
                && full(state, *key)
        })?
    };
    let action = match button {
        MenuButton::Details => Action::Details,
        MenuButton::Play => Action::Play,
        MenuButton::Save => Action::Save,
        MenuButton::Watched => {
            return Some(bulk_watch::Message::Choose(media.media_id).into());
        }
        MenuButton::Connections => {
            return Some(
                crate::domains::ui::connections::poster(state, media.media_id)
                    .into(),
            );
        }
    };
    Some(LibraryUiMessage::BrowseAction(Message::Start(media, action)).into())
}

fn full(state: &State, key: MediaKey) -> bool {
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return false;
    };
    let Some(grant) = authority.snapshot.as_ref() else {
        return false;
    };
    state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(
            grant,
            None,
            &[QualifiedMediaQuery {
                media_id: key.media_id,
                expected_library: Some(key.library_id),
            }],
        )
        .ok()
        .is_some_and(|v| v.records[0].is_some())
}
fn failure(state: &mut State, key: MediaKey) -> DomainUpdateResult {
    let error = "This title could not be prepared. Try again.";
    retained_mut(state).error = Some((key, error.into()));
    state.domains.ui.state.error_message = Some(error.into());
    DomainUpdateResult::task(Task::none())
}
fn dispatch(
    state: &mut State,
    key: MediaKey,
    action: Action,
) -> DomainUpdateResult {
    // Legacy native handlers resolve typed IDs. Verify their point lookup has
    // the same owner immediately before allowing navigation or playback.
    let owner = match key.media_id {
        MediaID::Movie(id) => state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&id)
            .ok()
            .map(|y| y.get().library_id.as_uuid()),
        MediaID::Series(id) => state
            .domains
            .ui
            .state
            .repo_accessor
            .get_series_yoke(&id)
            .ok()
            .map(|y| y.get().library_id.as_uuid()),
        _ => None,
    };
    if owner != Some(key.library_id.0) || !full(state, key) {
        return failure(state, key);
    }
    match (key.media_id, action) {
        (MediaID::Movie(_) | MediaID::Series(_), Action::Save) => crate::domains::ui::collection_save::update(state,
            crate::domains::ui::collection_save::CollectionSaveMessage::OpenFromPoster(key.media_id, crate::domains::ui::views::tenfoot::browse::poster_key(key))),
        (MediaID::Movie(id), Action::Details) => shell_ui::update_shell_ui(
            state,
            UiShellMessage::ViewMovieDetails(id),
        ),
        (MediaID::Series(id), Action::Details) => {
            shell_ui::update_shell_ui(state, UiShellMessage::ViewTvShow(id))
        }
        (MediaID::Movie(id), Action::Play) => playback_ui::update_playback_ui(
            state,
            PlaybackMessage::PlayMediaWithId(MediaID::Movie(id)),
        ),
        (MediaID::Series(id), Action::Play) => playback_ui::update_playback_ui(
            state,
            PlaybackMessage::PlaySeriesNextEpisode(id),
        ),
        _ => failure(state, key),
    }
}
pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> DomainUpdateResult {
    match message {
        Message::Start(media, action) => {
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(accepted) = accepted(state, media) else {
                return DomainUpdateResult::task(Task::none());
            };
            if retained(state)
                .authority
                .as_ref()
                .is_some_and(|a| !a.is_current(state))
            {
                *retained_mut(state) = StateData::default();
            }
            retained_mut(state).flight = None;
            retained_mut(state).authority = Some(authority.clone());
            retained_mut(state).error = None;
            let needs_bundle = !matches!(action, Action::Save)
                && match media.media_id {
                    MediaID::Series(series) => !state
                        .domains
                        .ui
                        .state
                        .repo_accessor
                        .is_series_backed_by_bundle(&series)
                        .unwrap_or(false),
                    _ => false,
                };
            if full(state, media) && !needs_bundle {
                return dispatch(state, media, action);
            }
            let Some(grant) = authority.snapshot.clone() else {
                return failure(state, media);
            };
            let request = ReferenceHydrationRequest {
                request_id: Uuid::new_v4(),
                authority: grant,
                media_ids: vec![media.media_id],
            };
            let flight = Flight {
                request: request.clone(),
                authority,
                scope: state.domains.ui.state.scope,
                accepted,
                media,
                action,
                mode: library_surface::retained(state).preferences.mode(if state.domains.ui.state.scope == Scope::BrowseAll { library_surface::SurfaceId::BrowseAll } else {library_surface::SurfaceId::Library(media.library_id)}),
                origin: matches!(action,Action::Save).then(||crate::domains::ui::collection_save::capture_origin(state,Some(crate::domains::ui::views::tenfoot::browse::poster_key(media)))).flatten(),
            };
            let read =
                state.api_service.hydrate_media_references(request.clone());
            let api = state.api_service.clone();
            retained_mut(state).flight = Some(flight.clone());
            DomainUpdateResult::task(Task::perform(
                async move {
                    let references = read.await.map_err(|e| e.to_string())?;
                    request
                        .validate_response(&references)
                        .map_err(|e| e.to_string())?;
                    if references.items[0].library_id != Some(media.library_id)
                        || references.items[0].media.is_none()
                    {
                        return Err("Title unavailable".into());
                    }
                    let series_bundle = if needs_bundle
                        && let MediaID::Series(series) = media.media_id
                    {
                        Some(
                            api.fetch_series_bundle(media.library_id, series)
                                .await
                                .map_err(|e| e.to_string())?,
                        )
                    } else {
                        None
                    };
                    request
                        .validate_response(&references)
                        .map_err(|e| e.to_string())?;
                    Ok(Response {
                        references,
                        series_bundle,
                    })
                },
                move |result| {
                    DomainMessage::Ui(
                        LibraryUiMessage::BrowseAction(Message::Loaded(
                            flight.clone(),
                            result,
                        ))
                        .into(),
                    )
                },
            ))
        }
        Message::Loaded(flight, result) => {
            if retained(state)
                .flight
                .as_ref()
                .map(|f| f.request.request_id)
                != Some(flight.request.request_id)
            {
                return DomainUpdateResult::task(Task::none());
            }
            retained_mut(state).flight = None;
            if !flight.authority.is_current(state)
                || state.domains.ui.state.scope != flight.scope
                || accepted(state, flight.media) != Some(flight.accepted)
                || library_surface::retained(state).preferences.mode(
                    if flight.scope == Scope::BrowseAll {
                        library_surface::SurfaceId::BrowseAll
                    } else {
                        library_surface::SurfaceId::Library(
                            flight.media.library_id,
                        )
                    },
                ) != flight.mode
            {
                return DomainUpdateResult::task(Task::none());
            }
            let result = result.and_then(|response| {
                flight
                    .request
                    .validate_response(&response.references)
                    .map_err(|e| e.to_string())?;
                let item =
                    response.references.items.into_iter().next().unwrap();
                if item.library_id != Some(flight.media.library_id) {
                    return Err("Title ownership changed".into());
                }
                let media = item.media.ok_or("Title unavailable")?;
                if let Some(bytes) = response.series_bundle {
                    let MediaID::Series(series) = flight.media.media_id else {
                        return Err("Unexpected Series bundle".into());
                    };
                    // Validate before the repository's mutation boundary so a
                    // malformed bundle cannot invalidate the current catalogue.
                    let bundle = rkyv::access::<
                        rkyv::Archived<SeriesBundleResponse>,
                        rkyv::rancor::Error,
                    >(&bytes)
                    .map_err(|e| e.to_string())?;
                    let library = flight.media.library_id.0;
                    let seasons = bundle
                        .seasons
                        .iter()
                        .map(|s| s.id.to_uuid())
                        .collect::<std::collections::HashSet<_>>();
                    if bundle.library_id.as_uuid() != library
                        || bundle.series_id.to_uuid() != series.0
                        || bundle.series.library_id.as_uuid() != library
                        || bundle.series.id.to_uuid() != series.0
                        || bundle.seasons.iter().any(|s| {
                            s.library_id.as_uuid() != library
                                || s.series_id.to_uuid() != series.0
                        })
                        || bundle.episodes.iter().any(|e| {
                            e.library_id.as_uuid() != library
                                || e.series_id.to_uuid() != series.0
                                || !seasons.contains(&e.season_id.to_uuid())
                        })
                    {
                        return Err("Series bundle ownership changed".into());
                    }
                    state
                        .domains
                        .library
                        .state
                        .repo_accessor
                        .install_series_bundle(
                            flight.media.library_id,
                            series,
                            bytes,
                        )
                        .map_err(|e| e.to_string())?;
                } else {
                    state
                        .domains
                        .library
                        .state
                        .repo_accessor
                        .upsert(media, &flight.media.library_id)
                        .map_err(|e| e.to_string())?;
                }
                Ok(())
            });
            if result.is_err() {
                return failure(state, flight.media);
            }
            match flight.media.media_id {
                MediaID::Movie(id) => {
                    state.domains.ui.state.movie_yoke_cache.remove(&id.0)
                }
                MediaID::Series(id) => {
                    state.domains.ui.state.series_yoke_cache.remove(&id.0)
                }
                _ => {}
            }
            if matches!(flight.action, Action::Save) {
                crate::domains::ui::collection_save::open_prepared(
                    state,
                    flight.media.media_id,
                    crate::domains::ui::views::tenfoot::browse::poster_key(
                        flight.media,
                    ),
                    flight.origin,
                )
            } else {
                dispatch(state, flight.media, flight.action)
            }
        }
    }
}
