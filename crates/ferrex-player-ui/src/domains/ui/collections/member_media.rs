//! Collection occurrence metadata is resolved by typed identity in the visible
//! window; saved membership never depends on a complete local catalogue.
use super::{collection_summary_for, collections_tab};
use crate::{common::messages::ContentTaskAuthority, state::State};
use ferrex_core::api::types::collections::{
    CollectionId, CollectionMediaScope, CollectionMemberKey,
};
use ferrex_model::MediaID;
use ferrex_player_repository::{QualifiedMediaQuery, QualifiedMediaRecord};

/// The desktop details panel replaces the grid. The TV view keeps its own
/// navigation, even when a desktop panel remains open for this collection.
fn showing_members(state: &State, id: CollectionId) -> bool {
    use crate::domains::ui::types::ViewState;
    matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == id)
        && (state.interface_mode.is_tenfoot()
            || collections_tab(state)
                .is_some_and(|tab| !tab.details_are_open(id)))
}

/// Passive presentation uses shared bounded summaries. Only an explicit old
/// server capability permits full-reference fallback; unknown support is inert.
pub(crate) fn ensure_presentation(
    state: &mut State,
    collection: CollectionId,
) -> iced::Task<crate::common::messages::DomainMessage> {
    if !showing_members(state, collection) {
        return iced::Task::none();
    }
    // Keep an idle window idle. A batch of two empty Iced tasks still
    // schedules a stream and obscures whether the surface started any work.
    if !super::paging::needs_page(state, collection) {
        return visible_cards(state, collection);
    }
    iced::Task::batch([
        super::start_collection_items_load_more(state, collection),
        visible_cards(state, collection),
    ])
}

/// One viewport for image demand, late response validation and paging.
/// Include exactly the same overscan as the rendered surface.
pub(crate) fn window(
    state: &State,
    collection: CollectionId,
    count: usize,
) -> (std::ops::Range<usize>, usize) {
    use crate::domains::ui::views::{
        collections,
        library_surface::{self, SurfaceId},
        tenfoot,
    };
    let id = SurfaceId::Collection(collection);
    let retained = library_surface::retained(state);
    let mut surface = retained.surfaces.get(&id).cloned().unwrap_or_default();
    let mode = retained.preferences.mode(id);
    let geometry = if state.interface_mode.is_tenfoot() {
        surface.viewport_height =
            tenfoot::collections::viewport_height(state, id);
        tenfoot::collections::geometry(
            state,
            mode,
            tenfoot::content_width(state),
        )
    } else {
        collections::geometry(state, mode)
    };
    (geometry.visible(count, &surface), geometry.columns)
}

fn visible_cards(
    state: &mut State,
    collection: CollectionId,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use crate::domains::ui::views::library_surface::card_summaries;
    match card_summaries::support(state) {
        Some(false) => {
            return super::hydration::start_passive(state, collection);
        }
        None => return iced::Task::none(),
        Some(true) => {}
    }
    let Some(input) = collections_tab(state)
        .and_then(|t| t.workspaces.get(&collection))
        .and_then(|w| w.library_input())
    else {
        return iced::Task::none();
    };
    let (visible, _) = window(state, collection, input.rows.len());
    let ids=input.rows.window(visible)
        .filter(|member| member.availability.status == ferrex_core::api::types::collections::CollectionMemberAvailabilityStatus::Available)
        .map(|member| member.media_id)
        .collect();
    card_summaries::ensure(state, ids)
}

/// Revalidate a click against the exact occurrence, including titles
/// in collections that are repeated, filtered, moved or removed while a menu is open.
pub(crate) fn enabled_member(
    state: &State,
    id: CollectionId,
    key: &ferrex_core::api::types::collections::CollectionMemberKey,
) -> Option<MediaID> {
    use ferrex_core::api::types::collections::CollectionMemberAvailabilityStatus as Availability;
    if !showing_members(state, id) {
        return None;
    }
    let workspace = collections_tab(state)?.workspaces.get(&id)?;
    if workspace.candidates.is_some() {
        return None;
    }
    let member = workspace.library_input()?.rows.get_by_key(key)?;
    (member.availability.status == Availability::Available)
        .then_some(member.media_id)
}

/// Check a poster as it opens and again when dispatching a command.
pub(crate) fn poster_target(
    state: &State,
    instance: &crate::infra::shader_widgets::poster::PosterInstanceKey,
) -> Option<(CollectionId, CollectionMemberKey, MediaID)> {
    use crate::{
        domains::ui::{
            types::ViewState,
            views::library_surface::{
                self, SurfaceId, ViewMode, card_summaries,
            },
        },
        infra::shader_widgets::poster::PosterOwner,
    };
    let ViewState::CollectionDetail { collection_id } =
        state.domains.ui.state.view
    else {
        return None;
    };
    if instance.owner != PosterOwner::Collection
        || library_surface::retained(state)
            .preferences
            .mode(SurfaceId::Collection(collection_id))
            != ViewMode::Posters
    {
        return None;
    }
    let key = instance
        .item_identity
        .as_deref()?
        .strip_prefix(&format!("collection:{collection_id}:"))?
        .into();
    let media = enabled_member(state, collection_id, &key)?;
    if !matches!(media, MediaID::Movie(_) | MediaID::Series(_))
        || media.as_uuid() != &instance.media_id
        || instance.carousel_key.is_some()
    {
        return None;
    }
    let card = card_summaries::lookup(
        state,
        media,
        expected_library(state, collection_id),
    )?;
    card.library_id.zip(card.summary)?;
    Some((collection_id, key, media))
}

pub(crate) fn poster_message(
    state: &State,
    instance: &crate::infra::shader_widgets::poster::PosterInstanceKey,
    button: crate::domains::ui::menu::MenuButton,
) -> Option<crate::domains::ui::messages::UiMessage> {
    use crate::domains::ui::{
        bulk_watch, collection_save::CollectionSaveMessage, connections,
        menu::MenuButton,
    };
    let (collection_id, key, media) = poster_target(state, instance)?;
    Some(match button {
        MenuButton::Details | MenuButton::Play => {
            super::CollectionsMessage::MemberAction {
                collection_id,
                item_key: key,
                play: button == MenuButton::Play,
            }
            .into()
        }
        MenuButton::Watched => bulk_watch::Message::Choose(media).into(),
        MenuButton::Save => {
            CollectionSaveMessage::OpenFromPoster(media, instance.clone())
                .into()
        }
        MenuButton::Connections => connections::poster(state, media).into(),
    })
}

pub(crate) fn resolve(
    state: &State,
    collection: CollectionId,
    media_id: MediaID,
) -> Option<QualifiedMediaRecord> {
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    let grant = authority.snapshot.as_ref()?;
    let expected_library = expected_library(state, collection);
    state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(
            grant,
            None,
            &[QualifiedMediaQuery {
                media_id,
                expected_library,
            }],
        )
        .ok()?
        .records
        .remove(0)
}

pub(crate) fn expected_library(
    state: &State,
    collection: CollectionId,
) -> Option<ferrex_model::LibraryId> {
    collections_tab(state)
        .and_then(|tab| collection_summary_for(tab, collection))
        .and_then(|summary| match summary.media_scope {
            CollectionMediaScope::Library { library_id, .. } => {
                Some(library_id)
            }
            _ => None,
        })
}

/// Episodes and seasons are not media-card summary targets. Use a qualified
/// local record when available, without starting full reads for a whole grid.
pub(crate) struct Part {
    pub library: ferrex_model::LibraryId,
    pub still: Option<uuid::Uuid>,
    pub poster: Option<uuid::Uuid>,
    pub backdrop: Option<uuid::Uuid>,
    pub synopsis: Option<String>,
}

pub(crate) fn part(
    state: &State,
    id: CollectionId,
    media: MediaID,
) -> Option<Part> {
    use crate::domains::ui::views::library_surface::card_summaries;
    use ferrex_player_repository::QualifiedMedia;
    let record = resolve(state, id, media)?;
    let library = record.key.library_id;
    let (series, poster, still, synopsis) = match record.media {
        QualifiedMedia::Season(s) => {
            let details = &s.get().details;
            (
                s.get().series_id.0,
                details.primary_poster_iid.as_ref().copied(),
                None,
                details
                    .overview
                    .as_ref()
                    .map(|v| v.as_str().chars().take(200).collect()),
            )
        }
        QualifiedMedia::Episode(e) => {
            let details = &e.get().details;
            (
                e.get().series_id.0,
                None,
                details.primary_still_iid.as_ref().copied(),
                details
                    .overview
                    .as_ref()
                    .map(|v| v.as_str().chars().take(200).collect()),
            )
        }
        _ => return None,
    };
    let parent = card_summaries::lookup(
        state,
        MediaID::Series(ferrex_model::SeriesID(series)),
        Some(library),
    )
    .and_then(|card| card.summary);
    Some(Part {
        library,
        still,
        synopsis,
        poster: poster.or_else(|| parent.as_ref()?.poster_iid),
        backdrop: parent.and_then(|card| card.backdrop_iid),
    })
}
