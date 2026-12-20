//! One bounded, non-executable Home channel projection. API and operation
//! authority stay with the existing channel owners; no media-window identity.
#[cfg(test)]
pub(crate) mod tests;
use super::super::presentation::{
    ChannelAction, ChannelCard, ChannelFocus, ChannelKey, ChannelKind,
    ChannelProjection, ChannelSlot, ConfiguredChannels,
};
use crate::domains::ui::{
    channels::authoring::personal, library_ui::LibraryUiMessage,
    messages::UiMessage, shell_ui, types::ViewState, windows::WindowKind,
};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
use ferrex_core::api::types::channels::{
    ChannelDocument, ChannelSessionDocument, NegotiatedChannelModeResponse,
};
use ferrex_core::player_prelude::{
    EpisodeSize, ImageRequest, ImageSize, LibraryId, Media, MediaID, Priority,
    SeriesID,
};
use ferrex_player_api::channels::{
    HomeChannelSummariesRequestV1, HomeChannelSummariesV1,
    HomeChannelSummaryV1, PersonalChannelApi,
};
use ferrex_player_api::media_references::{
    MAX_REFERENCE_HYDRATION, ReferenceHydrationRequest,
    ReferenceHydrationResponse,
};
use iced::Task;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Loading,
    Ready,
    Unsupported,
    Unavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardStatus {
    Idle,
    Loading,
    Ready,
    Unavailable,
}
#[derive(Debug, Clone)]
struct Owner {
    authority: ContentTaskAuthority,
    auth: usize,
}
impl Owner {
    fn capture(state: &State) -> Option<Self> {
        let authority = ContentTaskAuthority::capture(state)
            .filter(|a| a.snapshot.is_some() && a.is_current(state))?;
        state.domains.auth.state.is_authenticated.then(|| Self {
            authority,
            auth: std::sync::Arc::as_ptr(&state.domains.auth.state.auth_service)
                as *const () as usize,
        })
    }
    fn current(&self, state: &State) -> bool {
        self.authority.is_current(state)
            && state.domains.auth.state.is_authenticated
            && self.auth
                == std::sync::Arc::as_ptr(
                    &state.domains.auth.state.auth_service,
                ) as *const () as usize
    }
}
#[derive(Debug, Clone)]
pub struct Token {
    owner: Owner,
    visit: Uuid,
    generation: u64,
    scene: (iced::window::Id, crate::state::InterfaceMode),
    selection: Arc<ChannelProjection>,
}
impl Token {
    fn current(&self, state: &State) -> bool {
        eligible(state)
            && self.owner.current(state)
            && state.windows.get(WindowKind::Main) == Some(self.scene.0)
            && state.interface_mode == self.scene.1
            && data(state).visit == self.visit
            && data(state).generation == self.generation
            && selection_current(state, &self.selection)
    }
}
#[derive(Debug, Clone)]
pub struct Read {
    token: Token,
    request_id: Uuid,
    keys: Vec<ChannelKey>,
    visible_set: Uuid,
}
#[derive(Debug, Clone)]
pub struct Demand {
    token: Token,
    keys: Vec<ChannelKey>,
}
#[derive(Debug, Clone)]
pub struct Action {
    token: Token,
    key: ChannelKey,
    intent: personal::home::HomeChannelIntent,
    projection: Uuid,
    window: iced::window::Id,
    input: u64,
    player_attempt: u64,
    slot: ChannelSlot,
    caller: Option<crate::domains::ui::playback_ui::origin::HomeChannelCaller>,
}
impl Action {
    fn current(&self, state: &State) -> bool {
        self.token.current(state)
            && state.domains.ui.state.poster_menu_open.is_none()
            && state.windows.get(WindowKind::Main) == Some(self.window)
            && state.windows.focused == Some(self.window)
            && state.focus.input_generation() == self.input
            && state.domains.player.state.playback_attempt
                == self.player_attempt
            && data(state).published == Some(self.projection)
            && card(state, self.key).is_some()
            && slot_current(state, &self.slot)
    }
}
#[derive(Debug, Clone)]
pub enum Message {
    Visible(Visibility),
    Revealed(Revealed),
    RevealApplied(RevealApplication),
    Directory(Read, Result<Option<Vec<ChannelKey>>, ()>),
    Summaries(Read, Result<Option<HomeChannelSummariesV1>, ()>),
    Artwork(ArtworkRead, Result<ReferenceHydrationResponse, ()>),
    Demand(Demand),
    Action(Action),
    Prepared {
        action: Action,
        request_id: Uuid,
        result: Result<Prepared, ()>,
    },
    Retry(Token),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VisibilityKey {
    source: Uuid,
    visit: Uuid,
    generation: u64,
    kind: Uuid,
    window: iced::window::Id,
    mode: crate::state::InterfaceMode,
    input: u64,
    width: u32,
    height: u32,
    scale: u32,
    return_phase: Option<(Uuid, u64, u8)>,
    outer: iced::widget::Id,
}
#[derive(Debug, Clone)]
pub(crate) struct VisibilityContext {
    token: Token,
    pub key: VisibilityKey,
}
impl VisibilityContext {
    fn current(&self, state: &State) -> bool {
        self.token.current(state)
            && self.key.kind == data(state).kind_epoch
            && self.key.input == state.focus.input_generation()
            && self.key.width == state.window_size.width.to_bits()
            && self.key.height == state.window_size.height.to_bits()
            && self.key.scale
                == state.domains.ui.state.scaled_layout.scale.to_bits()
            && outer_scrollable(state).as_ref() == Some(&self.key.outer)
    }
    pub(crate) fn outer_id(&self) -> iced::widget::Id {
        self.key.outer.clone()
    }
    pub(crate) fn row_ids(&self) -> Vec<iced::widget::Id> {
        self.token
            .selection
            .rows
            .iter()
            .filter(|row| {
                !row.hidden
                    && row.state
                        == ferrex_core::api::types::home::HomeRowState::Ready
            })
            .map(|row| {
                super::super::presentation::channel_scrollable_id(&row.row_key)
            })
            .collect()
    }
    pub(crate) fn viewport_for_row(
        &self,
        row_id: &iced::widget::Id,
        x: f32,
        y: f32,
    ) -> Option<super::super::presentation::ChannelViewport> {
        let row = self.token.selection.rows.iter().find(|row| {
            super::super::presentation::channel_scrollable_id(&row.row_key)
                == *row_id
        })?;
        Some(super::super::presentation::ChannelViewport {
            row_key: row.row_key.clone(),
            epoch: row.epoch,
            scrollable_id: row_id.clone(),
            x,
            y,
            mode: self.key.mode,
            scale: f32::from_bits(self.key.scale),
        })
    }
    #[cfg(test)]
    pub(crate) fn row_id(&self) -> iced::widget::Id {
        self.row_ids()[0].clone()
    }
    #[cfg(test)]
    pub(crate) fn viewport(
        &self,
        x: f32,
        y: f32,
    ) -> super::super::presentation::ChannelViewport {
        self.viewport_for_row(&self.row_ids()[0], x, y).unwrap()
    }
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VisibilityGeometry {
    pub visible: Vec<ChannelSlot>,
    pub fully_visible: Vec<ChannelSlot>,
    pub present: Vec<ChannelSlot>,
    pub viewports: Vec<super::super::presentation::ChannelViewport>,
    pub outer: Option<(f32, f32)>,
}
#[derive(Debug, Clone)]
pub struct Visibility {
    context: VisibilityContext,
    geometry: VisibilityGeometry,
}
#[derive(Debug, Clone)]
pub struct Revealed {
    request: Uuid,
    round: u64,
    context: VisibilityContext,
    scrollable: iced::widget::Id,
    horizontal: bool,
    amount: RevealAmount,
}
#[derive(Debug, Clone)]
enum RevealAmount {
    Measured(crate::common::input_focus::RevealMeasurement),
    Offset { x: f32, y: f32 },
}
#[derive(Debug, Clone)]
pub struct RevealApplication {
    request: Uuid,
    round: u64,
    context: VisibilityContext,
    horizontal: bool,
}
/// Presentation only. Old selection authority is used solely to identify the
/// semantic caller; restoration always resolves a fresh slot from a new read.
#[derive(Debug, Clone)]
pub(crate) struct ChannelReturn {
    owner: Owner,
    window: iced::window::Id,
    focus: ChannelFocus,
    viewport: Option<super::super::presentation::ChannelViewport>,
    outer_y: f32,
    mode: crate::state::InterfaceMode,
    dimensions: (u32, u32, u32),
}
impl ChannelReturn {
    pub(crate) fn is_current(&self, state: &State) -> bool {
        self.owner.current(state)
            && state.windows.get(WindowKind::Main) == Some(self.window)
    }
    pub(crate) fn observed_outer_y(&self) -> f32 {
        self.outer_y
    }
}
#[derive(Debug)]
struct PendingFocus {
    saved: ChannelReturn,
    request: Uuid,
    input: Option<u64>,
    scheduled: bool,
    applied: u8,
    geometry_ready: bool,
    dimensions: Option<(u32, u32, u32)>,
    offsets_allowed: bool,
    round: u64,
    prepared_slot: Option<ChannelSlot>,
}
#[derive(Debug, Clone)]
pub struct ArtworkRead {
    token: Token,
    projection: Uuid,
    request: ReferenceHydrationRequest,
}
#[derive(Debug)]
enum ArtworkMetadata {
    DisclosedEpisode {
        code: String,
    },
    Movie {
        poster: Option<Uuid>,
        backdrop: Option<Uuid>,
    },
    Episode {
        library: LibraryId,
        series: SeriesID,
        code: String,
        still: Option<Uuid>,
    },
    Series {
        library: LibraryId,
        title: String,
        poster: Option<Uuid>,
        backdrop: Option<Uuid>,
    },
    Unavailable,
}
#[derive(Debug, Clone, Copy, Default)]
pub struct ProgrammeMetadata<'a> {
    pub series: Option<&'a str>,
    pub episode_code: Option<&'a str>,
    pub unavailable: bool,
}
pub(crate) fn capture_return(state: &State) -> Option<ChannelReturn> {
    use crate::domains::ui::tabs::{TabId, TabState};
    let Some(TabState::Home(_)) = state.tab_manager.get_tab(TabId::Home) else {
        return None;
    };
    Some(ChannelReturn {
        owner: Owner::capture(state)?,
        window: state.windows.get(WindowKind::Main)?,
        focus: focused(state)?.clone(),
        viewport: data(state)
            .viewports
            .get(focused(state)?.slot.row_key())
            .cloned(),
        outer_y: data(state)
            .native_outer
            .as_ref()
            .filter(|(context, _)| context.current(state))?
            .1,
        mode: state.interface_mode,
        dimensions: (
            state.window_size.width.to_bits(),
            state.window_size.height.to_bits(),
            state.domains.ui.state.scaled_layout.scale.to_bits(),
        ),
    })
}
pub(crate) fn restore_return(state: &mut State, saved: ChannelReturn) {
    if !saved.is_current(state) {
        return;
    }
    if let Some(crate::domains::ui::tabs::TabState::Home(home)) = state
        .tab_manager
        .get_tab_mut(crate::domains::ui::tabs::TabId::Home)
    {
        home.focus.channel_focus = None;
        home.focus.channel_viewport = None;
        home.focus.channel_native_focus = None;
    }
    cancel_return_focus(state);
    data_mut(state).pending_focus = Some(PendingFocus {
        saved,
        request: Uuid::new_v4(),
        input: None,
        scheduled: false,
        applied: 0,
        geometry_ready: false,
        dimensions: None,
        offsets_allowed: true,
        round: 0,
        prepared_slot: None,
    });
    super::layout::invalidate(state);
}
pub(crate) fn visibility_context(state: &State) -> Option<VisibilityContext> {
    let token = token(state)?;
    if !token.selection.visible() {
        return None;
    }
    let key = VisibilityKey {
        source: token.selection.epoch,
        visit: token.visit,
        generation: token.generation,
        kind: data(state).kind_epoch,
        window: token.scene.0,
        mode: token.scene.1,
        input: state.focus.input_generation(),
        width: state.window_size.width.to_bits(),
        height: state.window_size.height.to_bits(),
        scale: state.domains.ui.state.scaled_layout.scale.to_bits(),
        return_phase: return_phase(state),
        outer: outer_scrollable(state)?,
    };
    Some(VisibilityContext { token, key })
}
fn outer_scrollable(state: &State) -> Option<iced::widget::Id> {
    if state.interface_mode.is_tenfoot() {
        Some(state.domains.ui.state.tenfoot_home.scrollable_id.clone())
    } else {
        match state
            .tab_manager
            .get_tab(crate::domains::ui::tabs::TabId::Home)
        {
            Some(crate::domains::ui::tabs::TabState::Home(home)) => {
                Some(home.focus.scrollable_id.clone())
            }
            _ => None,
        }
    }
}
fn return_phase(state: &State) -> Option<(Uuid, u64, u8)> {
    data(state).pending_focus.as_ref().map(|p| {
        (
            p.request,
            p.round,
            if p.scheduled { 1 + p.applied } else { 0 },
        )
    })
}
pub(crate) fn visibility_message(
    context: VisibilityContext,
    geometry: VisibilityGeometry,
) -> UiMessage {
    message(Message::Visible(Visibility { context, geometry }))
}
#[derive(Debug, Clone)]
pub struct Prepared {
    mode: NegotiatedChannelModeResponse,
    session: ChannelSessionDocument,
    definition: ChannelDocument,
    device: Uuid,
    limits: personal::model::Limits,
    item_navigation: bool,
}
#[derive(Debug, Default)]
pub struct StateData {
    owner: Option<Owner>,
    pub visit: Uuid,
    generation: u64,
    active: bool,
    scene: Option<(iced::window::Id, crate::state::InterfaceMode)>,
    pub status: Status,
    directory_ready: bool,
    entries: Vec<ChannelKey>,
    requested: Vec<ChannelKey>,
    completed: HashSet<ChannelKey>,
    cards: HashMap<ChannelKey, HomeChannelSummaryV1>,
    directory: Option<Read>,
    summaries: Option<Read>,
    operation: Option<Uuid>,
    published: Option<Uuid>,
    submitted: Option<Uuid>,
    return_to: Option<HomeReturn>,
    pub error: Option<&'static str>,
    selection: Option<Arc<ChannelProjection>>,
    kind_epoch: Uuid,
    visible: Vec<ChannelSlot>,
    present: Vec<ChannelSlot>,
    pending_focus: Option<PendingFocus>,
    artwork: HashMap<MediaID, ArtworkMetadata>,
    artwork_seen: HashSet<MediaID>,
    artwork_read: Option<ArtworkRead>,
    native_outer: Option<(VisibilityContext, f32)>,
    viewports: HashMap<String, super::super::presentation::ChannelViewport>,
}
fn data(state: &State) -> &StateData {
    &state.domains.ui.state.home_rows.channel_rows
}
fn data_mut(state: &mut State) -> &mut StateData {
    &mut state.domains.ui.state.home_rows.channel_rows
}
fn selection_current(
    state: &State,
    selection: &Arc<ChannelProjection>,
) -> bool {
    super::layout::selected_source(state)
        .is_some_and(|current| Arc::ptr_eq(current, selection))
}
pub fn configured(state: &State) -> Option<ConfiguredChannels<'_>> {
    let selection = super::layout::displayed_source(state)?
        .rows
        .iter()
        .find(|row| row.row_key == "channels")?;
    Some(ConfiguredChannels { selection })
}
fn selected_key(d: &StateData, id: Uuid) -> Option<ChannelKey> {
    let projection = d.selection.as_ref()?;
    if projection.slots.is_empty() {
        return d.entries.iter().copied().find(|key| key.channel_id == id);
    }
    projection.slots.get(&id).map(ChannelKey::from_slot)
}
pub fn slots(state: &State) -> Vec<ChannelSlot> {
    collect_slots(state, None)
}
fn display_projection(state: &State) -> Option<&Arc<ChannelProjection>> {
    if !eligible(state) {
        return None;
    }
    let projection = super::layout::displayed_source(state)?;
    // A legacy response needs directory authority to associate an ID with
    // a kind. Typed slots already have everything needed for an inert card.
    if projection.slots.is_empty() {
        token(state)?;
    }
    Some(projection)
}
pub(crate) fn slot_count(state: &State, row_key: &str) -> usize {
    let Some(projection) = display_projection(state) else {
        return 0;
    };
    projection
        .rows
        .iter()
        .find(|row| {
            row.row_key == row_key
                && !row.hidden
                && row.state
                    == ferrex_core::api::types::home::HomeRowState::Ready
        })
        .map_or(0, |row| row.ids.len())
}
fn collect_slots(state: &State, row_key: Option<&str>) -> Vec<ChannelSlot> {
    let Some(projection) = display_projection(state) else {
        return Vec::new();
    };
    projection
        .rows
        .iter()
        .filter(|row| {
            row_key.is_none_or(|key| row.row_key == key)
                && !row.hidden
                && row.state
                    == ferrex_core::api::types::home::HomeRowState::Ready
        })
        .flat_map(|selection| {
            selection.ids.iter().enumerate().map(move |(ordinal, id)| {
                ChannelSlot {
                    selection: selection.clone(),
                    ordinal,
                    key: if projection.slots.is_empty() {
                        selected_key(data(state), *id)
                    } else {
                        projection.slots.get(id).map(ChannelKey::from_slot)
                    },
                    kind_epoch: data(state).kind_epoch,
                }
            })
        })
        .collect()
}
pub fn slots_for_row(state: &State, row_key: &str) -> Vec<ChannelSlot> {
    collect_slots(state, Some(row_key))
}
pub fn configured_slots(state: &State) -> Vec<ChannelSlot> {
    slots_for_row(state, "channels")
}
pub(crate) fn slot_current(state: &State, slot: &ChannelSlot) -> bool {
    token(state).is_some()
        && super::layout::selected_source(state).is_some_and(|projection| {
            projection
                .rows
                .iter()
                .any(|row| Arc::ptr_eq(row, &slot.selection))
        })
        && data(state).kind_epoch == slot.kind_epoch
        && slot.ordinal < slot.selection.ids.len()
        && slot.key == selected_key(data(state), slot.channel_id())
}
pub fn slot_card<'a>(
    state: &'a State,
    slot: &ChannelSlot,
) -> Option<ChannelCard<'a>> {
    slot_current(state, slot).then_some(())?;
    card(state, slot.key?)
}
pub(crate) fn loading_title<'a>(
    state: &'a State,
    slot: &ChannelSlot,
) -> Option<&'a str> {
    let projection = display_projection(state)?;
    if !projection
        .rows
        .iter()
        .any(|row| Arc::ptr_eq(row, &slot.selection))
        || slot_status(state, slot) == Some(CardStatus::Unavailable)
    {
        return None;
    }
    Some(&projection.slots.get(&slot.channel_id())?.title)
}
pub fn slot_status(state: &State, slot: &ChannelSlot) -> Option<CardStatus> {
    slot_current(state, slot).then_some(())?;
    match slot.key {
        Some(key) => card_status(state, key),
        None => Some(if data(state).directory_ready {
            CardStatus::Unavailable
        } else {
            CardStatus::Loading
        }),
    }
}
pub fn programme_metadata<'a>(
    state: &'a State,
    slot: &ChannelSlot,
    item: &ferrex_player_api::channels::ChannelSummaryItemV1,
) -> ProgrammeMetadata<'a> {
    let Some(card) = slot_card(state, slot) else {
        return ProgrammeMetadata::default();
    };
    if ![card.current, card.next]
        .into_iter()
        .flatten()
        .any(|i| i == item)
    {
        return ProgrammeMetadata::default();
    }
    match data(state).artwork.get(&item.media_id) {
        Some(ArtworkMetadata::DisclosedEpisode { code }) => ProgrammeMetadata {
            episode_code: Some(code),
            ..Default::default()
        },
        Some(ArtworkMetadata::Episode {
            library,
            series,
            code,
            ..
        }) => {
            let title = match data(state).artwork.get(&MediaID::Series(*series))
            {
                Some(ArtworkMetadata::Series {
                    library: owner,
                    title,
                    ..
                }) if library == owner => Some(title.as_str()),
                _ => None,
            };
            ProgrammeMetadata {
                series: title,
                episode_code: Some(code),
                unavailable: false,
            }
        }
        Some(ArtworkMetadata::Unavailable) => ProgrammeMetadata {
            unavailable: true,
            ..Default::default()
        },
        _ => ProgrammeMetadata::default(),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardImage {
    Poster(Uuid),
    Backdrop(Uuid),
    Still(Uuid),
    Chosen(
        Uuid,
        ImageSize,
        ferrex_core::api::types::artwork::ArtworkCrop,
    ),
}
impl CardImage {
    fn request(self, state: &State) -> ImageRequest {
        let (id, size) = match self {
            Self::Chosen(iid, size, _) => (iid, size),
            Self::Still(iid) => (iid, ImageSize::Thumbnail(EpisodeSize::W512)),
            Self::Poster(iid) => (
                iid,
                ImageSize::Poster(
                    state.domains.settings.display.library_poster_quality,
                ),
            ),
            Self::Backdrop(iid) => {
                let width = 424.0 * state.domains.ui.state.size_provider.scale;
                let size=crate::domains::ui::views::library_surface::wide_images::backdrop_size(state,iid,width);
                (iid, ImageSize::Backdrop(size))
            }
        };
        ImageRequest::new(id, size).with_priority(Priority::Visible)
    }
    fn loaded(
        self,
        state: &State,
    ) -> Option<super::super::channel_card::Artwork> {
        let (handle, _) = state
            .image_service
            .get_with_load_time(&self.request(state))?;
        Some(super::super::channel_card::Artwork {
            handle: handle.clone(),
            crop: match self {
                Self::Chosen(_, _, crop) => Some(crop),
                _ => None,
            },
        })
    }
}
fn programme_art(
    state: &State,
    media: MediaID,
) -> Option<(Option<Uuid>, Option<Uuid>)> {
    match data(state).artwork.get(&media)? {
        ArtworkMetadata::Movie { poster, backdrop } => {
            Some((*poster, *backdrop))
        }
        ArtworkMetadata::Episode {
            library, series, ..
        } => match data(state).artwork.get(&MediaID::Series(*series))? {
            ArtworkMetadata::Series {
                library: owner,
                poster,
                backdrop,
                ..
            } if owner == library => Some((*poster, *backdrop)),
            _ => None,
        },
        _ => None,
    }
}

/// Use the programme backdrop in a wide slot when available. Fall back to
/// at most two distinct, disclosed posters. Both rows share image handles.
fn card_images(state: &State, slot: &ChannelSlot) -> [Option<CardImage>; 2] {
    let Some(card) = slot_card(state, slot) else {
        return [None, None];
    };
    use ferrex_core::api::types::artwork::ArtworkImageCategory;
    let wide = slot.row_key() == ferrex_core::domain::home::CONTINUE_WATCHING;
    if let Some(placement) = data(state)
        .selection
        .as_ref()
        .and_then(|s| s.slots.get(&slot.channel_id()))
    {
        let (art, target) = if wide {
            (&placement.backdrop, ArtworkImageCategory::Backdrop)
        } else {
            (&placement.poster, ArtworkImageCategory::Poster)
        };
        if let Some(art) = art
            && let Some(size) = art.image_size(target, None, true)
        {
            return [Some(CardImage::Chosen(art.iid, size, art.crop)), None];
        }
    }
    let (poster, backdrop) = card
        .current
        .or(card.next)
        .and_then(|item| programme_art(state, item.media_id))
        .unwrap_or_default();
    if !wide {
        return [poster.map(CardImage::Poster), None];
    }
    if let Some(iid) = backdrop {
        return [Some(CardImage::Backdrop(iid)), None];
    }
    if let Some(ArtworkMetadata::Episode {
        still: Some(iid), ..
    }) = card
        .current
        .or(card.next)
        .and_then(|item| data(state).artwork.get(&item.media_id))
    {
        return [Some(CardImage::Still(*iid)), None];
    }
    let next = card
        .next
        .and_then(|item| programme_art(state, item.media_id)?.0)
        .filter(|id| Some(*id) != poster);
    [poster.map(CardImage::Poster), next.map(CardImage::Poster)]
}
pub(crate) fn artwork_presentation(
    state: &State,
    slot: &ChannelSlot,
) -> Option<super::super::channel_card::Artwork> {
    card_images(state, slot)[0]?.loaded(state)
}
pub(crate) fn collage_artwork(
    state: &State,
    slot: &ChannelSlot,
) -> Vec<super::super::channel_card::Artwork> {
    card_images(state, slot)
        .into_iter()
        .flatten()
        .filter_map(|image| image.loaded(state))
        .collect()
}
fn visible_programmes(state: &State) -> Vec<MediaID> {
    let mut ids = Vec::new();
    for slot in &data(state).visible {
        if let Some(card) = slot_card(state, slot) {
            for item in [card.current, card.next].into_iter().flatten() {
                if !ids.contains(&item.media_id) {
                    ids.push(item.media_id);
                }
            }
        }
    }
    ids
}
fn artwork_work(state: &mut State) -> Task<DomainMessage> {
    let Some(token) = token(state) else {
        return Task::none();
    };
    let Some(projection) = data(state).published else {
        return Task::none();
    };
    let mut seen = HashSet::new();
    for request in data(state)
        .visible
        .iter()
        .flat_map(|slot| card_images(state, slot))
        .flatten()
        .map(|image| image.request(state))
        .filter(|request| seen.insert(request.clone()))
        .take(48)
    {
        if !state.image_service.is_loaded(&request) {
            state.image_service.request_image(request);
        }
    }
    if data(state).artwork_read.is_some() {
        return Task::none();
    }
    let roots = visible_programmes(state);
    let mut ids = Vec::new();
    for id in &roots {
        if !data(state).artwork_seen.contains(id) && !ids.contains(id) {
            ids.push(*id);
        }
        if let Some(ArtworkMetadata::Episode { series, .. }) =
            data(state).artwork.get(id)
        {
            let parent = MediaID::Series(*series);
            if !data(state).artwork_seen.contains(&parent)
                && !ids.contains(&parent)
            {
                ids.push(parent);
            }
        }
        if ids.len() >= MAX_REFERENCE_HYDRATION {
            break;
        }
    }
    ids.truncate(MAX_REFERENCE_HYDRATION);
    if ids.is_empty() {
        return Task::none();
    }
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority: token
            .owner
            .authority
            .snapshot
            .clone()
            .expect("channel authority"),
        media_ids: ids,
    };
    if request.validate().is_err() {
        return Task::none();
    }
    let read = ArtworkRead {
        token,
        projection,
        request: request.clone(),
    };
    data_mut(state)
        .artwork_seen
        .extend(request.media_ids.iter().copied());
    data_mut(state).artwork_read = Some(read.clone());
    let api = state.api_service.clone();
    Task::perform(
        async move { api.hydrate_media_references(request).await.map_err(|_| ()) },
        move |result| root(Message::Artwork(read.clone(), result)),
    )
}
pub fn slot_action(
    state: &State,
    slot: &ChannelSlot,
    action: ChannelAction,
) -> Option<UiMessage> {
    slot_current(state, slot).then_some(())?;
    if !data(state).visible.contains(slot) {
        return None;
    }
    if data(state)
        .native_outer
        .as_ref()
        .is_none_or(|(context, _)| !context.current(state))
    {
        return None;
    }
    action_message(state, slot.clone(), action)
}
pub fn focused(state: &State) -> Option<&ChannelFocus> {
    let crate::domains::ui::tabs::TabState::Home(home) = state
        .tab_manager
        .get_tab(crate::domains::ui::tabs::TabId::Home)?
    else {
        return None;
    };
    home.focus
        .channel_focus
        .as_ref()
        .filter(|f| slot_current(state, &f.slot))
}
pub(crate) fn remember_caller(
    state: &mut State,
    slot: &ChannelSlot,
    action: ChannelAction,
) -> bool {
    if !slot_current(state, slot)
        || slot.key.is_none()
        || !data(state).visible.contains(slot)
    {
        return false;
    }
    let Some(crate::domains::ui::tabs::TabState::Home(home)) = state
        .tab_manager
        .get_tab_mut(crate::domains::ui::tabs::TabId::Home)
    else {
        return false;
    };
    home.focus.channel_focus = Some(ChannelFocus {
        slot: slot.clone(),
        action,
    });
    cancel_return_focus(state);
    true
}
pub fn eligible(state: &State) -> bool {
    super::active(state)
        && state.is_authenticated
        && state.domains.auth.state.is_authenticated
        && !state.endpoint.draining()
        && state.windows.get(WindowKind::Main).is_some()
        && !state.domains.search.state.presentation.is_open()
        && !state.domains.ui.state.collection_save.visible
        && !crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        && (!shell_ui::tenfoot::editor_active(state)
            || !state.interface_mode.is_tenfoot())
        && !crate::domains::ui::views::tenfoot::access::server_editing(state)
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && state
            .domains
            .ui
            .state
            .library_maintenance_confirmation
            .is_none()
        && state.windows.player_overlay_state()
            == crate::domains::ui::windows::PlayerOverlayWindowState::Closed
}
fn token(state: &State) -> Option<Token> {
    let d = data(state);
    let owner = d.owner.as_ref()?.clone();
    let scene = (state.windows.get(WindowKind::Main)?, state.interface_mode);
    let selection = d.selection.as_ref()?.clone();
    (eligible(state)
        && owner.current(state)
        && d.scene == Some(scene)
        && selection_current(state, &selection))
    .then_some(Token {
        owner,
        visit: d.visit,
        generation: d.generation,
        scene,
        selection,
    })
}
/// Candidate identities only. The directory provides no Home row selection or
/// ordering authority. Callers must use the canonical Home selection contract.
pub fn entries(state: &State) -> &[ChannelKey] {
    if token(state).is_some() {
        &data(state).entries
    } else {
        &[]
    }
}
/// A stale forecast can still contain a confirmed next occurrence when the
/// current programme became unavailable. Never show the same occurrence twice.
fn disclosed_next(
    card: &HomeChannelSummaryV1,
) -> Option<&ferrex_player_api::channels::ChannelSummaryItemV1> {
    card.next_preview.as_ref().filter(|next| {
        !card.preview_stale
            || (next.occurrence_id.is_some()
                && card.current.as_ref().is_none_or(|current| {
                    current.occurrence_id != next.occurrence_id
                }))
    })
}

pub fn card(state: &State, key: ChannelKey) -> Option<ChannelCard<'_>> {
    token(state)?;
    let d = data(state);
    if d.status != Status::Ready || !d.requested.contains(&key) {
        return None;
    }
    if !d
        .selection
        .as_ref()?
        .rows
        .iter()
        .any(|row| row.ids.contains(&key.channel_id))
    {
        return None;
    }
    let c = d.cards.get(&key)?;
    let cursor =
        d.selection
            .as_ref()?
            .slots
            .get(&key.channel_id)
            .filter(|slot| {
                c.current.is_some()
                    && slot.session_id == c.session_id
                    && slot.session_revision == c.session_revision
            });
    Some(ChannelCard {
        key,
        title: &c.title,
        has_position: cursor.is_some_and(|slot| slot.position_ms > 0),
        progress: cursor.and_then(|slot| slot.progress()),
        current: c.current.as_ref(),
        next: disclosed_next(c),
        future_empty: c.future_empty,
        source_count: c.source_count,
        preview_stale: c.preview_stale,
        server_state: c.server_state,
    })
}
pub fn card_status(state: &State, key: ChannelKey) -> Option<CardStatus> {
    token(state)?;
    if key.channel_id.is_nil() {
        return None;
    }
    let d = data(state);
    Some(
        if matches!(d.status, Status::Unsupported | Status::Unavailable) {
            CardStatus::Unavailable
        } else if !d.directory_ready || d.directory.is_some() {
            CardStatus::Loading
        } else if !d.entries.contains(&key) {
            CardStatus::Unavailable
        } else if !d.requested.contains(&key) {
            CardStatus::Idle
        } else if d.cards.contains_key(&key) {
            CardStatus::Ready
        } else if !d.completed.contains(&key) {
            CardStatus::Loading
        } else {
            CardStatus::Unavailable
        },
    )
}
/// The selected Home row's renderer reports only intersecting visible slots.
/// Directory order, overscan and an arbitrary first-N subset are not demand.
pub fn demand(
    state: &State,
    visible: impl IntoIterator<Item = ChannelKey>,
) -> Option<UiMessage> {
    let token = token(state)?;
    let d = data(state);
    let mut seen = HashSet::new();
    let keys = visible
        .into_iter()
        .filter(|k| d.entries.contains(k) && seen.insert(k.channel_id))
        .filter(|k| {
            d.visible
                .iter()
                .any(|slot| slot.key == Some(*k) && slot_current(state, slot))
        })
        .collect();
    Some(message(Message::Demand(Demand { token, keys })))
}
pub fn action(
    state: &State,
    key: ChannelKey,
    action: ChannelAction,
) -> Option<UiMessage> {
    let slot = slots(state)
        .into_iter()
        .find(|slot| slot.key == Some(key))?;
    slot_action(state, &slot, action)
}
fn action_message(
    state: &State,
    slot: ChannelSlot,
    action: ChannelAction,
) -> Option<UiMessage> {
    let key = slot.key?;
    card(state, key)?;
    if action == ChannelAction::PlayOrResume
        && (data(state).operation.is_some()
            || data(state).submitted == data(state).published
            || unresolved(state))
    {
        return None;
    }
    let summary = data(state).cards.get(&key)?;
    if action == ChannelAction::PlayOrResume
        && summary.current.is_none()
        && summary.source_count == 0
    {
        return None;
    }
    let intent = match action {
        ChannelAction::Open => personal::home::HomeChannelIntent::body(summary),
        ChannelAction::PlayOrResume => {
            personal::home::HomeChannelIntent::play(summary)
        }
    };
    Some(message(Message::Action(Action {
        token: token(state)?,
        key,
        intent,
        projection: data(state).published?,
        window: state.windows.get(WindowKind::Main)?,
        input: state.focus.input_generation(),
        player_attempt: state.domains.player.state.playback_attempt,
        slot,
        caller: None,
    })))
}
pub fn retry(state: &State) -> Option<UiMessage> {
    Some(message(Message::Retry(token(state)?)))
}
pub fn status(state: &State) -> Option<Status> {
    token(state).map(|_| data(state).status)
}
pub fn error(state: &State) -> Option<&'static str> {
    token(state).and(data(state).error)
}
pub(crate) fn projection_id(state: &State) -> Option<Uuid> {
    token(state)?;
    data(state).published
}
pub fn message(m: Message) -> UiMessage {
    LibraryUiMessage::HomeRows(super::Message::Channels(m)).into()
}
fn root(m: Message) -> DomainMessage {
    DomainMessage::Ui(message(m))
}
pub fn start_visit(state: &mut State) {
    cancel_return_focus(state);
    *data_mut(state) = StateData {
        visit: Uuid::new_v4(),
        ..Default::default()
    };
}
fn suspend(state: &mut State) {
    clear_return_preparation(state);
    let d = data_mut(state);
    if d.active {
        d.generation = d.generation.wrapping_add(1);
    }
    d.active = false;
    d.scene = None;
    d.directory = None;
    d.summaries = None;
    d.operation = None;
    d.published = None;
    d.submitted = None;
    d.directory_ready = false;
    d.cards.clear();
    d.completed.clear();
    d.requested.clear();
    d.status = Status::Loading;
    d.visible.clear();
    d.present.clear();
    d.native_outer = None;
    d.viewports.clear();
    d.selection = None;
    d.entries.clear();
    clear_artwork(d);
}
fn clear_artwork(d: &mut StateData) {
    d.artwork.clear();
    d.artwork_seen.clear();
    d.artwork_read = None;
}
pub(crate) fn cancel_return_focus(state: &mut State) {
    crate::domains::ui::views::tenfoot::home::clear_channel_construction(state);
    data_mut(state).pending_focus = None;
}
fn clear_return_preparation(state: &mut State) {
    crate::domains::ui::views::tenfoot::home::clear_channel_construction(state);
    if let Some(pending) = data_mut(state).pending_focus.as_mut() {
        pending.prepared_slot = None;
        pending.scheduled = false;
        pending.applied = 0;
        pending.geometry_ready = false;
        pending.dimensions = None;
    }
}
/// Native Enter belongs to the restored point only while the existing leaf's
/// semantic selection still names that same qualified action.
pub(crate) fn release_moved_native_focus(
    state: &mut State,
) -> Task<DomainMessage> {
    use crate::domains::ui::tabs::{TabId, TabState};
    let native = match state.tab_manager.get_tab(TabId::Home) {
        Some(TabState::Home(home)) => home.focus.channel_native_focus.clone(),
        _ => None,
    };
    let Some(native) = native else {
        return Task::none();
    };
    let current = if state.interface_mode.is_tenfoot()
        && eligible(state)
        && state.domains.ui.state.poster_menu_open.is_none()
        && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
    {
        crate::domains::ui::views::tenfoot::home::focused_channel_action(state)
    } else {
        None
    };
    if slot_current(state, &native.slot)
        && current.as_ref().is_some_and(|(slot, action)| {
            *slot == native.slot && *action == native.action
        })
    {
        return Task::none();
    }
    if let Some(TabState::Home(home)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        home.focus.channel_native_focus = None;
    }
    native
        .slot
        .action_id(native.action)
        .map_or_else(Task::none, |id| {
            crate::common::input_focus::release(WindowKind::Main, id)
        })
}
pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let native = release_moved_native_focus(state);
    let Some(owner) = Owner::capture(state) else {
        cancel_return_focus(state);
        *data_mut(state) = Default::default();
        return native;
    };
    if data(state)
        .owner
        .as_ref()
        .is_some_and(|old| !old.current(state))
    {
        cancel_return_focus(state);
        *data_mut(state) = Default::default();
    }
    if data(state)
        .return_to
        .as_ref()
        .is_some_and(|saved| !saved.retained(state))
    {
        data_mut(state).return_to = None;
    }
    if !eligible(state) {
        cancel_return_focus(state);
        suspend(state);
        return native;
    }
    // A poster menu holds input, not channel data: the cards stay published.
    if state.domains.ui.state.poster_menu_open.is_some() {
        cancel_return_focus(state);
    }
    if state.domains.ui.state.home_rows.layout.error.is_some() {
        cancel_return_focus(state);
    }
    let selected = super::layout::selected_source(state).cloned();
    if selected.is_none() {
        suspend(state);
        if !super::layout::loading(state) {
            cancel_return_focus(state);
        }
        let unavailable = super::layout::sources_supported(state);
        data_mut(state).status = if super::layout::loading(state) {
            Status::Loading
        } else if unavailable {
            Status::Ready
        } else {
            Status::Unsupported
        };
        return native;
    }
    let selected = selected.unwrap();
    let scene = (
        state.windows.get(WindowKind::Main).unwrap(),
        state.interface_mode,
    );
    if data(state).scene != Some(scene)
        || data(state)
            .selection
            .as_ref()
            .is_none_or(|s| !Arc::ptr_eq(s, &selected))
    {
        suspend(state);
    }
    let d = data_mut(state);
    d.owner = Some(owner);
    d.active = true;
    d.scene = Some(scene);
    d.selection = Some(selected.clone());
    if d.visit.is_nil() {
        d.visit = Uuid::new_v4();
    }
    if !selected.visible() {
        d.directory_ready = true;
        d.status = Status::Ready;
        cancel_return_focus(state);
        return native;
    }
    if !d.directory_ready
        && d.directory.is_none()
        && d.status == Status::Loading
    {
        return Task::batch([native, read_directory(state)]);
    }
    Task::batch([native, restore_focus(state), artwork_work(state)])
}
fn read_directory(state: &mut State) -> Task<DomainMessage> {
    let Some(token) = token(state) else {
        return Task::none();
    };
    // Negotiated Home already authorized these typed slots. Fetching every
    // definition to rediscover the kind delayed both Resume and the shelf.
    if !token.selection.slots.is_empty() {
        let mut seen = HashSet::new();
        let d = data_mut(state);
        d.entries = token
            .selection
            .rows
            .iter()
            .filter(|row| !row.hidden)
            .flat_map(|row| &row.ids)
            .filter(|id| seen.insert(**id))
            .filter_map(|id| {
                token.selection.slots.get(id).map(ChannelKey::from_slot)
            })
            .collect();
        d.directory_ready = true;
        d.kind_epoch = Uuid::new_v4();
        d.status = Status::Ready;
        return restore_focus(state);
    }
    let api = match state.api_service.personal_channel_api() {
        Ok(api) => api,
        Err(_) => {
            data_mut(state).status = Status::Unavailable;
            return Task::none();
        }
    };
    let read = Read {
        token,
        request_id: Uuid::new_v4(),
        keys: vec![],
        visible_set: Uuid::nil(),
    };
    data_mut(state).directory = Some(read.clone());
    Task::perform(async move { directory(api).await }, move |result| {
        root(Message::Directory(read.clone(), result))
    })
}
async fn directory(
    api: PersonalChannelApi,
) -> Result<Option<Vec<ChannelKey>>, ()> {
    let caps = api.capabilities().await.map_err(|_| ())?;
    let primary = caps
        .personal_channels
        .as_ref()
        .and_then(personal::commands::limits);
    let Some(primary) = primary else {
        return Ok(None);
    };
    let standard = api.standard_desktop_capabilities().await.map_err(|_| ())?;
    let mut available = personal::PersonalState::default();
    available.limits = Some(primary);
    available.standard = standard;
    if !personal::standard::home_summaries_available(&available) {
        return Ok(None);
    }
    let mut seen = HashSet::new();
    let mut keys = vec![];
    for document in api.list().await.map_err(|_| ())? {
        let (id, kind) = match document {
            ChannelDocument::Finite(d) => (d.id, ChannelKind::Finite),
            ChannelDocument::Personal(d) => (d.id, ChannelKind::Personal),
        };
        if id.is_nil() || !seen.insert(id) {
            return Err(());
        }
        keys.push(ChannelKey {
            channel_id: id,
            kind,
        });
    }
    api.check_current().map_err(|_| ())?;
    Ok(Some(keys))
}
fn read_summaries(
    state: &mut State,
    keys: Vec<ChannelKey>,
) -> Task<DomainMessage> {
    let Some(token) = token(state) else {
        return Task::none();
    };
    let Some(visible_set) = data(state).published else {
        return Task::none();
    };
    let request = HomeChannelSummariesRequestV1 {
        version: 1,
        channel_ids: keys.iter().map(|k| k.channel_id).collect(),
    };
    if request.validate().is_err() {
        return Task::none();
    }
    let api = match state.api_service.personal_channel_api() {
        Ok(api) => api,
        Err(_) => {
            data_mut(state).status = Status::Unavailable;
            return Task::none();
        }
    };
    let read = Read {
        token,
        request_id: Uuid::new_v4(),
        keys,
        visible_set,
    };
    let d = data_mut(state);
    d.summaries = Some(read.clone());
    Task::perform(
        async move { api.home_channel_summaries(&request).await.map_err(|_| ()) },
        move |result| root(Message::Summaries(read.clone(), result)),
    )
}
pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    match message {
        Message::Artwork(read, result) => {
            if !read.token.current(state)
                || data(state).artwork_read.as_ref().is_none_or(|pending| {
                    data(state).published != Some(pending.projection)
                        || pending.request.request_id != read.request.request_id
                })
            {
                return Task::none();
            }
            data_mut(state).artwork_read = None;
            if let Ok(response) = result {
                // Production metadata must retain the API client's original
                // lineage fence through this queued reducer completion.
                if response.session_fence.is_some()
                    && read.request.validate_response(&response).is_ok()
                {
                    let d = data_mut(state);
                    for item in response.items {
                        let metadata = match item.media {
                            Some(Media::Movie(movie)) => {
                                ArtworkMetadata::Movie {
                                    poster: movie.details.primary_poster_iid,
                                    backdrop: movie
                                        .details
                                        .primary_backdrop_iid,
                                }
                            }
                            Some(Media::Episode(episode)) => {
                                ArtworkMetadata::Episode {
                                    library: episode.library_id,
                                    series: episode.series_id,
                                    still: episode.details.primary_still_iid,
                                    code: format!(
                                        "S{:02} E{:02}",
                                        episode.season_number.value(),
                                        episode.episode_number.value()
                                    ),
                                }
                            }
                            Some(Media::Series(series)) => {
                                ArtworkMetadata::Series {
                                    library: series.library_id,
                                    title: series.title.to_string(),
                                    poster: series.details.primary_poster_iid,
                                    backdrop: series
                                        .details
                                        .primary_backdrop_iid,
                                }
                            }
                            _ => ArtworkMetadata::Unavailable,
                        };
                        d.artwork.insert(item.media_id, metadata);
                    }
                }
            }
        }
        Message::Revealed(report) => {
            if !report.context.current(state)
                || data(state).pending_focus.as_ref().is_none_or(|p| {
                    p.request != report.request
                        || p.round != report.round
                        || p.input != Some(state.focus.input_generation())
                        || !p.saved.is_current(state)
                })
            {
                return Task::none();
            }
            let apply = match report.amount {
                RevealAmount::Measured(measurement) => if report.horizontal {
                    measurement.apply_horizontal(state, report.scrollable)
                } else { measurement.apply(state, report.scrollable) },
                RevealAmount::Offset { x, y } => iced::advanced::widget::operate(
                    iced::advanced::widget::operation::scope(
                        crate::common::input_focus::scope_id(report.context.key.window, report.context.key.input),
                        iced::advanced::widget::operation::scrollable::scroll_to::<()>(report.scrollable,
                            iced::advanced::widget::operation::scrollable::AbsoluteOffset { x: report.horizontal.then_some(x), y: (!report.horizontal).then_some(y) }),
                    ),
                ).map(|()| DomainMessage::NoOp),
            };
            return apply.chain(Task::done(root(Message::RevealApplied(
                RevealApplication {
                    request: report.request,
                    round: report.round,
                    context: report.context,
                    horizontal: report.horizontal,
                },
            ))));
        }
        Message::RevealApplied(report) => {
            if !report.context.current(state) {
                return Task::none();
            }
            if let Some(pending) =
                data_mut(state).pending_focus.as_mut().filter(|p| {
                    p.request == report.request && p.round == report.round
                })
            {
                pending.applied |= if report.horizontal { 2 } else { 1 };
                pending.geometry_ready = false;
            }
        }
        Message::Visible(report) => {
            if !report.context.current(state)
                || report.context.key.return_phase != return_phase(state)
                || (!report.geometry.visible.is_empty()
                    && (report.geometry.outer.is_none()
                        || report.geometry.visible.iter().any(|slot| {
                            !report
                                .geometry
                                .viewports
                                .iter()
                                .any(|v| v.row_key == slot.row_key()
                                    && v.epoch == slot.selection.epoch
                                    && v.scrollable_id == super::super::presentation::channel_scrollable_id(slot.row_key()))
                        })))
                || report
                    .geometry
                    .present
                    .iter()
                    .chain(&report.geometry.visible)
                    .chain(&report.geometry.fully_visible)
                    .any(|s| !slot_current(state, s))
            {
                return Task::none();
            }
            if let Some(pending) = data_mut(state).pending_focus.as_mut() {
                pending.geometry_ready = pending.applied == 3
                    && report.geometry.fully_visible.iter().any(|s| {
                        s.key == pending.saved.focus.slot.key
                            && s.row_key() == pending.saved.focus.slot.row_key()
                    });
                if pending.applied == 3
                    && !pending.geometry_ready
                    && pending.offsets_allowed
                {
                    pending.offsets_allowed = false;
                    pending.scheduled = false;
                    pending.applied = 0;
                }
            }
            if let Some((y, height)) = report.geometry.outer {
                data_mut(state).native_outer =
                    Some((report.context.clone(), y));
                if state.interface_mode.is_tenfoot() {
                    state.domains.ui.state.tenfoot_home.scroll_y = y;
                    state.domains.ui.state.tenfoot_home.viewport_height =
                        height;
                } else if let Some(crate::domains::ui::tabs::TabState::Home(
                    home,
                )) = state
                    .tab_manager
                    .get_tab_mut(crate::domains::ui::tabs::TabId::Home)
                {
                    home.focus.scroll_y = y;
                    home.focus.viewport_height = height;
                }
            } else {
                data_mut(state).native_outer = None;
            }
            let mut visible = report.geometry.visible;
            visible.sort_by(|a, b| {
                (a.row_key(), a.ordinal).cmp(&(b.row_key(), b.ordinal))
            });
            visible.dedup_by(|a, b| {
                a.row_key() == b.row_key() && a.channel_id() == b.channel_id()
            });
            data_mut(state).visible = visible;
            data_mut(state).present = report.geometry.present;
            data_mut(state).viewports = report
                .geometry
                .viewports
                .into_iter()
                .map(|viewport| (viewport.row_key.clone(), viewport))
                .collect();
            let focused_viewport = focused(state).and_then(|focus| {
                data(state).viewports.get(focus.slot.row_key()).cloned()
            });
            if let Some(crate::domains::ui::tabs::TabState::Home(home)) = state
                .tab_manager
                .get_tab_mut(crate::domains::ui::tabs::TabId::Home)
            {
                home.focus.channel_viewport = focused_viewport;
            }
            let mut seen = HashSet::new();
            let keys = data(state)
                .visible
                .iter()
                .filter_map(|s| s.key)
                .filter(|key| seen.insert(*key))
                .collect::<Vec<_>>();
            let demand = update(
                state,
                Message::Demand(Demand {
                    token: report.context.token,
                    keys,
                }),
            );
            return Task::batch([demand, restore_focus(state)]);
        }
        Message::Directory(read, result) => {
            if !read.token.current(state)
                || data(state).directory.as_ref().map(|r| r.request_id)
                    != Some(read.request_id)
            {
                return Task::none();
            }
            let d = data_mut(state);
            d.directory = None;
            d.directory_ready = true;
            d.kind_epoch = Uuid::new_v4();
            match result {
                Ok(Some(keys)) => {
                    d.entries = keys;
                    d.status = Status::Ready;
                }
                Ok(None) => {
                    d.entries.clear();
                    d.status = Status::Unsupported;
                }
                Err(()) => {
                    d.entries.clear();
                    d.status = Status::Unavailable;
                }
            }
        }
        Message::Demand(demand) => {
            if !demand.token.current(state)
                || !data(state).directory_ready
                || matches!(
                    data(state).status,
                    Status::Unsupported | Status::Unavailable
                )
            {
                return Task::none();
            }
            if demand.keys.iter().any(|k| !data(state).entries.contains(k)) {
                return Task::none();
            }
            if data(state).requested == demand.keys {
                return Task::none();
            }
            // Keep successful overlapping cards. A viewport change still
            // revokes old actions, discards departed cards, and gives newly
            // visible or unavailable IDs a fresh, bounded read.
            let d = data_mut(state);
            d.requested = demand.keys;
            d.cards.retain(|key, _| d.requested.contains(key));
            d.completed.retain(|key| d.cards.contains_key(key));
            let projection = Uuid::new_v4();
            d.published = Some(projection);
            let mut keep = d
                .cards
                .values()
                .flat_map(|card| [card.current.as_ref(), disclosed_next(card)])
                .flatten()
                .map(|item| item.media_id)
                .collect::<HashSet<_>>();
            for (id, meta) in &d.artwork {
                if let ArtworkMetadata::Episode { series, .. } = meta
                    && keep.contains(id)
                {
                    keep.insert(MediaID::Series(*series));
                }
            }
            if let Some(mut read) = d.artwork_read.take() {
                // Actions still expire on every viewport change. Carry a
                // read only if every requested identity remains authorized
                // and visible under the very same Home snapshot.
                if read.request.media_ids.iter().all(|id| keep.contains(id)) {
                    read.projection = projection;
                    d.artwork_read = Some(read);
                } else {
                    for id in read.request.media_ids {
                        d.artwork_seen.remove(&id);
                    }
                }
            }
            d.artwork.retain(|id, _| keep.contains(id));
            d.artwork_seen.retain(|id| keep.contains(id));
            if d.summaries.as_ref().is_some_and(|pending| {
                pending.keys.iter().all(|key| d.requested.contains(key))
            }) {
                return artwork_work(state);
            }
            d.summaries = None;
            let missing = d
                .requested
                .iter()
                .filter(|key| !d.completed.contains(key))
                .take(20)
                .copied()
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                return Task::batch([
                    read_summaries(state, missing),
                    artwork_work(state),
                ]);
            }
        }
        Message::Summaries(read, result) => {
            if !read.token.current(state)
                || data(state).summaries.as_ref().is_none_or(|r| {
                    r.request_id != read.request_id
                        || r.visible_set != read.visible_set
                })
                || read.keys.iter().any(|k| !data(state).requested.contains(k))
            {
                return Task::none();
            }
            let d = data_mut(state);
            d.summaries = None;
            match result {
                Ok(Some(response)) => {
                    let request = HomeChannelSummariesRequestV1 {
                        version: 1,
                        channel_ids: read
                            .keys
                            .iter()
                            .map(|k| k.channel_id)
                            .collect(),
                    };
                    if response.validate_response(&request).is_err()
                        || response.cards.iter().any(|c| {
                            !read.keys.contains(&ChannelKey::from_summary(c))
                        })
                    {
                        d.status = Status::Unavailable;
                        d.cards.clear();
                        d.completed.clear();
                        d.published = None;
                        return Task::none();
                    }
                    for card in &response.cards {
                        for item in
                            [card.current.as_ref(), disclosed_next(card)]
                                .into_iter()
                                .flatten()
                        {
                            if let Some(ferrex_core::api::types::channels::CanonicalMediaKey::Episode {
                                season_number, episode_number, ..
                            }) = item.canonical_media_key
                            {
                                d.artwork.entry(item.media_id).or_insert_with(|| ArtworkMetadata::DisclosedEpisode {
                                    code: format!("S{season_number:02} E{episode_number:02}"),
                                });
                            }
                        }
                    }
                    d.cards.extend(
                        response
                            .cards
                            .into_iter()
                            .map(|c| (ChannelKey::from_summary(&c), c)),
                    );
                    d.completed.extend(read.keys);
                    d.status = Status::Ready;
                    let next = d
                        .requested
                        .iter()
                        .filter(|k| !d.completed.contains(k))
                        .take(20)
                        .copied()
                        .collect::<Vec<_>>();
                    if !next.is_empty() {
                        return read_summaries(state, next);
                    }
                }
                result => {
                    d.status = if result.is_ok() {
                        Status::Unsupported
                    } else {
                        Status::Unavailable
                    };
                    d.cards.clear();
                    d.completed.clear();
                    d.published = None;
                }
            }
        }
        Message::Retry(t) => {
            if !t.current(state)
                || data(state).directory.is_some()
                || data(state).summaries.is_some()
            {
                return Task::none();
            }
            clear_return_preparation(state);
            let d = data_mut(state);
            d.status = Status::Loading;
            d.directory_ready = false;
            d.cards.clear();
            d.completed.clear();
            d.entries.clear();
            d.requested.clear();
            d.generation = d.generation.wrapping_add(1);
            d.published = None;
            d.submitted = None;
            d.operation = None;
            clear_artwork(d);
            return read_directory(state);
        }
        Message::Action(action) => return activate(state, action),
        Message::Prepared {
            action,
            request_id,
            result,
        } => return prepared(state, action, request_id, result),
    }
    Task::batch([restore_focus(state), artwork_work(state)])
}

fn restore_focus(state: &mut State) -> Task<DomainMessage> {
    use crate::common::input_focus;
    let Some(pending) = data(state).pending_focus.as_ref() else {
        crate::domains::ui::views::tenfoot::home::clear_channel_construction(
            state,
        );
        return Task::none();
    };
    if !pending.saved.is_current(state)
        || !eligible(state)
        || state.domains.ui.state.poster_menu_open.is_some()
        || pending
            .input
            .is_some_and(|g| g != state.focus.input_generation())
    {
        cancel_return_focus(state);
        return Task::none();
    }
    let dimensions = (
        state.window_size.width.to_bits(),
        state.window_size.height.to_bits(),
        state.domains.ui.state.scaled_layout.scale.to_bits(),
    );
    if pending.dimensions.is_some_and(|d| d != dimensions) {
        let pending = data_mut(state).pending_focus.as_mut().unwrap();
        pending.scheduled = false;
        pending.applied = 0;
        pending.geometry_ready = false;
        pending.dimensions = None;
        pending.offsets_allowed = false;
        return restore_focus(state);
    }
    let Some(_) = super::layout::selected_source(state) else {
        clear_return_preparation(state);
        return Task::none();
    };
    if !data(state).directory_ready {
        return Task::none();
    }
    let old = &pending.saved.focus;
    let Some(slot) = slots(state).into_iter().find(|slot| {
        slot.row_key() == old.slot.row_key()
            && slot.key == old.slot.key
            && slot.key.is_some()
    }) else {
        cancel_return_focus(state);
        return Task::none();
    };
    if slot.selection.hidden
        || slot.selection.state
            != ferrex_core::api::types::home::HomeRowState::Ready
    {
        cancel_return_focus(state);
        return Task::none();
    }
    if slot_status(state, &slot) == Some(CardStatus::Unavailable) {
        cancel_return_focus(state);
        return Task::none();
    }
    if pending.prepared_slot.as_ref() != Some(&slot) {
        clear_return_preparation(state);
        if state.interface_mode.is_tenfoot()
            && !crate::domains::ui::views::tenfoot::home::prepare_channel_construction(state, &slot)
        {
            return Task::none();
        }
        data_mut(state)
            .pending_focus
            .as_mut()
            .unwrap()
            .prepared_slot = Some(slot);
        return restore_focus(state);
    }
    if !data(state).present.contains(&slot) {
        return Task::none();
    }
    let input = state.focus.input_generation();
    let desired = old.action;
    if pending.applied == 3
        && pending.geometry_ready
        && data(state).visible.contains(&slot)
        && slot_card(state, &slot).is_some()
    {
        let action = if slot_action(state, &slot, desired).is_some() {
            desired
        } else if slot_action(state, &slot, ChannelAction::Open).is_some() {
            ChannelAction::Open
        } else {
            return Task::none();
        };
        let target = slot.action_id(action).expect("resolved return target");
        if !remember_caller(state, &slot, action) {
            return Task::none();
        }
        let semantic = if state.interface_mode.is_tenfoot() {
            state.domains.ui.state.tenfoot_shell.header_focus = None;
            let task = crate::domains::ui::views::tenfoot::home::restore_channel_focus(state, &slot, action)
                .map(DomainMessage::Ui);
            if let Some(crate::domains::ui::tabs::TabState::Home(home)) = state
                .tab_manager
                .get_tab_mut(crate::domains::ui::tabs::TabId::Home)
            {
                home.focus.channel_native_focus =
                    Some(ChannelFocus { slot, action });
            }
            task
        } else {
            Task::none()
        };
        return Task::batch([semantic, input_focus::main(target)]);
    }
    if pending.scheduled {
        return Task::none();
    }
    let Some(context) = visibility_context(state) else {
        return Task::none();
    };
    let request = pending.request;
    let round = pending.round.wrapping_add(1);
    let target = slot.widget_id();
    let outer = if state.interface_mode.is_tenfoot() {
        state.domains.ui.state.tenfoot_home.scrollable_id.clone()
    } else {
        match state
            .tab_manager
            .get_tab(crate::domains::ui::tabs::TabId::Home)
        {
            Some(crate::domains::ui::tabs::TabState::Home(home)) => {
                home.focus.scrollable_id.clone()
            }
            _ => return Task::none(),
        }
    };
    let row = super::super::presentation::channel_scrollable_id(slot.row_key());
    let compatible_offsets = pending.offsets_allowed
        && pending.saved.mode == state.interface_mode
        && pending.saved.dimensions == dimensions
        && pending.saved.focus.slot.selection.snapshot
            == slot.selection.snapshot
        && pending.saved.focus.slot.selection.ids == slot.selection.ids;
    let saved_outer = compatible_offsets.then_some(pending.saved.outer_y);
    let saved_offset = pending
        .saved
        .viewport
        .as_ref()
        .filter(|v| {
            compatible_offsets
                && v.row_key == slot.row_key()
                && v.mode == state.interface_mode
                && v.scale == state.domains.ui.state.scaled_layout.scale
                && pending.saved.focus.slot.selection.ids == slot.selection.ids
        })
        .map(|v| (v.x, v.y));
    let pending = data_mut(state).pending_focus.as_mut().unwrap();
    pending.input = Some(input);
    pending.scheduled = true;
    pending.round = round;
    pending.dimensions = Some(dimensions);
    let vertical_context = context.clone();
    let vertical_id = outer.clone();
    let vertical = if let Some(y) = saved_outer {
        Task::done(root(Message::Revealed(Revealed {
            request,
            round,
            context: vertical_context,
            scrollable: vertical_id,
            horizontal: false,
            amount: RevealAmount::Offset { x: 0.0, y },
        })))
    } else {
        input_focus::measure_reveal(state, target.clone(), outer).map(
            move |measurement| {
                root(Message::Revealed(Revealed {
                    request,
                    round,
                    context: vertical_context.clone(),
                    scrollable: vertical_id.clone(),
                    horizontal: false,
                    amount: RevealAmount::Measured(measurement),
                }))
            },
        )
    };
    let horizontal = if let Some((x, y)) = saved_offset {
        Task::done(root(Message::Revealed(Revealed {
            request,
            round,
            context,
            scrollable: row,
            horizontal: true,
            amount: RevealAmount::Offset { x, y },
        })))
    } else {
        let row_id = row.clone();
        input_focus::measure_reveal(state, target, row).map(
            move |measurement| {
                root(Message::Revealed(Revealed {
                    request,
                    round,
                    context: context.clone(),
                    scrollable: row_id.clone(),
                    horizontal: true,
                    amount: RevealAmount::Measured(measurement),
                }))
            },
        )
    };
    Task::batch([vertical, horizontal])
}

fn unresolved(state: &State) -> bool {
    !crate::domains::ui::channels::personal_playback::home_action_available(
        state,
    )
}
fn activate(state: &mut State, mut action: Action) -> Task<DomainMessage> {
    if !action.current(state) {
        return Task::none();
    }
    if matches!(
        action.intent,
        personal::home::HomeChannelIntent::Open { .. }
    ) {
        return open(state, action);
    }
    if data(state).operation.is_some()
        || data(state).submitted == Some(action.projection)
        || unresolved(state)
    {
        data_mut(state).error = Some("Channel operation pending");
        return Task::none();
    }
    let Some(caller) =
        crate::domains::ui::playback_ui::origin::capture_home_channel_caller(
            state,
            &action.slot,
            ChannelAction::PlayOrResume,
        )
    else {
        return Task::none();
    };
    // Capture exactly once at this original press, before any async read. The
    // same value travels in Action to Root's admitted original operation.
    action.caller = Some(caller);
    let api = match state.api_service.personal_channel_api() {
        Ok(api) => api,
        Err(_) => {
            data_mut(state).error = Some("Playback unavailable");
            return Task::none();
        }
    };
    let auth = state.domains.auth.state.auth_service.clone();
    let request_id = Uuid::new_v4();
    data_mut(state).operation = Some(request_id);
    data_mut(state).error = None;
    let id = action.key.channel_id;
    Task::perform(
        async move {
            let (mode, definition, caps, device) = futures::join!(
                api.mode(),
                api.definition(id),
                api.capabilities(),
                auth.current_device_id()
            );
            let mode = mode.map_err(|_| ())?;
            let mut matching = mode.sessions.iter().filter(|s| match s {
                ChannelSessionDocument::Finite(s) => s.channel_id == id,
                ChannelSessionDocument::Personal(s) => s.channel_id == id,
            });
            let session = matching.next().cloned().ok_or(())?;
            if matching.next().is_some() {
                return Err(());
            }
            let caps = caps.map_err(|_| ())?;
            let limits = caps
                .personal_channels
                .as_ref()
                .and_then(personal::commands::limits)
                .ok_or(())?;
            let prepared = Prepared {
                item_navigation: caps.item_navigation_version == Some(1),
                mode,
                session,
                definition: definition.map_err(|_| ())?,
                device: device.map_err(|_| ())?,
                limits,
            };
            api.check_current().map_err(|_| ())?;
            Ok(prepared)
        },
        move |result| {
            root(Message::Prepared {
                action: action.clone(),
                request_id,
                result,
            })
        },
    )
}
fn prepared(
    state: &mut State,
    action: Action,
    request_id: Uuid,
    result: Result<Prepared, ()>,
) -> Task<DomainMessage> {
    if data(state).operation != Some(request_id) {
        return Task::none();
    }
    data_mut(state).operation = None;
    if !action.current(state) || unresolved(state) {
        return Task::none();
    }
    let Ok(prepared) = result else {
        data_mut(state).error = Some("Channel state unavailable");
        return Task::none();
    };
    if !prepared.matches(action.key)
        || prepared.mode.mode.revision
            < state.domains.ui.state.channels.mode.mode.revision
    {
        data_mut(state).error = Some("Channel changed");
        return Task::none();
    }
    // The renderer records its existing semantic caller before dispatch. No
    // renderer slot or selected Home row is inferred from this read adapter.
    let Some(caller) = action.caller else {
        return Task::none();
    };
    if !caller.is_current(state) {
        return Task::none();
    }
    let bound = crate::domains::ui::channels::personal_root::synchronize(state);
    data_mut(state).submitted = Some(action.projection);
    state.domains.ui.state.channels.personal.item_navigation =
        prepared.item_navigation;
    match (prepared.definition, prepared.session) {
        (
            ChannelDocument::Personal(_),
            ChannelSessionDocument::Personal(session),
        ) => {
            state.domains.ui.state.channels.personal.limits =
                Some(prepared.limits);
            Task::batch([bound, crate::domains::ui::channels::personal_playback::home_play_or_resume(state, prepared.mode, session, prepared.device, caller)])
        }
        (
            ChannelDocument::Finite(definition),
            ChannelSessionDocument::Finite(session),
        ) => Task::batch([
            bound,
            crate::domains::ui::channels::home_play_or_resume(
                state,
                prepared.mode,
                definition,
                session,
                prepared.device,
                caller,
            ),
        ]),
        _ => Task::none(),
    }
}
impl Prepared {
    fn matches(&self, key: ChannelKey) -> bool {
        if self.device.is_nil() {
            return false;
        }
        match (&self.definition, &self.session, key.kind) {
            (
                ChannelDocument::Finite(d),
                ChannelSessionDocument::Finite(s),
                ChannelKind::Finite,
            ) => {
                d.id == key.channel_id
                    && s.channel_id == key.channel_id
                    && !d.archived
                    && !s.id.is_nil()
                    && s.lineup.definition_revision <= d.revision
            }
            (
                ChannelDocument::Personal(d),
                ChannelSessionDocument::Personal(s),
                ChannelKind::Personal,
            ) => {
                d.id == key.channel_id
                    && s.channel_id == key.channel_id
                    && !d.archived
                    && !s.id.is_nil()
                    && s.definition_revision <= d.revision
            }
            _ => false,
        }
    }
}

#[derive(Debug)]
struct HomeReturn {
    owner: Owner,
    visit: Uuid,
    key: ChannelKey,
    window: iced::window::Id,
    channel_epoch: Uuid,
    /// The frame the channel was opened over (D17).
    caller: ferrex_presentation::navigation::FrameId,
    home: crate::domains::ui::views::tenfoot::home::TenFootHomeState,
    focus: Option<crate::domains::ui::tabs::HomeFocusState>,
    carousel: crate::domains::ui::views::virtual_carousel::CarouselFocus,
    channel: Option<ChannelReturn>,
}
impl HomeReturn {
    fn capture(state: &State, action: &Action) -> Self {
        use crate::domains::ui::tabs::{TabId, TabState};
        let mut saved = Self {
            owner: action.token.owner.clone(),
            visit: action.token.visit,
            key: action.key,
            window: action.window,
            channel_epoch: state.domains.ui.state.channels.epoch,
            caller: state.domains.ui.state.navigation.view().top.id,
            home: state.domains.ui.state.tenfoot_home.clone(),
            focus: match state.tab_manager.get_tab(TabId::Home) {
                Some(TabState::Home(h)) => Some(h.focus.clone()),
                _ => None,
            },
            carousel: state.domains.ui.state.carousel_focus.clone(),
            channel: capture_return(state),
        };
        if let Some(channel) = &saved.channel {
            if state.interface_mode.is_tenfoot() {
                saved.home.scroll_y = channel.observed_outer_y();
            } else if let Some(focus) = saved.focus.as_mut() {
                focus.scroll_y = channel.observed_outer_y();
            }
        }
        saved
    }
    fn retained(&self, state: &State) -> bool {
        if !self.owner.current(state)
            || state.windows.get(WindowKind::Main) != Some(self.window)
            || self.visit != data(state).visit
            || self.channel_epoch != state.domains.ui.state.channels.epoch
        {
            return false;
        }
        if matches!(
            state.domains.ui.state.view,
            ViewState::Player
                | ViewState::LoadingVideo { .. }
                | ViewState::VideoError { .. }
        ) {
            return state.domains.ui.state.navigation.playing();
        }
        if !matches!(state.domains.ui.state.view, ViewState::Channels) {
            return false;
        }
        let channels = &state.domains.ui.state.channels;
        match self.key.kind {
            ChannelKind::Finite => {
                channels.personal_finite
                    && channels.selected == Some(self.key.channel_id)
            }
            ChannelKind::Personal => {
                !channels.personal_finite
                    && match channels.personal.presentation.route {
                        personal::model::Route::Board(id) => {
                            id == self.key.channel_id
                        }
                        personal::model::Route::Sources(id)
                        | personal::model::Route::Picker(id)
                        | personal::model::Route::SourceSettings(id, _)
                        | personal::model::Route::TurnSettings(id) => {
                            channels.personal.draft.as_ref().is_some_and(|d| {
                                d.id == id
                                    && d.editing.map(|v| v.0)
                                        == Some(self.key.channel_id)
                            })
                        }
                        _ => false,
                    }
            }
        }
    }
    fn board(&self, state: &State) -> bool {
        if !self.retained(state)
            || !matches!(state.domains.ui.state.view, ViewState::Channels)
        {
            return false;
        }
        let c = &state.domains.ui.state.channels;
        match self.key.kind {
            ChannelKind::Finite => c.draft.is_none() && c.upcoming.is_none(),
            ChannelKind::Personal => {
                matches!(c.personal.presentation.route, personal::model::Route::Board(id) if id == self.key.channel_id)
            }
        }
    }
}
fn open(state: &mut State, action: Action) -> Task<DomainMessage> {
    if action.key.kind == ChannelKind::Finite {
        let c = &state.domains.ui.state.channels;
        if c.draft.is_some() || c.upcoming.is_some() {
            data_mut(state).error = Some(
                "Finish or discard the open lineup changes in Channels first.",
            );
            return Task::none();
        }
        if c.busy
            || c.commands.pending.is_some()
            || c.save_attempt.is_some()
            || c.archive_request.is_some()
            || c.preview_request.is_some()
        {
            data_mut(state).error = Some("Channel operation pending");
            return Task::none();
        }
    }
    let Some(_caller) =
        crate::domains::ui::playback_ui::origin::capture_home_channel_caller(
            state,
            &action.slot,
            ChannelAction::Open,
        )
    else {
        return Task::none();
    };
    let mut saved = HomeReturn::capture(state, &action);
    // The channel opens as a frame over Home, under Channels.
    let navigate = shell_ui::navigation::open_channel_board(state);
    let open = match action.key.kind {
        ChannelKind::Personal => {
            crate::domains::ui::channels::update(
                state,
                crate::domains::ui::channels::ChannelsMessage::Personal(
                    personal::Message::Open(action.key.channel_id),
                ),
            )
            .task
        }
        ChannelKind::Finite => {
            state.domains.ui.state.channels.personal_finite = true;
            let select = crate::domains::ui::channels::update(
                state,
                crate::domains::ui::channels::ChannelsMessage::Select(
                    action.key.channel_id,
                ),
            )
            .task;
            let refresh = crate::domains::ui::channels::update(
                state,
                crate::domains::ui::channels::ChannelsMessage::Refresh,
            )
            .task;
            Task::batch([select, refresh])
        }
    };
    saved.channel_epoch = state.domains.ui.state.channels.epoch;
    data_mut(state).return_to = Some(saved);
    Task::batch([navigate, open])
}
/// Both native Back and the visible board Back use this one guarded caller.
/// Modal/editor Back remains with its current owner.
pub fn before_navigation(
    state: &mut State,
    message: &UiMessage,
) -> Option<DomainUpdateResult> {
    use crate::domains::ui::channels::ChannelsMessage;
    if matches!(
        message,
        UiMessage::Shell(shell_ui::UiShellMessage::SelectDestination(_))
            | UiMessage::Channels(ChannelsMessage::Select(_))
            | UiMessage::Channels(ChannelsMessage::Personal(
                personal::Message::Open(_)
            ))
    ) {
        data_mut(state).return_to = None;
        cancel_return_focus(state);
        return None;
    }
    if state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.collection_save.visible
        || crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        || state.domains.ui.state.tenfoot_shell.confirm_sign_out
        || shell_ui::tenfoot::editor_active(state)
        || crate::domains::ui::views::tenfoot::access::server_editing(state)
        || state.domains.ui.state.poster_menu_open.is_some()
    {
        return None;
    }
    let saved = data(state).return_to.as_ref()?;
    let back = match message {
        UiMessage::Shell(shell_ui::UiShellMessage::NavigateBack) => true,
        UiMessage::Channels(ChannelsMessage::Personal(
            personal::Message::Back,
        )) => saved.key.kind == ChannelKind::Personal,
        UiMessage::Channels(ChannelsMessage::PersonalDirectory) => {
            saved.key.kind == ChannelKind::Finite
        }
        _ => false,
    };
    if !back || !saved.board(state) {
        return None;
    }
    let saved = data_mut(state).return_to.take()?;
    if saved.key.kind == ChannelKind::Personal {
        // Pop the existing Board presentation parent. Its Directory read/focus
        // effects are superseded by leaving Channels immediately below; no
        // runtime or pending operation is replaced by the outer Home return.
        drop(personal::update(
            &mut state.domains.ui.state.channels.personal,
            personal::Message::Back,
        ));
    }
    let returned = shell_ui::navigation::return_to(state, saved.caller)
        .unwrap_or_else(Task::none);
    state.domains.ui.state.tenfoot_home = saved.home;
    state.domains.ui.state.carousel_focus = saved.carousel;
    let scroll = if saved.channel.is_some() {
        None
    } else if state.interface_mode.is_tenfoot() {
        Some((
            state.domains.ui.state.tenfoot_home.scrollable_id.clone(),
            state.domains.ui.state.tenfoot_home.scroll_y,
        ))
    } else {
        saved
            .focus
            .as_ref()
            .map(|f| (f.scrollable_id.clone(), f.scroll_y))
    };
    if let Some(focus) = saved.focus {
        if let Some(crate::domains::ui::tabs::TabState::Home(home)) = state
            .tab_manager
            .get_tab_mut(crate::domains::ui::tabs::TabId::Home)
        {
            home.focus = focus;
        }
    }
    if let Some(channel) = saved.channel {
        restore_return(state, channel);
    }
    let scroll = scroll.map_or_else(Task::none, |(id, y)| {
        iced::widget::operation::scroll_to(
            id,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
        )
    });
    Some(DomainUpdateResult::task(Task::batch([
        returned,
        scroll,
        crate::domains::ui::channels::personal_root::synchronize(state),
        super::reconcile(state),
    ])))
}
