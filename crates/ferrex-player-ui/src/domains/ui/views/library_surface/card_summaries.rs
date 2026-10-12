//! Shared bounded presentation cache. Full references remain action-owned.
use super::{SurfaceId, SurfaceState};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::{
        collections,
        library_ui::{LibraryUiMessage, all_libraries, scoped_indices},
        shell_ui::Scope,
        tabs::{TabId, TabState},
        types::ViewState,
    },
    state::State,
};
use ferrex_core::{
    api::types::{
        catalog_indices::AllLibraryIndexStamp,
        collections::{
            CollectionId, CollectionMemberAvailabilityStatus as Availability,
            CollectionMemberKey,
        },
        media_cards::{
            MEDIA_CARDS_LIMIT, MEDIA_CARDS_VERSION, MediaCardSummary,
            ResolveMediaCardsRequest, ResolvedMediaCard,
        },
    },
    player_prelude::{LibraryId, MediaID, MediaOps},
};
use ferrex_player_api::media_cards::{
    CardCapabilities, CardSessionFence, CardSummaryRequest, CardSummaryResponse,
};
use ferrex_player_repository::{QualifiedMedia, QualifiedMediaQuery};
use iced::Task;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
};
use uuid::Uuid;

const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 2 * 1024 * 1024;
fn retained_bytes(card: &ResolvedMediaCard) -> usize {
    summary_entry_bytes(card.summary.as_ref())
}
fn summary_entry_bytes(summary: Option<&MediaCardSummary>) -> usize {
    // Conservatively include the map key, bucket/entry overhead and the shared
    // summary's complete allocation accounting, including new poster scalars.
    std::mem::size_of::<Entry>()
        + std::mem::size_of::<MediaID>()
        + 3 * std::mem::size_of::<usize>()
        + summary.map_or(0, MediaCardSummary::retained_bytes)
}

#[derive(Debug, Clone)]
struct Entry {
    card: ResolvedMediaCard,
    stamp: AllLibraryIndexStamp,
    touched: Cell<u64>,
    bytes: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Owner {
    Browse {
        surface: SurfaceId,
        request: Uuid,
    },
    Collection {
        id: CollectionId,
        visit: Uuid,
        revision: u64,
        occurrences: Vec<(CollectionMemberKey, MediaID)>,
    },
}
#[derive(Debug, Clone)]
pub struct Flight {
    request: CardSummaryRequest,
    authority: ContentTaskAuthority,
    owner: Owner,
    expected: Vec<(MediaID, Option<LibraryId>)>,
}
#[derive(Debug)]
struct HomeProtection {
    authority: ContentTaskAuthority,
    visit: Uuid,
    keys: HashSet<MediaID>,
}
#[derive(Debug, Default)]
pub struct Cache {
    login: Option<ContentTaskAuthority>,
    authority: Option<ContentTaskAuthority>,
    capability: Option<bool>,
    scoped_capability: Option<bool>,
    home_capability: Option<bool>,
    capability_request: Option<Uuid>,
    capability_fence: Option<CardSessionFence>,
    capability_error: Option<String>,
    receipt_fence: Option<CardSessionFence>,
    stamp: Option<AllLibraryIndexStamp>,
    entries: HashMap<MediaID, Entry>,
    home_protection: Option<HomeProtection>,
    bytes: usize,
    tick: Cell<u64>,
    flight: Option<Flight>,
    failed: HashSet<MediaID>,
    error: Option<String>,
}
#[derive(Debug, Clone)]
pub enum Message {
    CapabilitiesLoaded(
        Uuid,
        ContentTaskAuthority,
        Result<CardCapabilities, String>,
    ),
    Loaded(Flight, Result<CardSummaryResponse, String>),
    Retry,
}
fn cache(state: &State) -> &Cache {
    &super::retained(state).card_summaries
}
/// Check raw receipt storage rather than an authority-filtered lookup.
#[cfg(test)]
pub(crate) fn has_no_published_data(state: &State) -> bool {
    let c = cache(state);
    c.entries.is_empty()
        && c.bytes == 0
        && c.stamp.is_none()
        && c.receipt_fence.is_none()
        && c.failed.is_empty()
        && c.error.is_none()
}
fn cache_mut(state: &mut State) -> &mut Cache {
    &mut super::retained_mut(state).card_summaries
}
fn same_login(captured: &ContentTaskAuthority, state: &State) -> bool {
    ContentTaskAuthority::capture(state).is_some_and(|a| {
        a.account_id == captured.account_id
            && a.server_url == captured.server_url
            && a.api_identity == captured.api_identity
    })
}
fn message(value: Message) -> DomainMessage {
    DomainMessage::Ui(LibraryUiMessage::CardSummaries(value).into())
}
impl Cache {
    fn clear_cards(&mut self) {
        self.home_protection = None;
        self.entries.clear();
        self.bytes = 0;
        self.stamp = None;
        self.receipt_fence = None;
        self.flight = None;
        self.failed.clear();
        self.error = None;
    }
    fn protected(&self, id: &MediaID) -> bool {
        self.home_protection
            .as_ref()
            .is_some_and(|p| p.keys.contains(id))
    }
    fn trim(&mut self) {
        let mut unprotected =
            self.entries.keys().filter(|id| !self.protected(id)).count();
        while unprotected > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let Some(id) = self
                .entries
                .iter()
                .filter(|(id, _)| !self.protected(id))
                .min_by_key(|(_, entry)| entry.touched.get())
                .map(|(id, _)| *id)
            else {
                break;
            };
            if let Some(old) = self.entries.remove(&id) {
                self.bytes -= old.bytes;
                unprotected -= 1;
            }
        }
        let limit = self.home_protection.as_ref().map_or(0, |p| p.keys.len())
            + MAX_ENTRIES;
        if self.entries.capacity() > 2 * limit {
            self.entries.shrink_to_fit();
        }
    }
}

/// None is pending, unknown, or failed; only explicit Some(false) allows legacy.
pub fn support(state: &State) -> Option<bool> {
    let c = cache(state);
    (c.login.as_ref().is_some_and(|a| same_login(a, state))
        && c.capability_fence
            .as_ref()
            .is_none_or(CardSessionFence::is_current))
    .then_some(c.capability)
    .flatten()
}
pub fn scoped_support(state: &State) -> Option<bool> {
    support(state)?;
    cache(state).scoped_capability
}
pub fn home_support(state: &State) -> Option<bool> {
    support(state)?;
    cache(state).home_capability
}
/// Last observed authority-matching catalogue/watch revision, including a
/// newer Browse/Collection observation while Home was suspended.
pub(crate) fn observed_stamp(state: &State) -> Option<&AllLibraryIndexStamp> {
    let c = cache(state);
    (c.authority.as_ref().is_some_and(|a| a.is_current(state))
        && c.receipt_fence
            .as_ref()
            .is_none_or(CardSessionFence::is_current))
    .then_some(c.stamp.as_ref())
    .flatten()
}
/// Presence includes a verified missing summary/art result. No canonical
/// fallback, allocation or I/O is needed to detect actual shared-cache eviction.
pub(crate) fn has_presentation(
    state: &State,
    id: MediaID,
    owner: LibraryId,
    stamp: &AllLibraryIndexStamp,
) -> bool {
    observed_stamp(state) == Some(stamp)
        && cache(state).entries.get(&id).is_some_and(|entry| {
            entry.stamp == *stamp
                && entry.card.library_id.is_none_or(|library| library == owner)
        })
}
pub(crate) fn retry_home_capability(state: &mut State) -> Task<DomainMessage> {
    let c = cache_mut(state);
    c.capability = None;
    c.scoped_capability = None;
    c.home_capability = None;
    c.capability_error = None;
    Task::none()
}
pub(crate) fn session_fence(state: &State) -> Option<CardSessionFence> {
    cache(state).capability_fence.clone()
}
pub fn pending_capabilities(state: &State) -> Option<Uuid> {
    cache(state).capability_request
}
pub fn capability_error(state: &State) -> Option<&str> {
    cache(state).capability_error.as_deref()
}
pub fn error(state: &State) -> Option<&str> {
    cache(state).error.as_deref()
}
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    if cache(state).home_protection.as_ref().is_some_and(|p| {
        !p.authority.is_current(state)
            || p.visit != crate::domains::ui::home_rows::runtime::controller(state).rows.visit()
            || !crate::domains::ui::home_rows::runtime::active(state)
    }) {
        release_home(state);
    }
    let Some(login) = ContentTaskAuthority::capture(state) else {
        if cache(state).login.is_some() {
            *cache_mut(state) = Cache::default();
        }
        return Task::none();
    };
    if !cache(state)
        .login
        .as_ref()
        .is_some_and(|a| same_login(a, state))
        || cache(state).login.as_ref().is_some_and(|old| {
            old.snapshot.is_none() && login.snapshot.is_some()
        })
        || cache(state)
            .capability_fence
            .as_ref()
            .is_some_and(|f| !f.is_current())
    {
        // Initial verification invalidates the outer scope of any pending
        // capability callback. Give the verified session a fresh request id.
        *cache_mut(state) = Cache {
            login: Some(login.clone()),
            ..Default::default()
        };
    }
    if cache(state)
        .authority
        .as_ref()
        .is_some_and(|a| !a.is_current(state))
    {
        cache_mut(state).clear_cards();
    }
    cache_mut(state).authority = Some(login.clone());
    if let Some(stamp) = active_stamp(state).cloned()
        && cache(state).stamp.as_ref().is_some_and(|old| old != &stamp)
    {
        cache_mut(state).clear_cards();
        cache_mut(state).stamp = Some(stamp);
    }
    if cache(state).capability.is_some()
        || cache(state).capability_request.is_some()
        || cache(state).capability_error.is_some()
    {
        return Task::none();
    }
    let request = Uuid::new_v4();
    cache_mut(state).capability_request = Some(request);
    let read = state.api_service.card_capabilities();
    Task::perform(
        async move { read.await.map_err(|e| e.to_string()) },
        move |result| {
            message(Message::CapabilitiesLoaded(request, login.clone(), result))
        },
    )
}

fn from_full(
    state: &State,
    id: MediaID,
    expected: Option<LibraryId>,
) -> Option<ResolvedMediaCard> {
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    let grant = authority.snapshot.as_ref()?;
    let record = state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(
            grant,
            None,
            &[QualifiedMediaQuery {
                media_id: id,
                expected_library: expected,
            }],
        )
        .ok()?
        .records
        .pop()
        .flatten()?;
    let (title, year, synopsis, poster_iid, backdrop_iid, theme_color, available_seasons, number_of_seasons) = match record.media {
        QualifiedMedia::Movie(y) => {
            let m = y.get();
            let d = &m.details;
            (
                m.title.to_string(),
                d.release_date
                    .as_ref()
                    .and_then(|s| s.as_str().get(..4)?.parse().ok()),
                d.overview
                    .as_ref()
                    .map(|s| s.as_str().chars().take(200).collect()),
                d.primary_poster_iid.as_ref().copied(),
                d.primary_backdrop_iid.as_ref().copied(),
                m.theme_color().map(str::to_owned),
                None,
                None,
            )
        }
        QualifiedMedia::Series(y) => {
            let s = y.get();
            let d = &s.details;
            (
                s.title.to_string(),
                None,
                d.overview
                    .as_ref()
                    .map(|s| s.as_str().chars().take(200).collect()),
                d.primary_poster_iid.as_ref().copied(),
                d.primary_backdrop_iid.as_ref().copied(),
                s.theme_color().map(str::to_owned),
                d.available_seasons.as_ref().map(|v| v.to_native()),
                d.number_of_seasons.as_ref().map(|v| v.to_native()),
            )
        }
        _ => return None,
    };
    Some(ResolvedMediaCard {
        media_id: id,
        library_id: Some(record.key.library_id),
        summary: Some(MediaCardSummary {
            title,
            year,
            synopsis,
            poster_iid,
            backdrop_iid,
            theme_color,
            available_seasons,
            number_of_seasons,
        }),
    })
}
fn active_stamp(state: &State) -> Option<&AllLibraryIndexStamp> {
    match state.domains.ui.state.scope {
        Scope::BrowseAll => all_libraries::applied(state).map(|a| &a.stamp),
        Scope::Library(id) => {
            scoped_indices::applied(state, id).map(|a| &a.stamp)
        }
        _ => None,
    }
}
/// Protect only the current Home visit's active typed identities. Identical
/// demand does not allocate or shrink containers again on each frame.
pub(crate) fn protect_home(state: &mut State, keys: &HashSet<MediaID>) {
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return;
    };
    let visit = crate::domains::ui::home_rows::runtime::controller(state)
        .rows
        .visit();
    if cache(state).home_protection.as_ref().is_some_and(|p| {
        p.visit == visit && p.authority.is_current(state) && p.keys == *keys
    }) {
        return;
    }
    let mut keys = keys.clone();
    keys.shrink_to_fit();
    let c = cache_mut(state);
    c.home_protection = Some(HomeProtection {
        authority,
        visit,
        keys,
    });
    c.trim();
}
pub(crate) fn release_home(state: &mut State) {
    let c = cache_mut(state);
    if c.home_protection.take().is_some() {
        c.trim();
    }
}
/// Pure preflight: replacement and negative entries count toward the same
/// global ceiling. No prior row or cache entry is published/removed on refusal.
pub(crate) fn home_fits(
    state: &State,
    response: &ferrex_player_api::home_rows::HomeRowsResponse,
    keys: &HashSet<MediaID>,
) -> bool {
    let incoming = response
        .wire
        .windows
        .iter()
        .flat_map(|row| &row.members)
        .map(|m| (m.media_id, m))
        .collect::<HashMap<_, _>>();
    let c = cache(state);
    let mut bytes = 0usize;
    for id in keys {
        let next = incoming
            .get(id)
            .map(|m| summary_entry_bytes(m.summary.as_ref()))
            .or_else(|| {
                c.entries
                    .get(id)
                    .filter(|e| e.stamp == response.wire.stamp)
                    .map(|e| e.bytes)
            })
            .unwrap_or(0);
        let Some(total) =
            bytes.checked_add(next).filter(|total| *total <= MAX_BYTES)
        else {
            return false;
        };
        bytes = total;
    }
    true
}
/// Only the Home controller calls this after admitting its exact captured
/// visit/query/stamp response. Curation's released lookup/ensure API is unchanged.
pub(crate) fn install_home(
    state: &mut State,
    response: &ferrex_player_api::home_rows::HomeRowsResponse,
    protected: &HashSet<MediaID>,
) {
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return;
    };
    let visit = crate::domains::ui::home_rows::runtime::controller(state)
        .rows
        .visit();
    let c = cache_mut(state);
    if c.stamp
        .as_ref()
        .is_some_and(|stamp| stamp != &response.wire.stamp)
    {
        c.clear_cards();
    }
    c.home_protection = Some(HomeProtection {
        authority: authority.clone(),
        visit,
        keys: protected.clone(),
    });
    c.authority = Some(authority);
    c.stamp = Some(response.wire.stamp.clone());
    c.receipt_fence = response.session_fence.clone();
    for member in response.wire.windows.iter().flat_map(|row| &row.members) {
        let card = ResolvedMediaCard {
            media_id: member.media_id,
            library_id: Some(member.library_id),
            summary: member.summary.clone(),
        };
        let bytes = retained_bytes(&card);
        c.tick.set(c.tick.get().wrapping_add(1));
        if let Some(old) = c.entries.remove(&card.media_id) {
            c.bytes -= old.bytes;
        }
        c.bytes += bytes;
        c.entries.insert(
            card.media_id,
            Entry {
                card,
                stamp: response.wire.stamp.clone(),
                touched: Cell::new(c.tick.get()),
                bytes,
            },
        );
    }
    c.trim();
}

/// Pure point lookup apart from bounded LRU touch. Never performs network I/O.
pub fn lookup(
    state: &State,
    id: MediaID,
    expected: Option<LibraryId>,
) -> Option<ResolvedMediaCard> {
    let c = cache(state);
    let active_stamp = active_stamp(state);
    if c.authority.as_ref().is_some_and(|a| a.is_current(state))
        && c.receipt_fence
            .as_ref()
            .is_none_or(CardSessionFence::is_current)
        && let Some(entry) = c.entries.get(&id)
        && c.stamp.as_ref() == Some(&entry.stamp)
        && active_stamp.is_none_or(|stamp| stamp == &entry.stamp)
    {
        c.tick.set(c.tick.get().wrapping_add(1));
        entry.touched.set(c.tick.get());
        return Some(
            if expected.is_some()
                && entry.card.library_id.is_some()
                && expected != entry.card.library_id
            {
                ResolvedMediaCard {
                    media_id: id,
                    library_id: None,
                    summary: None,
                }
            } else {
                entry.card.clone()
            },
        );
    }
    if state.domains.ui.state.scope == Scope::Home
        && crate::domains::ui::home_rows::runtime::managed(state)
    {
        return None;
    }
    from_full(state, id, expected)
}

fn owner(
    state: &State,
    ids: &[MediaID],
) -> Option<(
    Owner,
    Vec<(MediaID, Option<LibraryId>)>,
    Option<AllLibraryIndexStamp>,
)> {
    match state.domains.ui.state.view {
        ViewState::Library => match state.domains.ui.state.scope {
            Scope::BrowseAll => {
                let a = all_libraries::applied(state)?;
                let fallback = SurfaceState::default();
                let surface = super::retained(state)
                    .surfaces
                    .get(&SurfaceId::BrowseAll)
                    .unwrap_or(&fallback);
                let geometry = super::super::library::geometry(
                    state,
                    super::ViewMode::Wide,
                    state.window_size.width,
                );
                let visible =
                    a.index.visible(geometry, surface, MEDIA_CARDS_LIMIT);
                let expected = ids
                    .iter()
                    .map(|id| {
                        visible
                            .iter()
                            .find(|m| m.media_id == *id)
                            .map(|m| (*id, Some(m.library_id)))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some((
                    Owner::Browse {
                        surface: SurfaceId::BrowseAll,
                        request: a.request,
                    },
                    expected,
                    Some(a.stamp.clone()),
                ))
            }
            Scope::Library(id) => {
                if let Some(a) = scoped_indices::applied(state, id) {
                    return Some((
                        Owner::Browse {
                            surface: SurfaceId::Library(id),
                            request: a.request,
                        },
                        ids.iter().map(|media| (*media, Some(id))).collect(),
                        Some(a.stamp.clone()),
                    ));
                }
                let TabState::Library(tab) =
                    state.tab_manager.get_tab(TabId::Library(id))?
                else {
                    return None;
                };
                let a = tab
                    .query
                    .applied
                    .as_ref()
                    .filter(|a| a.authority.is_current(state))?;
                Some((
                    Owner::Browse {
                        surface: SurfaceId::Library(id),
                        request: a.request,
                    },
                    ids.iter().map(|media| (*media, Some(id))).collect(),
                    None,
                ))
            }
            _ => None,
        },
        ViewState::CollectionDetail { collection_id } => {
            let w = collections::collections_tab(state)?
                .workspaces
                .get(&collection_id)?;
            let input = w.library_input()?;
            let surface_id = SurfaceId::Collection(collection_id);
            let fallback = SurfaceState::default();
            let retained = super::retained(state);
            let surface =
                retained.surfaces.get(&surface_id).unwrap_or(&fallback);
            let layout = &state.domains.ui.state.scaled_layout;
            let geometry = super::SurfaceGeometry::new(
                retained.preferences.mode(surface_id),
                state.window_size.width - 32.0,
                layout.scale,
                layout.container_width,
                layout.poster_total_height + 2.0 * layout.v_animation_padding,
            );
            let window = geometry.visible(input.rows.len(), surface);
            let occurrences = input
                .rows
                .window(window)
                .filter(|m| {
                    ids.contains(&m.media_id)
                        && m.availability.status == Availability::Available
                })
                .take(MEDIA_CARDS_LIMIT)
                .map(|m| (m.item_key.clone(), m.media_id))
                .collect::<Vec<_>>();
            if ids
                .iter()
                .any(|id| !occurrences.iter().any(|(_, media)| media == id))
            {
                return None;
            }
            let expected = collections::member_media::expected_library(
                state,
                collection_id,
            );
            Some((
                Owner::Collection {
                    id: collection_id,
                    visit: w.media_hydration.visit,
                    revision: input.definition.summary.version.revision,
                    occurrences,
                },
                ids.iter().map(|id| (*id, expected)).collect(),
                None,
            ))
        }
        _ => None,
    }
}
fn owner_current(state: &State, captured: &Owner, ids: &[MediaID]) -> bool {
    match captured {
        Owner::Browse { surface: SurfaceId::BrowseAll, request } => {
            matches!(state.domains.ui.state.view, ViewState::Library)
                && state.domains.ui.state.scope == Scope::BrowseAll
                && all_libraries::applied(state).is_some_and(|a| a.request == *request)
        }
        Owner::Browse { surface: SurfaceId::Library(id), request } => {
            matches!(state.domains.ui.state.view, ViewState::Library)
                && state.domains.ui.state.scope == Scope::Library(*id)
                && scoped_indices::applied(state, *id).map_or_else(|| state.tab_manager.get_tab(TabId::Library(*id)).is_some_and(|tab| {
                    matches!(tab, TabState::Library(tab) if tab.query.applied.as_ref().is_some_and(|a| a.request == *request && a.authority.is_current(state)))
                }), |a| a.request == *request)
        }
        Owner::Collection { .. } => owner(state, ids).is_some_and(|(current, _, _)| &current == captured),
        _ => false,
    }
}
/// At most50 unique passive card IDs. No rich or unsupported-server fallback.
pub fn ensure(state: &mut State, ids: Vec<MediaID>) -> Task<DomainMessage> {
    if support(state) != Some(true)
        || cache(state).flight.is_some()
        || cache(state).error.is_some()
    {
        return Task::none();
    }
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return Task::none();
    };
    let Some(grant) = authority.snapshot.clone() else {
        return Task::none();
    };
    let mut seen = HashSet::new();
    let ids = ids
        .into_iter()
        .filter(|id| matches!(id, MediaID::Movie(_) | MediaID::Series(_)))
        .filter(|id| seen.insert(*id))
        .take(MEDIA_CARDS_LIMIT)
        .collect::<Vec<_>>();
    let Some((_, expected, _)) = owner(state, &ids) else {
        return Task::none();
    };
    let ids = ids
        .into_iter()
        .zip(expected)
        .filter_map(|(id, (_, library))| {
            (!cache(state).failed.contains(&id)
                && lookup(state, id, library).is_none())
            .then_some(id)
        })
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Task::none();
    }
    let Some((owner, expected, stamp)) = owner(state, &ids) else {
        return Task::none();
    };
    let request = CardSummaryRequest {
        authority: grant,
        wire: ResolveMediaCardsRequest {
            schema_version: MEDIA_CARDS_VERSION,
            request_id: Uuid::new_v4(),
            media_ids: ids,
            expected: stamp,
        },
    };
    if request.validate().is_err() {
        return Task::none();
    }
    let flight = Flight {
        request: request.clone(),
        authority,
        owner,
        expected,
    };
    cache_mut(state).flight = Some(flight.clone());
    let read = state.api_service.resolve_media_cards(request);
    Task::perform(
        async move { read.await.map_err(|e| e.to_string()) },
        move |result| message(Message::Loaded(flight.clone(), result)),
    )
}
/// Bound visible/overscan summaries for both server-owned Browse scopes.
pub(crate) fn ensure_browse(state: &mut State) -> Task<DomainMessage> {
    if !matches!(state.domains.ui.state.view, ViewState::Library)
        || super::retained(state).preferences.browse != super::ViewMode::Wide
    {
        return Task::none();
    }
    let Some(id) = super::current_surface(state) else {
        return Task::none();
    };
    let fallback = SurfaceState::default();
    let surface = super::retained(state)
        .surfaces
        .get(&id)
        .unwrap_or(&fallback);
    let geometry = super::super::library::geometry(
        state,
        super::ViewMode::Wide,
        state.window_size.width,
    );
    let ids = match state.domains.ui.state.scope {
        Scope::BrowseAll => all_libraries::applied(state)
            .map(|a| {
                a.index
                    .visible(geometry, surface, MEDIA_CARDS_LIMIT)
                    .into_iter()
                    .map(|m| m.media_id)
                    .collect()
            })
            .unwrap_or_default(),
        Scope::Library(library) => {
            if let Some(keys) = scoped_indices::keys(state, library) {
                geometry
                    .visible(keys.len(), surface)
                    .take(MEDIA_CARDS_LIMIT)
                    .map(|i| keys[i].media_id)
                    .collect()
            } else if let Some(TabState::Library(tab)) =
                state.tab_manager.get_tab(TabId::Library(library))
            {
                geometry
                    .visible(tab.cached_index_ids.len(), surface)
                    .take(MEDIA_CARDS_LIMIT)
                    .map(|i| match tab.library_type {
                        ferrex_core::player_prelude::LibraryType::Movies => {
                            MediaID::Movie(
                                ferrex_core::player_prelude::MovieID(
                                    tab.cached_index_ids[i],
                                ),
                            )
                        }
                        ferrex_core::player_prelude::LibraryType::Series => {
                            MediaID::Series(
                                ferrex_core::player_prelude::SeriesID(
                                    tab.cached_index_ids[i],
                                ),
                            )
                        }
                    })
                    .collect()
            } else {
                vec![]
            }
        }
        _ => vec![],
    };
    ensure(state, ids)
}
pub(crate) fn update(state: &mut State, value: Message) -> Task<DomainMessage> {
    match value {
        Message::CapabilitiesLoaded(request, login, result) => {
            if cache(state).capability_request != Some(request)
                || !same_login(&login, state)
            {
                return Task::none();
            }
            let c = cache_mut(state);
            c.capability_request = None;
            match result {
                Ok(caps) if caps.is_current() => { c.capability = Some(caps.supported); c.scoped_capability = Some(caps.library_scoped_indices); c.home_capability = Some(caps.home_row_windows); c.capability_fence = caps.session_fence; c.capability_error = None; }
                _ => c.capability_error = Some("Server capabilities could not be checked. Retry loading titles.".into()),
            }
        }
        Message::Loaded(flight, result) => {
            if cache(state)
                .flight
                .as_ref()
                .map(|f| f.request.wire.request_id)
                != Some(flight.request.wire.request_id)
            {
                return Task::none();
            }
            cache_mut(state).flight = None;
            if !flight.authority.is_current(state)
                || !owner_current(
                    state,
                    &flight.owner,
                    &flight.request.wire.media_ids,
                )
            {
                return Task::none();
            }
            let result = result.and_then(|response| {
                flight.request.validate_response(&response).map_err(|_| {
                    "Title summaries could not be verified".to_string()
                })?;
                if response.wire.items.iter().zip(&flight.expected).any(
                    |(item, (_, expected))| {
                        expected.is_some()
                            && item.library_id.is_some()
                            && *expected != item.library_id
                    },
                ) {
                    return Err("Title summary ownership changed".into());
                }
                Ok(response)
            });
            match result {
                Ok(response) => {
                    let c = cache_mut(state);
                    if c.stamp
                        .as_ref()
                        .is_some_and(|s| s != &response.wire.stamp)
                    {
                        c.clear_cards();
                    }
                    c.stamp = Some(response.wire.stamp.clone());
                    c.receipt_fence = response.session_fence;
                    c.error = None;
                    for card in response.wire.items {
                        let bytes = retained_bytes(&card);
                        c.tick.set(c.tick.get().wrapping_add(1));
                        if let Some(old) = c.entries.remove(&card.media_id) {
                            c.bytes -= old.bytes;
                        }
                        c.bytes += bytes;
                        c.entries.insert(
                            card.media_id,
                            Entry {
                                card,
                                stamp: response.wire.stamp.clone(),
                                touched: Cell::new(c.tick.get()),
                                bytes,
                            },
                        );
                    }
                    c.trim();
                }
                Err(_) => {
                    let c = cache_mut(state);
                    c.failed = flight
                        .request
                        .wire
                        .media_ids
                        .into_iter()
                        .take(MEDIA_CARDS_LIMIT)
                        .collect();
                    c.error = Some("Title summaries could not be loaded. Retry loading titles.".into());
                }
            }
        }
        Message::Retry => {
            let c = cache_mut(state);
            c.capability_error = None;
            c.failed.clear();
            c.error = None;
        }
    }
    Task::none()
}

#[cfg(test)]
#[path = "card_summaries_tests.rs"]
mod tests;
