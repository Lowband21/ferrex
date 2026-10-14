//! Explicit actions hydrate only the disclosed card or exact Continue target.
#[path = "actions/layout.rs"]
mod layout_actions;
use super::{demand::RowKey, presentation::Member, runtime};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::{
        collection_save::CollectionSaveMessage,
        library_ui::LibraryUiMessage,
        menu::MenuButton,
        messages::UiMessage,
        playback_ui::{self, PlaybackMessage},
        shell_ui::{self, UiShellMessage},
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use ferrex_core::{
    api::types::catalog_indices::{AllLibraryIndexStamp, CatalogIndexEntry},
    player_prelude::{Media, MediaID, SeriesBundleResponse},
};
use ferrex_player_api::media_references::{
    ReferenceHydrationRequest, ReferenceHydrationResponse,
};
use iced::Task;
pub use layout_actions::layout_message;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Details,
    Play,
    Save,
}
#[derive(Debug, Clone)]
pub struct Read {
    request: ReferenceHydrationRequest,
    authority: ContentTaskAuthority,
    visit: Uuid,
    generation: u64,
    stamp: Option<AllLibraryIndexStamp>,
    row: RowKey,
    member: Member,
    poster: PosterInstanceKey,
    target: CatalogIndexEntry,
    action: Action,
}
#[derive(Debug, Clone)]
pub struct Response {
    references: ReferenceHydrationResponse,
    bundle: Option<rkyv::util::AlignedVec>,
}
#[derive(Debug, Clone)]
pub enum Message {
    StartLayout(layout_actions::Selection),
    LayoutLoaded(
        layout_actions::Read,
        Result<layout_actions::Response, String>,
    ),
    Start(PosterInstanceKey, Action),
    Loaded(Read, Result<Response, String>),
}
#[derive(Debug, Default)]
pub struct StateData {
    flight: Option<Flight>,
    layout_menu: Option<LayoutMenu>,
}
#[derive(Debug)]
struct LayoutMenu {
    poster: PosterInstanceKey,
    messages: [Option<UiMessage>; 3],
}

/// Capture the actual owner-produced commands when the menu opens. A target
/// changing under the same occurrence cannot turn an old Resume into Next.
pub fn capture_layout_menu(state: &mut State, poster: &PosterInstanceKey) {
    let occurrence =
        crate::domains::ui::views::tenfoot::home::layout_occurrence_for_poster(
            state, poster,
        );
    let menu = occurrence.map(|occurrence| LayoutMenu {
        poster: poster.clone(),
        messages: [Action::Play, Action::Details, Action::Save].map(|action| {
            layout_message(
                state,
                runtime::layout::visit(state),
                occurrence.clone(),
                poster.clone(),
                action,
            )
        }),
    });
    state.domains.ui.state.home_rows.actions.layout_menu = menu;
}

pub fn layout_menu_message(
    state: &State,
    poster: &PosterInstanceKey,
    button: MenuButton,
) -> Option<UiMessage> {
    let menu = state
        .domains
        .ui
        .state
        .home_rows
        .actions
        .layout_menu
        .as_ref()?;
    if menu.poster != *poster
        || state.domains.ui.state.poster_menu_open.as_ref() != Some(poster)
    {
        return None;
    }
    let index = match button {
        MenuButton::Play => 0,
        MenuButton::Details => 1,
        MenuButton::Save => 2,
        _ => return None,
    };
    menu.messages[index].clone()
}

#[derive(Debug)]
enum Flight {
    Catalog(Read),
    Layout(layout_actions::Read),
}
#[cfg(test)]
impl StateData {
    pub(crate) fn has_pending_read(&self) -> bool {
        self.flight.is_some()
    }
}
fn current(state: &State, read: &Read) -> bool {
    runtime::active(state)
        && read.authority.is_current(state)
        && runtime::controller(state).rows.visit() == read.visit
        && runtime::controller(state).rows.generation() == read.generation
        && runtime::controller(state).rows.stamp() == read.stamp.as_ref()
        && runtime::member_for_poster(state, &read.poster).is_some_and(
            |(row, member)| row == read.row && member == read.member,
        )
}
pub fn message(poster: PosterInstanceKey, action: Action) -> UiMessage {
    LibraryUiMessage::HomeAction(Message::Start(poster, action)).into()
}
pub fn menu_message(
    poster: PosterInstanceKey,
    button: MenuButton,
) -> Option<UiMessage> {
    let action = match button {
        MenuButton::Play => Action::Play,
        MenuButton::Details => Action::Details,
        MenuButton::Save => Action::Save,
        _ => return None,
    };
    Some(message(poster, action))
}
fn failure(state: &mut State) -> DomainUpdateResult {
    state.domains.ui.state.error_message =
        Some("Could not load this title.".into());
    DomainUpdateResult::task(Task::none())
}
fn validate_bundle(
    read: &Read,
    bytes: &rkyv::util::AlignedVec,
) -> Result<(), String> {
    let MediaID::Series(series) = read.target.media_id else {
        return Err("Unexpected series bundle".into());
    };
    validate_bundle_owner(read.target.library_id, series, bytes)
}
fn validate_bundle_owner(
    library: ferrex_core::player_prelude::LibraryId,
    series: ferrex_core::player_prelude::SeriesID,
    bytes: &rkyv::util::AlignedVec,
) -> Result<(), String> {
    let bundle = rkyv::access::<
        rkyv::Archived<SeriesBundleResponse>,
        rkyv::rancor::Error,
    >(bytes)
    .map_err(|e| e.to_string())?;
    let library = library.0;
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
        return Err("Series ownership changed".into());
    }
    Ok(())
}
pub fn update(state: &mut State, value: Message) -> DomainUpdateResult {
    match value {
        Message::StartLayout(selection) => {
            layout_actions::start(state, selection)
        }
        Message::LayoutLoaded(read, response) => {
            layout_actions::loaded(state, read, response)
        }
        Message::Start(poster, action) => {
            if state.domains.ui.state.home_rows.actions.flight.is_some() {
                return DomainUpdateResult::task(Task::none());
            }
            let Some((row, member)) =
                runtime::member_for_poster(state, &poster)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(grant) = authority.snapshot.clone() else {
                return failure(state);
            };
            let target = if matches!(action, Action::Play) {
                member
                    .playback
                    .as_ref()
                    .map_or_else(|| member.card.clone(), |p| p.identity.clone())
            } else {
                member.card.clone()
            };
            let request = ReferenceHydrationRequest {
                request_id: Uuid::new_v4(),
                authority: grant,
                media_ids: vec![target.media_id],
            };
            let captured = Read {
                request: request.clone(),
                authority,
                visit: runtime::controller(state).rows.visit(),
                generation: runtime::controller(state).rows.generation(),
                stamp: runtime::controller(state).rows.stamp().cloned(),
                row,
                member,
                poster,
                target: target.clone(),
                action,
            };
            // Series Details/ordinary Play prepare only that selected series bundle.
            // Continue Play needs exactly its Movie/Episode reference, never a bundle.
            let bundle = matches!(
                (action, target.media_id),
                (Action::Details | Action::Play, MediaID::Series(_))
            );
            let read =
                state.api_service.hydrate_media_references(request.clone());
            let api = state.api_service.clone();
            state.domains.ui.state.home_rows.actions.flight =
                Some(Flight::Catalog(captured.clone()));
            DomainUpdateResult::task(Task::perform(
                async move {
                    let references = read.await.map_err(|e| e.to_string())?;
                    request
                        .validate_response(&references)
                        .map_err(|e| e.to_string())?;
                    let bundle = if bundle
                        && let MediaID::Series(series) = target.media_id
                    {
                        Some(
                            api.fetch_series_bundle(target.library_id, series)
                                .await
                                .map_err(|e| e.to_string())?,
                        )
                    } else {
                        None
                    };
                    request
                        .validate_response(&references)
                        .map_err(|e| e.to_string())?;
                    Ok(Response { references, bundle })
                },
                move |result| {
                    DomainMessage::Ui(
                        LibraryUiMessage::HomeAction(Message::Loaded(
                            captured.clone(),
                            result,
                        ))
                        .into(),
                    )
                },
            ))
        }
        Message::Loaded(read, response) => {
            if runtime::controller(state).actions.flight.as_ref().and_then(
                |r| match r {
                    Flight::Catalog(r) => Some(r.request.request_id),
                    Flight::Layout(_) => None,
                },
            ) != Some(read.request.request_id)
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.home_rows.actions.flight = None;
            if !current(state, &read) {
                return DomainUpdateResult::task(Task::none());
            }
            let response = response.and_then(|response| {
                read.request
                    .validate_response(&response.references)
                    .map_err(|e| e.to_string())?;
                let item = response
                    .references
                    .items
                    .into_iter()
                    .next()
                    .ok_or("Missing title")?;
                if item.library_id != Some(read.target.library_id) {
                    return Err("Title ownership changed".into());
                }
                let media = item.media.ok_or("Title unavailable")?;
                if let Media::Episode(episode) = &media {
                    if read
                        .member
                        .playback
                        .as_ref()
                        .and_then(|p| p.parent_series_id)
                        != Some(episode.series_id)
                    {
                        return Err("Episode parent changed".into());
                    }
                }
                if let Some(bytes) = response.bundle {
                    validate_bundle(&read, &bytes)?;
                    let MediaID::Series(series) = read.target.media_id else {
                        return Err("Unexpected series bundle".into());
                    };
                    state
                        .domains
                        .library
                        .state
                        .repo_accessor
                        .install_series_bundle(
                            read.target.library_id,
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
                        .upsert(media, &read.target.library_id)
                        .map_err(|e| e.to_string())?;
                }
                Ok(())
            });
            if response.is_err() {
                return failure(state);
            }
            match read.target.media_id {
                MediaID::Movie(id) => {
                    state.domains.ui.state.movie_yoke_cache.remove(&id.0)
                }
                MediaID::Series(id) => {
                    state.domains.ui.state.series_yoke_cache.remove(&id.0)
                }
                MediaID::Episode(id) => {
                    state.domains.ui.state.episode_yoke_cache.remove(&id.0)
                }
                _ => {}
            }
            match (read.action, read.target.media_id) {
                (Action::Details, MediaID::Movie(id)) => {
                    shell_ui::update_shell_ui(
                        state,
                        UiShellMessage::ViewMovieDetails(id),
                    )
                }
                (Action::Details, MediaID::Series(id)) => {
                    shell_ui::update_shell_ui(
                        state,
                        UiShellMessage::ViewTvShow(id),
                    )
                }
                (Action::Save, _) => super::super::collection_save::update(
                    state,
                    CollectionSaveMessage::OpenFromPoster(
                        read.member.card.media_id,
                        read.poster,
                    ),
                ),
                (Action::Play, MediaID::Series(id)) => {
                    playback_ui::update_playback_ui(
                        state,
                        PlaybackMessage::PlaySeriesNextEpisode(id),
                    )
                }
                (Action::Play, id) => {
                    let message =
                        if let Some(target) = read.member.playback.as_ref() {
                            PlaybackMessage::PlayMediaWithIdAt(
                                id,
                                target.position_seconds.unwrap_or(0.0),
                            )
                        } else {
                            PlaybackMessage::PlayMediaWithId(id)
                        };
                    playback_ui::update_playback_ui(state, message)
                }
                _ => failure(state),
            }
        }
    }
}
