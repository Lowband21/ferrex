//! Bounded server Home projection. Row occurrences never invent a library owner.
#[cfg(test)]
pub(crate) mod tests;
use super::super::presentation::{ChannelProjection, desktop_media_mode};
use crate::domains::ui::views::library_surface::ViewMode;
use crate::infra::shader_widgets::poster::{PosterInstanceKey, PosterOwner};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    state::State,
};
use ferrex_core::{
    api::types::{
        discovery::DiscoveryItem,
        home::{HomeResponse, HomeRow, HomeRowKind},
    },
    player_prelude::MediaID,
};
use ferrex_player_api::home_layout::{
    HomeLayoutReadRequest, HomeLayoutReadResponse,
};
use ferrex_player_foundation::repository::RepositoryError;
use iced::Task;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SnapshotKey {
    pub account_id: Uuid,
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub layout_revision: i64,
    pub catalog_revision: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OccurrenceKey {
    pub snapshot: SnapshotKey,
    pub row_key: String,
    pub ordinal: usize,
    pub media_id: MediaID,
}
impl OccurrenceKey {
    /// A cache/focus identity only. Domain commands use the typed media_id.
    pub fn presentation_id(&self) -> String {
        format!(
            "home-layout:{:?}:{}:{}:{}:{:?}",
            self.snapshot,
            self.row_key,
            self.ordinal,
            self.snapshot.layout_revision,
            self.media_id
        )
    }
}
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// A new read can change smart collection contents without changing layout.
    pub(crate) catalog_visit: Uuid,
    pub key: SnapshotKey,
    response: Option<HomeLayoutReadResponse>,
    preview: Option<HomeResponse>,
    authority: ContentTaskAuthority,
    channels: Option<Arc<ChannelProjection>>,
}
impl Snapshot {
    pub fn wire(&self) -> &HomeResponse {
        self.response
            .as_ref()
            .map(|response| &response.wire)
            .or(self.preview.as_ref())
            .expect("Home projection")
    }
    fn current(&self, state: &State) -> bool {
        self.authority.server_url == state.server_url
            && self.authority.is_current(state)
            && state.content_access.as_ref().is_some_and(|grant| {
                self.response.as_ref().map_or_else(
                    || grant.is_current(crate::host_now()),
                    |response| response.is_current(grant),
                )
            })
    }
    pub fn occurrences<'a>(
        &'a self,
        row: &'a HomeRow,
    ) -> impl Iterator<Item = (OccurrenceKey, &'a DiscoveryItem)> {
        row.items.iter().enumerate().map(move |(ordinal, item)| {
            (
                OccurrenceKey {
                    snapshot: self.key.clone(),
                    row_key: row.row_key.clone(),
                    ordinal,
                    media_id: item.media_id,
                },
                item,
            )
        })
    }
}
#[derive(Debug, Default)]
pub struct StateData {
    snapshot: Option<Snapshot>,
    pending: Option<Read>,
    pub error: Option<String>,
    visit: Uuid,
    generation: u64,
    refresh_required: bool,
    last_read_failed: bool,
    scene: Option<(Option<iced::window::Id>, crate::state::InterfaceMode)>,
    desktop_visibility: Option<DesktopVisibility>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DesktopVisibilityKey {
    snapshot: SnapshotKey,
    visit: Uuid,
    generation: u64,
    window: iced::window::Id,
    input: u64,
    width: u32,
    height: u32,
    scale: u32,
}
#[derive(Debug, Clone)]
pub(crate) struct DesktopVisibilityContext {
    pub key: DesktopVisibilityKey,
}
impl DesktopVisibilityContext {
    fn current(&self, state: &State) -> bool {
        desktop_visibility_context(state).is_some_and(|c| c.key == self.key)
    }
}
#[derive(Debug, Clone)]
pub struct DesktopVisibility {
    context: DesktopVisibilityContext,
    visible: Vec<OccurrenceKey>,
}
pub(crate) fn desktop_visibility_context(
    state: &State,
) -> Option<DesktopVisibilityContext> {
    use crate::domains::ui::windows::WindowKind;
    let layout = &state.domains.ui.state.home_rows.layout;
    // A refresh keeps the retained cards drawn: the key below carries the
    // snapshot and generation, so reports from before an invalidation are
    // still refused.
    if state.interface_mode.is_tenfoot() || !current_scene(state) {
        return None;
    }
    Some(DesktopVisibilityContext {
        key: DesktopVisibilityKey {
            snapshot: snapshot(state)?.key.clone(),
            visit: layout.visit,
            generation: layout.generation,
            window: state.windows.get(WindowKind::Main)?,
            input: state.focus.input_generation(),
            width: state.window_size.width.to_bits(),
            height: state.window_size.height.to_bits(),
            scale: state.domains.ui.state.scaled_layout.scale.to_bits(),
        },
    })
}
pub(crate) fn desktop_visibility_message(
    context: DesktopVisibilityContext,
    visible: Vec<OccurrenceKey>,
) -> crate::domains::ui::messages::UiMessage {
    crate::domains::ui::library_ui::LibraryUiMessage::HomeRows(
        super::Message::LayoutVisible(DesktopVisibility { context, visible }),
    )
    .into()
}
pub(crate) fn install_desktop_visibility(
    state: &mut State,
    report: DesktopVisibility,
) {
    if report.context.current(state)
        && report
            .visible
            .iter()
            .all(|key| occurrence(state, key).is_some())
    {
        state.domains.ui.state.home_rows.layout.desktop_visibility =
            Some(report);
        state.domains.ui.state.home_rows.image_at = None;
    }
}
/// A missing measurement and an observed empty viewport differ. The first
/// frame may draw the bounded carousel window from resident data. Only a
/// current measurement may generate network demand.
pub(crate) fn desktop_measurement(state: &State) -> Option<&[OccurrenceKey]> {
    state
        .domains
        .ui
        .state
        .home_rows
        .layout
        .desktop_visibility
        .as_ref()
        .filter(|v| v.context.current(state))
        .map(|v| v.visible.as_slice())
}
pub(crate) fn desktop_visible(state: &State) -> &[OccurrenceKey] {
    desktop_measurement(state).unwrap_or_default()
}
pub(crate) fn desktop_slot_id(key: &OccurrenceKey) -> iced::widget::Id {
    iced::widget::Id::from(format!(
        "desktop-home-slot:{}",
        key.presentation_id()
    ))
}
#[derive(Debug, Clone, Copy)]
pub enum ReadFailure {
    RetryGateway,
    Unavailable,
}
#[derive(Debug, Clone)]
pub struct Read {
    request_id: Uuid,
    visit: Uuid,
    generation: u64,
    authority: ContentTaskAuthority,
    scene: (Option<iced::window::Id>, crate::state::InterfaceMode),
}
pub fn snapshot(state: &State) -> Option<&Snapshot> {
    let snapshot = state.domains.ui.state.home_rows.layout.snapshot.as_ref()?;
    snapshot.current(state).then_some(snapshot)
}
/// Original server row order is retained. Hidden rows stay in the snapshot and
/// are omitted only from this viewing iterator, including hidden unavailable rows.
pub fn visible_rows(state: &State) -> impl Iterator<Item = &HomeRow> {
    snapshot(state)
        .into_iter()
        .flat_map(|snapshot| snapshot.wire().rows.iter())
        .filter(|row| !row.hidden && row.kind != HomeRowKind::Channels)
}
/// Keep the last authorized row geometry during a same-visit refresh. This
/// cannot authorize requests or actions. Those require selected_source.
pub(super) fn displayed_source(
    state: &State,
) -> Option<&Arc<ChannelProjection>> {
    if !current_scene(state) {
        return None;
    }
    snapshot(state)?.channels.as_ref()
}

/// Only the accepted, settled source-aware snapshot can enroll Home slots.
pub(super) fn selected_source(
    state: &State,
) -> Option<&Arc<ChannelProjection>> {
    let layout = &state.domains.ui.state.home_rows.layout;
    if layout.pending.is_some()
        || layout.refresh_required
        || home_scene(state) != layout.scene
    {
        return None;
    }
    snapshot(state)?.channels.as_ref()
}
pub(super) fn sources_supported(state: &State) -> bool {
    snapshot(state).is_some_and(|s| s.wire().schema_version == 2)
}
pub(super) fn current_scene(state: &State) -> bool {
    let layout = &state.domains.ui.state.home_rows.layout;
    home_scene(state).is_some() && home_scene(state) == layout.scene
}
fn home_scene(
    state: &State,
) -> Option<(Option<iced::window::Id>, crate::state::InterfaceMode)> {
    use crate::domains::ui::{
        shell_ui,
        windows::{PlayerOverlayWindowState, WindowKind},
    };
    (super::active(state)
        && state.is_authenticated
        && state.domains.auth.state.is_authenticated
        && !state.endpoint.draining()
        && !state.domains.search.state.presentation.is_open()
        && !state.domains.ui.state.collection_save.visible
        && !crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        // A retained couch return point must not suspend Home after the user
        // deliberately navigates there in the same-app Desktop editor.
        && (!shell_ui::tenfoot::editor_active(state)
            || !state.interface_mode.is_tenfoot())
        && !crate::domains::ui::views::tenfoot::access::server_editing(state)
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && state.windows.player_overlay_state()
            == PlayerOverlayWindowState::Closed)
        .then_some((state.windows.get(WindowKind::Main), state.interface_mode))
}
pub fn occurrence<'a>(
    state: &'a State,
    key: &OccurrenceKey,
) -> Option<&'a DiscoveryItem> {
    Some(row_item(state, key)?.1)
}

pub(in crate::domains::ui::home_rows) fn row_item<'a>(
    state: &'a State,
    key: &OccurrenceKey,
) -> Option<(&'a HomeRow, &'a DiscoveryItem)> {
    let snapshot = snapshot(state)?;
    if snapshot.key != key.snapshot {
        return None;
    }
    let row = snapshot
        .wire()
        .rows
        .iter()
        .find(|row| row.row_key == key.row_key && !row.hidden)?;
    row.items
        .get(key.ordinal)
        .filter(|item| item.media_id == key.media_id)
        .map(|item| (row, item))
}
pub fn authority(
    state: &State,
    key: &OccurrenceKey,
) -> Option<ContentTaskAuthority> {
    let snapshot = snapshot(state)?;
    snapshot.response.as_ref()?;
    artwork_authority(state, key)
}
/// Presentation-only authority also admits isolated preview artwork. Server
/// actions continue to require `authority`, including its accepted response.
pub(crate) fn artwork_authority(
    state: &State,
    key: &OccurrenceKey,
) -> Option<ContentTaskAuthority> {
    occurrence(state, key)?;
    Some(snapshot(state)?.authority.clone())
}
pub fn visit(state: &State) -> Uuid {
    state.domains.ui.state.home_rows.layout.visit
}
pub fn generation(state: &State) -> u64 {
    state.domains.ui.state.home_rows.layout.generation
}
pub fn poster_key(visit: Uuid, key: &OccurrenceKey) -> PosterInstanceKey {
    PosterInstanceKey::new(
        *key.media_id.as_uuid(),
        Some(super::row_key(&key.row_key)),
    )
    .with_owner(PosterOwner::Home)
    .with_item_identity(Some(format!(
        "home-layout:{visit}:{}",
        key.presentation_id()
    )))
}
/// The controller can turn a Home poster in either layout. On desktop
/// only a portrait card has a back face.
pub(in crate::domains::ui::home_rows) fn uses_poster_menu(
    state: &State,
    kind: HomeRowKind,
) -> bool {
    state.interface_mode.is_tenfoot()
        || desktop_media_mode(kind) == ViewMode::Posters
}

pub(crate) fn occurrence_for_poster(
    state: &State,
    poster: &PosterInstanceKey,
) -> Option<OccurrenceKey> {
    if !super::active(state) {
        return None;
    }
    let snapshot = snapshot(state)?;
    visible_rows(state)
        .filter(|row| uses_poster_menu(state, row.kind))
        .flat_map(|row| snapshot.occurrences(row))
        .find_map(|(key, _)| {
            (key.media_id.as_uuid() == &poster.media_id
                && poster_key(visit(state), &key) == *poster)
                .then_some(key)
        })
}
pub fn is_preview(state: &State) -> bool {
    snapshot(state).is_some_and(|snapshot| snapshot.preview.is_some())
}
/// Explicit isolated preset data enters the shared composition. It never grants
/// a server action, mutation proof or playback owner.
pub(crate) fn install_preview_rows(state: &mut State, rows: Vec<HomeRow>) {
    use ferrex_core::api::types::home::*;
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return;
    };
    let Some(grant) = authority.snapshot.as_ref() else {
        return;
    };
    let wire = HomeResponse {
        schema_version: 1,
        server_id: grant.server_id,
        authority: HomeAuthority {
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        },
        catalog_status: HomeCatalogStatus::Ready,
        catalog_revision: "preview".into(),
        layout_revision: 1,
        taste: HomeTaste {
            supported: false,
            enabled: false,
        },
        rows,
        suggestions: None,
        row_sources: None,
        channels_config_v1: None,
        continue_channel_ids: vec![],
        channel_slots: vec![],
    };
    let key = SnapshotKey {
        account_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
        layout_revision: 1,
        catalog_revision: "preview".into(),
    };
    revoke(state);
    state.domains.ui.state.home_rows.layout.snapshot = Some(Snapshot {
        catalog_visit: Uuid::new_v4(),
        key,
        response: None,
        preview: Some(wire),
        authority,
        channels: None,
    });
    super::initialize(state);
}
pub fn loading(state: &State) -> bool {
    state.domains.ui.state.home_rows.layout.pending.is_some()
}
pub fn revoke(state: &mut State) {
    let layout = &mut state.domains.ui.state.home_rows.layout;
    let generation = layout.generation.wrapping_add(1);
    *layout = StateData {
        visit: Uuid::new_v4(),
        generation,
        ..Default::default()
    };
}
/// Home must be read again. A read already in flight is kept: it lands, and
/// `begin` then issues one follow-up, so a burst of changes (a scan's media
/// events) costs one read in flight plus one trailing read, not a discarded
/// read per change.
pub fn invalidate(state: &mut State) {
    if is_preview(state) {
        return;
    }
    let layout = &mut state.domains.ui.state.home_rows.layout;
    if layout.pending.is_some() {
        layout.error = None;
        layout.refresh_required = true;
        return;
    }
    restart(state);
}
/// Invalidate and retire any in-flight read, even if its reply is queued.
pub fn restart(state: &mut State) {
    if is_preview(state) {
        return;
    }
    let layout = &mut state.domains.ui.state.home_rows.layout;
    layout.pending = None;
    layout.generation = layout.generation.wrapping_add(1);
    layout.error = None;
    layout.refresh_required = true;
    layout.desktop_visibility = None;
}
/// Only the current scene and connection can start a read. A displayed error
/// waits for Retry or a fresh invalidation.
pub fn begin(state: &mut State) -> Option<(Read, HomeLayoutReadRequest)> {
    let Some(scene) = home_scene(state) else {
        let layout = &mut state.domains.ui.state.home_rows.layout;
        if layout.scene.take().is_some() {
            // A read dropped here is issued again when Home is current again.
            layout.refresh_required |= layout.pending.take().is_some();
            layout.generation = layout.generation.wrapping_add(1);
            layout.desktop_visibility = None;
            layout.error = None;
        }
        return None;
    };
    // Cached access can keep the last snapshot on screen during an outage.
    // Wait for the connection lifecycle to restore reads before starting one.
    if !state.connection.network_actions() {
        return None;
    }
    let authority = ContentTaskAuthority::capture(state)
        .filter(|authority| authority.is_current(state))?;
    let grant = authority.snapshot.clone()?;
    let stale = state
        .domains
        .ui
        .state
        .home_rows
        .layout
        .snapshot
        .as_ref()
        .is_some_and(|snapshot| !snapshot.current(state))
        || state
            .domains
            .ui
            .state
            .home_rows
            .layout
            .pending
            .as_ref()
            .is_some_and(|read| {
                read.authority.server_url != state.server_url
                    || !read.authority.is_current(state)
            });
    if stale {
        revoke(state);
    }
    let changed_scene =
        state.domains.ui.state.home_rows.layout.scene != Some(scene);
    if changed_scene {
        let layout = &mut state.domains.ui.state.home_rows.layout;
        layout.refresh_required |= layout.pending.take().is_some();
        layout.generation = layout.generation.wrapping_add(1);
        layout.desktop_visibility = None;
        layout.error = None;
        layout.scene = Some(scene);
    }
    let layout = &mut state.domains.ui.state.home_rows.layout;
    if layout.pending.is_some() || layout.error.is_some() {
        return None;
    }
    // A verification may extend the session, but never the lifetime of an
    // already-admitted response. Obtain a replacement in the background
    // while both grants are valid, only when the new one outlives this window.
    let renew = layout
        .snapshot
        .as_ref()
        .filter(|snapshot| snapshot.response.is_some())
        .and_then(|snapshot| snapshot.authority.snapshot.as_ref())
        .is_some_and(|old| {
            if old.grant() == grant.grant() {
                return false;
            }
            let mut soon = crate::host_now();
            let window =
                ferrex_presentation::connection_lifecycle::REVERIFY_INTERVAL_US
                    * 2;
            soon.mono_us = soon.mono_us.saturating_add(window);
            soon.unix_ms = soon.unix_ms.saturating_add((window / 1_000) as i64);
            !old.is_current(soon) && grant.is_current(soon)
        });
    if layout.snapshot.is_some() && !layout.refresh_required && !renew {
        return None;
    }
    // A successful v2 response already proves the negotiated features for
    // this login and scope. Negotiate afresh on first entry, legacy servers
    // and after a failure (including a server downgrade).
    let request = layout
        .snapshot
        .as_ref()
        .and_then(|s| s.response.as_ref())
        .filter(|response| {
            response.wire.schema_version == 2
                && !layout.last_read_failed
                && !renew
        })
        .and_then(|response| {
            HomeLayoutReadRequest::new(grant.clone())
                .with_sources_v2(response)
                .ok()
        })
        .unwrap_or_else(|| {
            HomeLayoutReadRequest::new(grant).negotiate_sources()
        });
    if layout.visit.is_nil() {
        layout.visit = Uuid::new_v4();
    }
    let read = Read {
        request_id: Uuid::new_v4(),
        visit: layout.visit,
        generation: layout.generation,
        authority,
        scene,
    };
    layout.pending = Some(read.clone());
    layout.refresh_required = false;
    Some((read, request))
}
pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let Some((read, request)) = begin(state) else {
        return Task::none();
    };
    // The service method captures this client's lineage synchronously before
    // the future enters Iced's queue; no replacement login can be discovered.
    let future = state.api_service.read_home_layout(request);
    let layout = &state.domains.ui.state.home_rows.layout;
    // A temporary gateway failure can leave an otherwise working session
    // without Home. Give the first load one chance to recover on its own.
    let first_load = layout.snapshot.is_none() && !layout.last_read_failed;
    Task::perform(
        async move {
            match future.await {
                Ok(response) => Ok(response),
                Err(RepositoryError::HttpStatus {
                    status: 502 | 504, ..
                }) if first_load => {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    Err(ReadFailure::RetryGateway)
                }
                Err(_) => Err(ReadFailure::Unavailable),
            }
        },
        move |result| {
            super::message(super::Message::LayoutLoaded(read.clone(), result))
        },
    )
}
pub fn install(
    state: &mut State,
    read: Read,
    result: Result<HomeLayoutReadResponse, ReadFailure>,
) {
    let layout = &state.domains.ui.state.home_rows.layout;
    if read.authority.server_url != state.server_url
        || !read.authority.is_current(state)
        || home_scene(state) != Some(read.scene)
        || layout.scene != Some(read.scene)
        || read.visit != layout.visit
        || read.generation != layout.generation
        || layout.pending.as_ref().map(|pending| pending.request_id)
            != Some(read.request_id)
    {
        return;
    }
    let result = result.and_then(|response| {
        let grant = state
            .content_access
            .as_ref()
            .ok_or(ReadFailure::Unavailable)?;
        if !response.is_current(grant) {
            return Err(ReadFailure::Unavailable);
        }
        let key = SnapshotKey {
            account_id: grant.account_id,
            server_id: response.wire.server_id,
            policy_revision: response.wire.authority.policy_revision,
            corpus_revision: response.wire.authority.corpus_revision,
            layout_revision: response.wire.layout_revision,
            catalog_revision: response.wire.catalog_revision.clone(),
        };
        let channels =
            ChannelProjection::from_wire(key.clone(), &response.wire, true);
        Ok(Snapshot {
            catalog_visit: Uuid::new_v4(),
            key,
            response: Some(response),
            preview: None,
            authority: read.authority,
            channels,
        })
    });
    let layout = &mut state.domains.ui.state.home_rows.layout;
    layout.pending = None;
    layout.last_read_failed = result.is_err();
    match result {
        Ok(snapshot) => {
            layout.snapshot = Some(snapshot);
            layout.error = None;
        }
        // The delayed result passed the same visit and authority checks as
        // a success. Coalesce with any refresh requested in the meantime.
        Err(ReadFailure::RetryGateway) => layout.refresh_required = true,
        // A read superseded while in flight is followed by another, so its
        // failure is not shown.
        Err(_) if layout.refresh_required => {}
        Err(_) => {
            layout.error =
                Some("Your Home rows could not be loaded. Try again.".into())
        }
    }
}

/// Current rendered/overscan occurrences supply only their admitted IIDs. Use
/// the existing image sizing and shared cache, with a finite request budget.
pub(crate) fn image_demands(
    state: &State,
) -> Vec<ferrex_core::player_prelude::ImageRequest> {
    use crate::domains::ui::views::{
        library_surface::wide_images, tenfoot::home,
    };
    use ferrex_core::player_prelude::{ImageRequest, ImageSize, Priority};
    if !state.interface_mode.is_tenfoot() {
        let mut requests = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for key in desktop_visible(state) {
            let Some((row, item)) = row_item(state, key) else {
                continue;
            };
            let mode = desktop_media_mode(row.kind);
            if let Some(iid) = item.poster_iid {
                let size = if mode == ViewMode::Wide {
                    wide_images::poster_size(
                        state,
                        Some(iid),
                        state.domains.ui.state.size_provider.scale,
                    )
                } else {
                    state.domains.settings.display.library_poster_quality
                };
                let request = ImageRequest::new(iid, ImageSize::Poster(size))
                    .with_priority(Priority::Visible);
                if seen.insert(request.clone())
                    && state
                        .image_service
                        .get_with_load_time(&request)
                        .is_none()
                {
                    requests.push(request);
                }
            }
            if mode == ViewMode::Wide
                && let Some(iid) = item.backdrop_iid
            {
                let geometry =
                    super::super::view::layout_card_geometry(state, mode);
                let request = ImageRequest::new(
                    iid,
                    ImageSize::Backdrop(wide_images::backdrop_size(
                        state,
                        iid,
                        geometry.card_width,
                    )),
                )
                .with_priority(Priority::Visible);
                if seen.insert(request.clone())
                    && state
                        .image_service
                        .get_with_load_time(&request)
                        .is_none()
                {
                    requests.push(request);
                }
            }
            if requests.len() >= 48 {
                requests.truncate(48);
                break;
            }
        }
        return requests;
    }
    let mut demands = home::layout_demands(state);
    demands.sort_by_key(|d| d.priority != Priority::Visible);
    let mut requests = vec![];
    let mut seen = std::collections::HashSet::new();
    for demand in demands {
        if demand.visit != visit(state) {
            continue;
        }
        let Some(item) = occurrence(state, &demand.occurrence) else {
            continue;
        };
        if let Some(iid) = item.poster_iid {
            let size = if demand.wide {
                wide_images::poster_size(
                    state,
                    Some(iid),
                    state.domains.ui.state.size_provider.scale,
                )
            } else {
                state.domains.settings.display.library_poster_quality
            };
            let request = ImageRequest::new(iid, ImageSize::Poster(size))
                .with_priority(demand.priority);
            if seen.insert(request.clone()) {
                requests.push(request);
            }
        }
        if demand.wide
            && let Some(iid) = item.backdrop_iid
        {
            let size = wide_images::backdrop_size(
                state,
                iid,
                demand.geometry.card_width,
            );
            let request = ImageRequest::new(iid, ImageSize::Backdrop(size))
                .with_priority(demand.priority);
            if seen.insert(request.clone()) {
                requests.push(request);
            }
        }
        if requests.len() >= 48 {
            requests.truncate(48);
            break;
        }
    }
    requests
}
