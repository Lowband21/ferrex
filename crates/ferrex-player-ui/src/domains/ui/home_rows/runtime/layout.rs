//! Bounded server Home projection. Row occurrences never invent a library owner.
#[cfg(test)]
pub(crate) mod tests;
use crate::infra::shader_widgets::poster::PosterInstanceKey;
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    state::State,
};
use ferrex_core::{
    api::types::{
        discovery::DiscoveryItem,
        home::{HomeResponse, HomeRow},
    },
    player_prelude::MediaID,
};
use ferrex_player_api::home_layout::{
    HomeLayoutReadRequest, HomeLayoutReadResponse,
};
use iced::Task;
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
    pub key: SnapshotKey,
    response: HomeLayoutReadResponse,
    authority: ContentTaskAuthority,
}
impl Snapshot {
    pub fn wire(&self) -> &HomeResponse {
        &self.response.wire
    }
    fn current(&self, state: &State) -> bool {
        self.authority.is_current(state)
            && self
                .authority
                .snapshot
                .as_ref()
                .is_some_and(|grant| self.response.is_current(grant))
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
}
#[derive(Debug, Clone)]
pub struct Read {
    request_id: Uuid,
    visit: Uuid,
    generation: u64,
    authority: ContentTaskAuthority,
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
        .filter(|row| !row.hidden)
}
pub fn occurrence<'a>(
    state: &'a State,
    key: &OccurrenceKey,
) -> Option<&'a DiscoveryItem> {
    let snapshot = snapshot(state)?;
    if snapshot.key != key.snapshot {
        return None;
    }
    let row = snapshot
        .response
        .wire
        .rows
        .iter()
        .find(|row| row.row_key == key.row_key && !row.hidden)?;
    row.items
        .get(key.ordinal)
        .filter(|item| item.media_id == key.media_id)
}
pub fn authority(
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
    PosterInstanceKey::standalone(*key.media_id.as_uuid()).with_item_identity(
        Some(format!("home-layout:{visit}:{}", key.presentation_id())),
    )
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
pub fn invalidate(state: &mut State) {
    let layout = &mut state.domains.ui.state.home_rows.layout;
    layout.pending = None;
    layout.generation = layout.generation.wrapping_add(1);
    layout.error = None;
    layout.refresh_required = true;
}
/// The transport captures the current service before awaiting. An error remains
/// explicit until Retry; no timer or implicit retry can keep issuing requests.
pub fn begin(state: &mut State) -> Option<(Read, HomeLayoutReadRequest)> {
    if !state.interface_mode.is_tenfoot() || !super::active(state) {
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
            .is_some_and(|read| !read.authority.is_current(state));
    if stale {
        revoke(state);
    }
    let layout = &mut state.domains.ui.state.home_rows.layout;
    if layout.pending.is_some()
        || layout.error.is_some()
        || (layout.snapshot.is_some() && !layout.refresh_required)
    {
        return None;
    }
    if layout.visit.is_nil() {
        layout.visit = Uuid::new_v4();
    }
    let read = Read {
        request_id: Uuid::new_v4(),
        visit: layout.visit,
        generation: layout.generation,
        authority,
    };
    layout.pending = Some(read.clone());
    layout.refresh_required = false;
    Some((read, HomeLayoutReadRequest::new(grant)))
}
pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let Some((read, request)) = begin(state) else {
        return Task::none();
    };
    // The service method captures this client's lineage synchronously before
    // the future enters Iced's queue; no replacement login can be discovered.
    let future = state.api_service.read_home_layout(request);
    Task::perform(
        async move { future.await.map_err(|_| "Home read failed".to_owned()) },
        move |result| {
            super::message(super::Message::LayoutLoaded(read.clone(), result))
        },
    )
}
pub fn install(
    state: &mut State,
    read: Read,
    result: Result<HomeLayoutReadResponse, String>,
) {
    let layout = &state.domains.ui.state.home_rows.layout;
    if !read.authority.is_current(state)
        || read.visit != layout.visit
        || read.generation != layout.generation
        || layout.pending.as_ref().map(|pending| pending.request_id)
            != Some(read.request_id)
    {
        return;
    }
    let result = result.and_then(|response| {
        let grant = read
            .authority
            .snapshot
            .as_ref()
            .ok_or("Home access is unavailable")?;
        if !response.is_current(grant) {
            return Err("Home access changed. Reload to continue.".into());
        }
        let key = SnapshotKey {
            account_id: grant.account_id,
            server_id: response.wire.server_id,
            policy_revision: response.wire.authority.policy_revision,
            corpus_revision: response.wire.authority.corpus_revision,
            layout_revision: response.wire.layout_revision,
            catalog_revision: response.wire.catalog_revision.clone(),
        };
        Ok(Snapshot {
            key,
            response,
            authority: read.authority,
        })
    });
    let layout = &mut state.domains.ui.state.home_rows.layout;
    layout.pending = None;
    match result {
        Ok(snapshot) => {
            layout.snapshot = Some(snapshot);
            layout.error = None;
        }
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
