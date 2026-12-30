//! Shared bounded presentation cache. Full references remain action-owned.
use super::SurfaceId;
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::library::startup::SessionScope,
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
            MEDIA_CARDS_LIMIT, MEDIA_CARDS_VERSION, MediaCardFacts,
            MediaCardSummary, ResolveMediaCardsRequest, ResolvedMediaCard,
        },
    },
    player_prelude::{LibraryId, MediaID, MediaOps},
};
use ferrex_player_api::media_cards::{
    CardCapabilities, CardReadError, CardSessionFence, CardSummaryRequest,
    CardSummaryResponse,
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
#[derive(Debug, Default)]
enum CapabilityState {
    #[default]
    Idle,
    Pending(Uuid),
    Ready(CardCapabilities),
    Failed(String),
}
#[derive(Debug, PartialEq, Eq)]
struct PosterWindow {
    order: Uuid,
    first: MediaID,
    last: MediaID,
    quality: ferrex_core::player_prelude::PosterSize,
}

#[derive(Debug, Default)]
pub struct Cache {
    login: Option<SessionScope>,
    authority: Option<ContentTaskAuthority>,
    capabilities: CapabilityState,
    receipt_fence: Option<CardSessionFence>,
    stamp: Option<AllLibraryIndexStamp>,
    entries: HashMap<MediaID, Entry>,
    bytes: usize,
    tick: Cell<u64>,
    flight: Option<Flight>,
    poster_window: Option<PosterWindow>,
    // Suppress reads against the rejected projection while its replacement
    // loads. Preserve this guard across stamp changes until a read succeeds.
    rejected_index: Option<(SurfaceId, Uuid)>,
    failed: HashSet<MediaID>,
    error: Option<String>,
}
#[derive(Debug, Clone)]
pub enum Message {
    CapabilitiesLoaded(Uuid, SessionScope, Result<CardCapabilities, String>),
    Loaded(Flight, Result<CardSummaryResponse, CardReadError>),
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
fn message(value: Message) -> DomainMessage {
    DomainMessage::Ui(LibraryUiMessage::CardSummaries(value).into())
}
impl Cache {
    fn clear_cards(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.stamp = None;
        self.receipt_fence = None;
        self.flight = None;
        self.failed.clear();
        self.error = None;
    }
    fn trim(&mut self) {
        while self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let Some(id) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched.get())
                .map(|(id, _)| *id)
            else {
                break;
            };
            if let Some(old) = self.entries.remove(&id) {
                self.bytes -= old.bytes;
            }
        }
        if self.entries.capacity() > 2 * MAX_ENTRIES {
            self.entries.shrink_to_fit();
        }
    }
}

/// None is pending, unknown, or failed; only explicit Some(false) allows legacy.
fn capabilities(state: &State) -> Option<&CardCapabilities> {
    let c = cache(state);
    if !c
        .login
        .as_ref()
        .is_some_and(|scope| scope.is_current(state))
    {
        return None;
    }
    match &c.capabilities {
        CapabilityState::Ready(caps) if caps.is_current() => Some(caps),
        _ => None,
    }
}
pub fn support(state: &State) -> Option<bool> {
    capabilities(state).map(|caps| caps.supported)
}
pub fn scoped_support(state: &State) -> Option<bool> {
    capabilities(state).map(|caps| caps.library_scoped_indices)
}
pub(crate) fn indexed_browse(state: &State) -> bool {
    support(state) == Some(true)
        && match state.domains.ui.state.scope {
            Scope::BrowseAll => true,
            Scope::Library(_) => scoped_support(state) == Some(true),
            _ => false,
        }
}

pub(crate) fn session_fence(state: &State) -> Option<CardSessionFence> {
    capabilities(state).and_then(|caps| caps.session_fence.clone())
}
pub fn pending_capabilities(state: &State) -> Option<Uuid> {
    match cache(state).capabilities {
        CapabilityState::Pending(id) => Some(id),
        _ => None,
    }
}
pub fn capability_error(state: &State) -> Option<&str> {
    match &cache(state).capabilities {
        CapabilityState::Failed(error) => Some(error),
        _ => None,
    }
}
pub(crate) fn invalidate_content(state: &mut State) {
    cache_mut(state).clear_cards();
}
pub fn error(state: &State) -> Option<&str> {
    if let Some(surface) = rejected_current(state)
        && !refresh_pending(state, surface)
    {
        return Some("The library changed. Retry loading titles.");
    }
    cache(state).error.as_deref()
}
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let Some(login) = SessionScope::capture(state) else {
        if cache(state).login.is_some() {
            *cache_mut(state) = Cache::default();
        }
        return Task::none();
    };
    if cache(state).login.as_ref() != Some(&login)
        || matches!(&cache(state).capabilities, CapabilityState::Ready(caps) if !caps.is_current())
    {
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
    cache_mut(state).authority = ContentTaskAuthority::capture(state);
    if let Some(stamp) = active_stamp(state).cloned()
        && cache(state).stamp.as_ref().is_some_and(|old| old != &stamp)
    {
        cache_mut(state).clear_cards();
        cache_mut(state).stamp = Some(stamp);
    }
    if !matches!(cache(state).capabilities, CapabilityState::Idle) {
        return Task::none();
    }
    let request = Uuid::new_v4();
    cache_mut(state).capabilities = CapabilityState::Pending(request);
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
    let rating =
        |v: f32| (0.0..=10.0).contains(&v).then(|| (v * 10.).round() as u8);
    let certification = |s: &str| (s.len() <= 16).then(|| s.to_owned());
    let (
        title,
        year,
        synopsis,
        poster_iid,
        backdrop_iid,
        theme_color,
        available_seasons,
        number_of_seasons,
        facts,
    ) = match record.media {
        QualifiedMedia::Movie(y) => {
            let m = y.get();
            let d = &m.details;
            let video = m.file.media_file_metadata.as_ref();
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
                MediaCardFacts {
                    runtime_minutes: d.runtime.as_ref().map(|v| v.to_native()),
                    rating_tenths: d
                        .vote_average
                        .as_ref()
                        .and_then(|v| rating(v.to_native())),
                    content_rating: d
                        .content_rating
                        .as_ref()
                        .and_then(|s| certification(s.as_str())),
                    resolution: video
                        .and_then(|v| v.height.as_ref())
                        .map(|v| v.to_native()),
                    bitrate: video
                        .and_then(|v| v.bitrate.as_ref())
                        .map(|v| v.to_native()),
                    file_size: Some(m.file.size.to_native()),
                    genres: d
                        .genres
                        .iter()
                        .take(2)
                        .map(|g| g.name.as_str())
                        .filter(|name| name.len() <= 48)
                        .map(str::to_owned)
                        .collect(),
                },
            )
        }
        QualifiedMedia::Series(y) => {
            let s = y.get();
            let d = &s.details;
            (
                s.title.to_string(),
                d.first_air_date
                    .as_ref()
                    .and_then(|date| date.as_str().get(..4)?.parse().ok()),
                d.overview
                    .as_ref()
                    .map(|s| s.as_str().chars().take(200).collect()),
                d.primary_poster_iid.as_ref().copied(),
                d.primary_backdrop_iid.as_ref().copied(),
                s.theme_color().map(str::to_owned),
                d.available_seasons.as_ref().map(|v| v.to_native()),
                d.number_of_seasons.as_ref().map(|v| v.to_native()),
                MediaCardFacts {
                    rating_tenths: d
                        .vote_average
                        .as_ref()
                        .and_then(|v| rating(v.to_native())),
                    content_rating: d
                        .content_rating
                        .as_ref()
                        .and_then(|s| certification(s.as_str())),
                    genres: d
                        .genres
                        .iter()
                        .take(2)
                        .map(|g| g.name.as_str())
                        .filter(|name| name.len() <= 48)
                        .map(str::to_owned)
                        .collect(),
                    ..Default::default()
                },
            )
        }
        _ => return None,
    };
    Some(ResolvedMediaCard {
        media_id: id,
        library_id: Some(record.key.library_id),
        summary: Some(MediaCardSummary {
            facts,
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
// A collection can open over Home or either Browse grid. The shell keeps
// that scope for Back. The collection owns its member reads and can use a
// qualified local record regardless of the return destination.
fn card_scope(state: &State) -> Scope {
    if matches!(
        state.domains.ui.state.view,
        ViewState::CollectionDetail { .. }
    ) {
        Scope::Collections
    } else {
        state.domains.ui.state.scope
    }
}
fn active_index(state: &State) -> Option<&all_libraries::AppliedIndex> {
    match card_scope(state) {
        Scope::BrowseAll => all_libraries::applied(state),
        Scope::Library(id) => {
            scoped_indices::applied(state, id).map(AsRef::as_ref)
        }
        _ => None,
    }
}

fn active_stamp(state: &State) -> Option<&AllLibraryIndexStamp> {
    active_index(state).map(|index| &index.stamp)
}

fn rejected_current(state: &State) -> Option<SurfaceId> {
    if !matches!(state.domains.ui.state.view, ViewState::Library) {
        return None;
    }
    let (surface, request) = cache(state).rejected_index?;
    (super::current_surface(state) == Some(surface)
        && active_index(state)?.request == request)
        .then_some(surface)
}
fn refresh_pending(state: &State, surface: SurfaceId) -> bool {
    match surface {
        SurfaceId::BrowseAll => all_libraries::pending_request(state).is_some(),
        SurfaceId::Library(id) => {
            matches!(state.tab_manager.get_tab(TabId::Library(id)),Some(TabState::Library(tab)) if tab.query.in_flight.is_some())
        }
        _ => false,
    }
}

impl Cache {
    fn current(state: &State) -> Option<&Self> {
        let c = cache(state);
        (c.authority.as_ref().is_some_and(|a| a.is_current(state))
            && c.receipt_fence
                .as_ref()
                .is_none_or(CardSessionFence::is_current)
            && active_stamp(state)
                .is_none_or(|stamp| c.stamp.as_ref() == Some(stamp)))
        .then_some(c)
    }

    fn touch(&self, id: MediaID) -> Option<&ResolvedMediaCard> {
        let entry = self.entries.get(&id)?;
        if self.stamp.as_ref() != Some(&entry.stamp) {
            return None;
        }
        self.tick.set(self.tick.get().wrapping_add(1));
        entry.touched.set(self.tick.get());
        Some(&entry.card)
    }
}

/// Pure point lookup apart from bounded LRU touch. Never performs network I/O.
pub fn lookup(
    state: &State,
    id: MediaID,
    expected: Option<LibraryId>,
) -> Option<ResolvedMediaCard> {
    if let Some(card) = Cache::current(state).and_then(|c| c.touch(id)) {
        return Some(
            if expected.is_some()
                && card.library_id.is_some()
                && expected != card.library_id
            {
                ResolvedMediaCard {
                    media_id: id,
                    library_id: None,
                    summary: None,
                }
            } else {
                card.clone()
            },
        );
    }
    if card_scope(state) == Scope::Home {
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
                let mut surface = super::retained(state)
                    .surfaces
                    .get(&SurfaceId::BrowseAll)
                    .cloned()
                    .unwrap_or_default();
                let geometry = if state.interface_mode.is_tenfoot() {
                    surface.viewport_height = crate::domains::ui::views::tenfoot::browse::viewport_height(state);
                    crate::domains::ui::views::tenfoot::browse::geometry(
                        state,
                        super::retained(state)
                            .preferences
                            .mode(SurfaceId::BrowseAll),
                        crate::domains::ui::views::tenfoot::content_width(
                            state,
                        ),
                    )
                } else {
                    super::super::library::geometry(
                        state,
                        super::retained(state)
                            .preferences
                            .mode(SurfaceId::BrowseAll),
                        state.window_size.width,
                    )
                };
                // First visible occurrence wins, exactly like a linear
                // `find`: the same media id may appear in two libraries.
                let mut visible = HashMap::new();
                for m in a.index.visible(geometry, &surface, MAX_ENTRIES) {
                    visible.entry(m.media_id).or_insert(m.library_id);
                }
                let expected = ids
                    .iter()
                    .map(|id| {
                        visible.get(id).map(|library| (*id, Some(*library)))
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
            let (window, _) = collections::member_media::window(
                state,
                collection_id,
                input.rows.len(),
            );
            let occurrences = input
                .rows
                .window(window)
                .filter(|m| {
                    ids.contains(&m.media_id)
                        && m.availability.status == Availability::Available
                })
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
/// Send at most 50 missing identities at a time. A large poster window may
/// span several batches. Count misses after checking the resident cache so
/// the first batch cannot starve the remaining rows.
pub fn ensure(state: &mut State, ids: Vec<MediaID>) -> Task<DomainMessage> {
    if support(state) != Some(true)
        || cache(state).flight.is_some()
        || cache(state).error.is_some()
        || rejected_current(state).is_some()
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
        .take(MAX_ENTRIES)
        .collect::<Vec<_>>();
    let Some((_, expected, _)) = owner(state, &ids) else {
        return Task::none();
    };
    // This path also runs on pointer motion. Check the receipt once per
    // window without cloning titles or descriptions, and check the remaining
    // identities under one qualified repository read.
    let current = Cache::current(state);
    let missing = expected
        .into_iter()
        .filter(|(id, _)| {
            !cache(state).failed.contains(id)
                && current.and_then(|c| c.touch(*id)).is_none()
        })
        .map(|(media_id, expected_library)| QualifiedMediaQuery {
            media_id,
            expected_library,
        })
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Task::none();
    }
    let records = if card_scope(state) == Scope::Home {
        None
    } else {
        state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(&grant, None, &missing)
            .ok()
    };
    let ids = missing
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            records
                .as_ref()
                .and_then(|r| r.records.get(*i))
                .is_none_or(Option::is_none)
        })
        .map(|(_, query)| query.media_id)
        .take(MEDIA_CARDS_LIMIT)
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
    Task::perform(read, move |result| {
        message(Message::Loaded(flight.clone(), result))
    })
}
#[cfg(test)]
thread_local! {
    /// Test-only witness for the one-demand-per-reducer-tail invariant.
    static ENSURE_BROWSE_CALLS: Cell<usize> = const { Cell::new(0) };
}
fn browse_viewport(
    state: &State,
) -> Option<(super::SurfaceGeometry, super::SurfaceState)> {
    if !matches!(state.domains.ui.state.view, ViewState::Library) {
        return None;
    }
    let id = super::current_surface(state)?;
    let mode = super::retained(state).preferences.mode(id);
    if support(state) != Some(true)
        || (!state.interface_mode.is_tenfoot()
            && mode == super::ViewMode::Posters
            && !indexed_browse(state))
    {
        return None;
    }
    let mut surface = super::retained(state)
        .surfaces
        .get(&id)
        .cloned()
        .unwrap_or_default();
    if state.interface_mode.is_tenfoot() {
        surface.viewport_height =
            crate::domains::ui::views::tenfoot::browse::viewport_height(state);
    }
    let geometry = if state.interface_mode.is_tenfoot() {
        crate::domains::ui::views::tenfoot::browse::geometry(
            state,
            mode,
            crate::domains::ui::views::tenfoot::content_width(state),
        )
    } else {
        super::super::library::geometry(state, mode, state.window_size.width)
    };
    Some((geometry, surface))
}

/// A short prefix helps a cold first viewport only. A retained index or
/// scroll offset already has its own window, handled by ensure_browse.
pub(crate) fn first_cards(state: &State) -> usize {
    if active_stamp(state).is_some() || !indexed_browse(state) {
        return 0;
    }
    let Some((geometry, surface)) = browse_viewport(state) else {
        return 0;
    };
    if surface.scroll_y > 0.0 {
        return 0;
    }
    geometry.visible(MEDIA_CARDS_LIMIT, &surface).len()
}

/// Only a successfully installed index can own inline cards. Rebuild the
/// expected identities from its ordered, authorized keys. Ignore an invalid
/// prefix and let the normal window demand fill any remaining holes.
pub(crate) fn install_first(
    state: &mut State,
    request: Uuid,
    response: CardSummaryResponse,
) {
    if !matches!(state.domains.ui.state.view, ViewState::Library)
        || !indexed_browse(state)
    {
        return;
    }
    let applied = active_index(state);
    let Some(applied) = applied.filter(|a| a.request == request) else {
        return;
    };
    let Some(authority) = applied.authority.snapshot.clone() else {
        return;
    };
    let keys = applied
        .index
        .movies
        .iter()
        .chain(&applied.index.series)
        .take(response.wire.items.len().min(MEDIA_CARDS_LIMIT));
    if keys.clone().zip(&response.wire.items).any(|(key, item)| {
        item.library_id.is_some_and(|id| id != key.library_id)
    }) {
        return;
    }
    let expected = CardSummaryRequest {
        authority,
        wire: ResolveMediaCardsRequest {
            schema_version: MEDIA_CARDS_VERSION,
            request_id: request,
            media_ids: keys.map(|key| key.media_id).collect(),
            expected: Some(applied.stamp.clone()),
        },
    };
    if expected.validate_response(&response).is_ok() {
        store(state, response);
    }
}

/// Bound visible/overscan summaries for both server-owned Browse scopes.
pub(crate) fn ensure_browse(state: &mut State) -> Task<DomainMessage> {
    #[cfg(test)]
    ENSURE_BROWSE_CALLS.with(|calls| calls.set(calls.get() + 1));
    let Some((geometry, surface)) = browse_viewport(state) else {
        set_poster_window(state, None);
        return Task::none();
    };
    let ids: Vec<MediaID> = match state.domains.ui.state.scope {
        Scope::BrowseAll => all_libraries::applied(state)
            .map(|a| {
                a.index
                    .visible(geometry, &surface, MAX_ENTRIES)
                    .into_iter()
                    .map(|m| m.media_id)
                    .collect()
            })
            .unwrap_or_default(),
        Scope::Library(library) => {
            if let Some(keys) = scoped_indices::keys(state, library) {
                geometry
                    .visible(keys.len(), &surface)
                    .take(MAX_ENTRIES)
                    .map(|i| keys[i].media_id)
                    .collect()
            } else if indexed_browse(state) {
                vec![]
            } else if let Some(TabState::Library(tab)) =
                state.tab_manager.get_tab(TabId::Library(library))
            {
                geometry
                    .visible(tab.cached_index_ids.len(), &surface)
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
    let window = ids.first().zip(ids.last()).and_then(|(&first, &last)| {
        let surface = super::current_surface(state)?;
        if state.interface_mode.is_tenfoot()
            || super::retained(state).preferences.mode(surface)
                != super::ViewMode::Posters
        {
            return None;
        }
        Some(PosterWindow {
            order: active_index(state)?.request,
            first,
            last,
            quality: state.domains.settings.display.library_poster_quality,
        })
    });
    set_poster_window(state, window);
    ensure(state, ids)
}

// React to a new range immediately, including a fully cached destination
// or a jump whose summaries have not arrived. No queue work on other ticks.
fn set_poster_window(state: &mut State, window: Option<PosterWindow>) {
    if cache(state).poster_window == window {
        return;
    }
    let active = window.is_some();
    cache_mut(state).poster_window = window;
    if active {
        queue_posters(state);
    } else {
        state.image_service.replace_browse_posters(Vec::new());
    }
}

fn store(state: &mut State, response: CardSummaryResponse) {
    let c = cache_mut(state);
    if c.stamp.as_ref().is_some_and(|s| s != &response.wire.stamp) {
        c.clear_cards();
    }
    c.stamp = Some(response.wire.stamp.clone());
    c.receipt_fence = response.session_fence;
    c.rejected_index = None;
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
    queue_posters(state);
}

// Publish a window together before constructing individual widgets. A
// reply can still own the order after a jump. Only the current window may
// launch images, including when the reply contained the original prefix.
fn queue_posters(state: &State) {
    use ferrex_core::player_prelude::{ImageRequest, ImageSize};
    if !indexed_browse(state) {
        return;
    }
    let Some((_, keys)) =
        super::wide_images::window(state, super::ViewMode::Posters)
    else {
        return;
    };
    let Some(current) = Cache::current(state) else {
        state.image_service.replace_browse_posters(Vec::new());
        return;
    };
    let size = ImageSize::Poster(
        state.domains.settings.display.library_poster_quality,
    );
    let window = keys
        .into_iter()
        .filter_map(|(key, priority)| {
            let card = current.touch(key.media_id)?;
            if card.library_id != Some(key.library_id) {
                return None;
            }
            let poster = card.summary.as_ref()?.poster_iid?;
            Some(ImageRequest::new(poster, size).with_priority(priority))
        })
        .collect();
    state.image_service.replace_browse_posters(window);
}

/// Recover once without losing the current order, scroll or filter draft.
/// A newer user query already in progress owns the replacement index.
fn refresh_index(state: &mut State, surface: SurfaceId) -> Task<DomainMessage> {
    if refresh_pending(state, surface) {
        return Task::none();
    }
    match surface {
        SurfaceId::BrowseAll => all_libraries::retry(state),
        SurfaceId::Library(id) => {
            if let Some(TabState::Library(tab)) =
                state.tab_manager.get_tab_mut(TabId::Library(id))
            {
                tab.query.needs_reapply = true;
                return scoped_indices::reconcile(state);
            }
            Task::none()
        }
        _ => Task::none(),
    }
}

pub(crate) fn update(state: &mut State, value: Message) -> Task<DomainMessage> {
    match value {
        Message::CapabilitiesLoaded(request, login, result) => {
            if !matches!(cache(state).capabilities, CapabilityState::Pending(id) if id == request)
            {
                return Task::none();
            }
            cache_mut(state).capabilities = CapabilityState::Idle;
            if !login.is_current(state) {
                return Task::none();
            }
            cache_mut(state).capabilities = match result {
                Ok(caps) if caps.is_current() => CapabilityState::Ready(caps),
                _ => CapabilityState::Failed("Server capabilities could not be checked. Retry loading titles.".into()),
            };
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
            if let Err(CardReadError::IndexChanged) = &result
                && let Owner::Browse { surface, request } = &flight.owner
                && flight.request.wire.expected.is_some()
                && flight.request.wire.expected.as_ref() == active_stamp(state)
            {
                let previous = cache_mut(state)
                    .rejected_index
                    .replace((*surface, *request));
                if previous.is_some_and(|(id, _)| id == *surface) {
                    return Task::none();
                }
                return refresh_index(state, *surface);
            }
            let result = result.and_then(|response| {
                flight
                    .request
                    .validate_response(&response)
                    .map_err(|_| CardReadError::Unavailable)?;
                if response.wire.items.iter().zip(&flight.expected).any(
                    |(item, (_, expected))| {
                        expected.is_some()
                            && item.library_id.is_some()
                            && *expected != item.library_id
                    },
                ) {
                    return Err(CardReadError::Unavailable);
                }
                Ok(response)
            });
            match result {
                Ok(response) => store(state, response),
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
            // Retrying against the known rejected stamp would always fail.
            if let Some(surface) = rejected_current(state) {
                return refresh_index(state, surface);
            }
            let c = cache_mut(state);
            if matches!(c.capabilities, CapabilityState::Failed(_)) {
                c.capabilities = CapabilityState::Idle;
            }
            c.failed.clear();
            c.error = None;
        }
    }
    Task::none()
}

#[cfg(test)]
#[path = "card_summaries_tests.rs"]
mod tests;

// Reducer-tail ownership of Wide summary demand, witnessed by the
// `#[cfg(test)]` `ENSURE_BROWSE_CALLS` counter in `ensure_browse`.
#[cfg(test)]
mod tail_tests {
    use super::*;
    use ferrex_core::{
        api::types::catalog_indices::{
            CatalogPartitionCount, CatalogPartitionCounts,
        },
        domain::content_access::ContentAccessSnapshot,
        player_prelude::MovieID,
    };
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
    use std::sync::Arc;

    /// Supported-summary Wide All Browse with an applied index and no flight.
    async fn wide_browse_all(count: usize) -> State {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user: user.clone(),
                mode: AuthenticationMode::Online,
            };
        let now = chrono::Utc::now();
        let library = LibraryId(Uuid::from_u128(5));
        state.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ContentAccessSnapshot {
                    account_id: user.id,
                    server_id: Uuid::from_u128(2),
                    policy_revision: 3,
                    corpus_revision: 4,
                    permitted_library_ids: vec![library],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        crate::connection::testing::bind(&mut state);
        state.domains.ui.state.scope = Scope::BrowseAll;
        state.domains.ui.state.view = ViewState::Library;
        state.window_size = iced::Size::new(1280., 900.);
        let authority = ContentTaskAuthority::capture(&state).unwrap();
        let grant = authority.snapshot.as_ref().unwrap();
        let stamp = AllLibraryIndexStamp {
            account_id: grant.account_id,
            server_id: grant.server_id,
            policy_revision: 3,
            corpus_revision: 4,
            catalog_sequence: 7,
            watch_sequence: 8,
        };
        let movies = (0..count)
            .map(|i| super::super::MediaKey {
                library_id: library,
                media_id: MediaID::Movie(MovieID(Uuid::from_u128(
                    10 + i as u128,
                ))),
            })
            .collect();
        super::super::retained_mut(&mut state).browse_all.applied =
            Some(Arc::new(all_libraries::AppliedIndex {
                sort_groups: vec![],
                sort_values: vec![],
                authority,
                request: Uuid::new_v4(),
                filters: all_libraries::draft_spec(&state),
                stamp,
                counts: CatalogPartitionCounts {
                    movies: CatalogPartitionCount {
                        total: count,
                        matched: count,
                    },
                    series: CatalogPartitionCount {
                        total: 0,
                        matched: 0,
                    },
                },
                normalized_query: None,
                observation: None,
                index: super::super::index::BrowseIndex {
                    movies,
                    series: vec![],
                },
            }));
        super::super::retained_mut(&mut state).preferences.browse =
            super::super::ViewMode::Wide;
        drop(reconcile(&mut state));
        let request = pending_capabilities(&state).unwrap();
        let login = cache(&state).login.clone().unwrap();
        drop(update(
            &mut state,
            Message::CapabilitiesLoaded(
                request,
                login,
                Ok(CardCapabilities {
                    supported: true,
                    library_scoped_indices: true,
                    session_fence: None,
                    home_row_windows: false,
                }),
            ),
        ));
        assert_eq!(support(&state), Some(true));
        assert!(cache(&state).flight.is_none());
        state
    }

    #[tokio::test(flavor = "current_thread")]
    async fn one_wide_browse_all_reducer_tail_demands_summaries_once() {
        let mut state = wide_browse_all(120).await;
        assert!(
            crate::domains::library::startup::poster_ready(&state),
            "fixture must reach the All-libraries hydration owner"
        );
        // The All-libraries hydration owner no longer issues supported Wide
        // demand itself; the reducer tail (`update.rs`) owns it.
        drop(all_libraries::hydration::ensure(&mut state));
        assert!(cache(&state).flight.is_none());
        ENSURE_BROWSE_CALLS.with(|calls| calls.set(0));
        drop(crate::update::update(&mut state, DomainMessage::NoOp));
        assert_eq!(ENSURE_BROWSE_CALLS.with(Cell::get), 1);
        // The single tail call still issues the bounded visible demand.
        let flight = cache(&state).flight.as_ref().expect("summary demand");
        assert!(!flight.request.wire.media_ids.is_empty());
        assert!(flight.request.wire.media_ids.len() <= MEDIA_CARDS_LIMIT);
    }
}
