//! Version-aware editable preset entry over the existing authoring/Follow ports.
use super::{Effect, Message, PersonalState, ReadRequest, model::*, update};
use ferrex_player_api::channels::{ChannelPresetV1, PresetDescriptorV1};

pub fn descriptor(
    state: &PersonalState,
    preset: ChannelPresetV1,
) -> Option<&PresetDescriptorV1> {
    state
        .standard
        .as_ref()
        .filter(|capability| capability.version == 1)?
        .presets
        .iter()
        .find(|descriptor| descriptor.preset == preset)
}
pub fn supported(
    state: &PersonalState,
    descriptor: &PresetDescriptorV1,
) -> bool {
    use ferrex_core::api::types::channels as wire;
    let Some(limits) = &state.limits else {
        return false;
    };
    if descriptor.source_order != wire::SourceOrder::ShuffledRounds
        || descriptor.turn_length != wire::TurnLength::OneItem
        || !limits.source_orders.contains(&SourceOrder::ShuffledRounds)
        || !limits.turn_kinds.contains(&TurnKind::OneItem)
    {
        return false;
    }
    let defaults = &descriptor.source_defaults;
    match descriptor.preset {
        ChannelPresetV1::Following => {
            limits.follow
                && defaults.progress_policy
                    == wire::ChannelProgressPolicy::Ordinary
                && defaults.independent_start.is_none()
                && defaults.caught_up == wire::CaughtUpBehavior::Wait
                && defaults.collection_processing
                    == wire::CollectionProcessing::AfterEpisode
                && limits.processing.contains(&Processing::AfterEpisode)
                && limits.caught_up.contains(&CaughtUp::Wait)
        }
        ChannelPresetV1::FavoriteReruns => {
            defaults.progress_policy == wire::ChannelProgressPolicy::Independent
                && defaults.independent_start
                    == Some(wire::IndependentStart::Beginning)
                && defaults.caught_up == wire::CaughtUpBehavior::Repeat
                && defaults.collection_processing
                    == wire::CollectionProcessing::AfterTurn
                && limits.processing.contains(&Processing::AfterTurn)
                && limits.caught_up.contains(&CaughtUp::Repeat)
        }
        ChannelPresetV1::Unknown => false,
    }
}
pub fn available(state: &PersonalState, preset: ChannelPresetV1) -> bool {
    descriptor(state, preset)
        .is_some_and(|descriptor| supported(state, descriptor))
}
pub fn following_entry(state: &PersonalState) -> bool {
    state
        .preset_seed
        .as_ref()
        .is_some_and(|seed| seed.preset == ChannelPresetV1::Following)
}
pub(super) fn seed_supported(state: &PersonalState) -> bool {
    state
        .preset_seed
        .as_ref()
        .is_none_or(|seed| supported(state, seed))
}
pub fn home_summaries_available(state: &PersonalState) -> bool {
    state.limits.is_some()
        && state.standard.as_ref().is_some_and(|capability| {
            capability.version == 1
                && capability.home_summaries_version == Some(1)
        })
}
pub(super) fn begin(
    state: &mut PersonalState,
    preset: ChannelPresetV1,
) -> Vec<Effect> {
    start(state, preset, true)
}

pub(super) fn find_series(state: &mut PersonalState) -> Vec<Effect> {
    start(state, ChannelPresetV1::Following, false)
}
pub fn following_picker(state: &PersonalState) -> bool {
    following_entry(state)
        && state.presentation.picker_tab == PickerTab::Series
        && state.draft.as_ref().is_some_and(|draft| {
            state.presentation.route == Route::Picker(draft.id)
        })
}

fn start(
    state: &mut PersonalState,
    preset: ChannelPresetV1,
    open_existing: bool,
) -> Vec<Effect> {
    let Some(seed) = descriptor(state, preset)
        .filter(|descriptor| supported(state, descriptor))
        .cloned()
    else {
        return Vec::new();
    };
    if open_existing && preset == ChannelPresetV1::Following {
        if let Some(channel) = state.following_channel {
            return vec![Effect::OpenPersonal(channel)];
        }
    }
    if state.draft.is_some() {
        state.error = Some(
            "Finish or discard your channel draft before starting another."
                .into(),
        );
        return Vec::new();
    }
    let mut draft = Draft::new();
    draft.title = match preset {
        ChannelPresetV1::Following => "Following",
        _ => "Favorite reruns",
    }
    .into();
    let id = draft.id;
    state.draft = Some(draft);
    state.preview = None;
    state.definition_review = None;
    state.preset_seed = Some(seed);
    state.preset_follow = None;
    if preset == ChannelPresetV1::Following {
        state.presentation.series_query.clear();
        state.series_picker = PickerPage::default();
        state.presentation.picker_tab = PickerTab::Series;
        let mut effects = state.navigate(
            Route::Picker(id),
            FocusKey::PickerTab(PickerTab::Series),
            true,
        );
        effects.extend(state.picker(false));
        effects.extend(
            state.request(ReadTarget::Following, ReadRequest::Following),
        );
        effects
    } else {
        state.navigate(Route::Sources(id), FocusKey::Name(id), true)
    }
}
/// A button which offered to open an existing channel must never turn
/// into a Follow write after a refresh, a new query or a return visit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesChoice {
    pub series: ferrex_model::SeriesID,
    pub channel: Option<uuid::Uuid>,
    scene: uuid::Uuid,
    page: uuid::Uuid,
    membership: uuid::Uuid,
}
impl SeriesChoice {
    pub fn for_row(state: &PersonalState, item: &PickerItem) -> Option<Self> {
        let SourceTarget::Series(series) = item.target else {
            return None;
        };
        let draft = state.draft.as_ref()?;
        let page = state.picker_page();
        if !state.visible
            || !following_entry(state)
            || state.presentation.route != Route::Picker(draft.id)
            || state.presentation.picker_tab != PickerTab::Series
            || !page.loaded
            || page.error.is_some()
            || !state.following.loaded
            || state.following.error.is_some()
            || state.reads.in_flight(&ReadTarget::Following)
            || state
                .reads
                .in_flight(&ReadTarget::Picker(draft.id, PickerTab::Series))
            || !available(state, ChannelPresetV1::Following)
            || pending_follow(state)
        {
            return None;
        }
        Some(Self {
            series,
            channel: state.following.get(series).map(|m| m.channel_id),
            scene: state.scene,
            page: page.generation,
            membership: state.following.generation,
        })
    }
    pub fn row<'a>(&self, state: &'a PersonalState) -> Option<&'a PickerItem> {
        state.picker_page().items.iter().find(|item| {
            item.target == SourceTarget::Series(self.series)
                && Self::for_row(state, item).as_ref() == Some(self)
        })
    }
}

pub fn pending_follow(state: &PersonalState) -> bool {
    state.preset_follow.is_some_and(|(_, command, _)| {
        state
            .writes
            .get(&command)
            .is_some_and(|attempt| attempt.unresolved())
    })
}

pub(super) fn choose_following(
    state: &mut PersonalState,
    item: PickerItem,
) -> Vec<Effect> {
    let SourceTarget::Series(series) = item.target else {
        return Vec::new();
    };
    if pending_follow(state)
        || !available(state, ChannelPresetV1::Following)
        || !state.following.loaded
    {
        return Vec::new();
    }
    let Some(draft) = state.draft.as_ref() else {
        return Vec::new();
    };
    let draft_id = draft.id;
    if let Some(member) = state.following.get(series) {
        let channel = member.channel_id;
        state.draft = None;
        state.preset_seed = None;
        return vec![Effect::OpenPersonal(channel)];
    }
    let effects = update(state, Message::Follow(series));
    if let [Effect::Write { command_id, .. }] = effects.as_slice() {
        state.preset_follow = Some((draft_id, *command_id, series));
    }
    effects
}
pub(super) fn settle_following(state: &mut PersonalState) -> Vec<Effect> {
    let Some((draft_id, command, series)) = state.preset_follow else {
        return Vec::new();
    };
    if !state
        .writes
        .get(&command)
        .is_some_and(|attempt| attempt.phase == WritePhase::Committed)
    {
        return Vec::new();
    }
    state.preset_follow = None;
    if !matches!(state.presentation.route, Route::Picker(id) if id == draft_id)
        || !state
            .draft
            .as_ref()
            .is_some_and(|draft| draft.id == draft_id)
    {
        return Vec::new();
    }
    let Some(member) = state.following.get(series) else {
        state.error = Some("That earlier Follow action is settled, but the series is not currently enrolled. Follow again to add it.".into());
        return Vec::new();
    };
    let channel = member.channel_id;
    state.following_channel = Some(channel);
    state.draft = None;
    state.preset_seed = None;
    let mut effects =
        state.navigate(Route::Board(channel), FocusKey::Play(channel), false);
    effects.extend(
        state.request(
            ReadTarget::Session(channel),
            ReadRequest::Session(channel),
        ),
    );
    effects
}
