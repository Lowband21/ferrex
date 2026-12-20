//! Server-qualified canonical selection edits; existing preview/Save owns commit.
use super::{
    Effect, PersonalState, ReadRequest, ReadResponse, WritePayload, model::*,
};
use ferrex_model::channels::CanonicalSeriesKey;
use ferrex_player_api::channels::{
    IndependentSelectionEditV1, IndependentSeriesSelectionV1,
    PersonalChannelError, PersonalDelivery, PersonalResult,
    QualifiedIndependentSelectionV1, SeriesEpisodeWindowV1,
};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Message {
    Load(Uuid),
    More,
    Set {
        canonical_series_key: CanonicalSeriesKey,
        selection: IndependentSeriesSelectionV1,
    },
    Retain(CanonicalSeriesKey),
    ReviewSaved,
    PreviewChanges,
    UseSaved,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PageStatus {
    #[default]
    Idle,
    Loading,
    Loaded,
    Unsupported,
    Failed,
}
#[derive(Debug, Default)]
pub struct Page {
    pub channel_id: Option<Uuid>,
    pub items: Vec<QualifiedIndependentSelectionV1>,
    pub definition_revision: Option<u64>,
    pub next_cursor: Option<String>,
    pub status: PageStatus,
    pub error: Option<PersonalChannelError>,
    pub pending: Option<ReadKey>,
    pub scope: Option<(Authority, Uuid)>,
    cursor: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Plan {
    pub key: ReadKey,
    pub preview_id: Uuid,
    pub rows: Vec<QualifiedIndependentSelectionV1>,
}
#[derive(Debug)]
pub struct Working {
    pub draft_id: DraftId,
    pub edits: HashMap<CanonicalSeriesKey, IndependentSelectionEditV1>,
    pub plan: Option<Plan>,
    pub display: Option<Plan>,
    pub review: Option<Plan>,
    pub review_requested: bool,
}
#[derive(Debug, Clone)]
struct Submitted {
    draft_id: DraftId,
    edits: HashMap<CanonicalSeriesKey, IndependentSelectionEditV1>,
}
#[derive(Debug, Default)]
pub struct State {
    pub page: Page,
    pub working: Option<Working>,
    pub missing_route: bool,
    pub error: Option<String>,
    submitted: HashMap<Uuid, Submitted>,
}
pub fn advertised(state: &PersonalState) -> bool {
    state.limits.is_some()
        && state.standard.as_ref().is_some_and(|cap| {
            cap.version == 1 && cap.independent_selection_version == Some(1)
        })
}
pub(super) fn enabled(state: &PersonalState) -> bool {
    advertised(state) && !state.selection.missing_route
}
impl State {
    pub(super) fn bind_draft(&mut self, id: DraftId) {
        if self
            .working
            .as_ref()
            .is_none_or(|working| working.draft_id != id)
        {
            self.working = Some(Working {
                draft_id: id,
                edits: HashMap::new(),
                plan: None,
                display: None,
                review: None,
                review_requested: false,
            });
            self.error = None;
        }
    }
    pub fn edits(&self, id: DraftId) -> Vec<IndependentSelectionEditV1> {
        let Some(working) = self
            .working
            .as_ref()
            .filter(|working| working.draft_id == id)
        else {
            return vec![];
        };
        let mut edits = working.edits.iter().collect::<Vec<_>>();
        edits.sort_by_key(|(key, _)| key.storage_key());
        edits.into_iter().map(|(_, edit)| edit.clone()).collect()
    }
    pub(super) fn discard(&mut self, id: DraftId) {
        if self
            .working
            .as_ref()
            .is_some_and(|working| working.draft_id == id)
        {
            self.working = None;
            self.error = None;
        }
    }
}
fn plan_current(state: &PersonalState, plan: &Plan, draft: &Draft) -> bool {
    state.authority.as_ref() == Some(&plan.key.authority)
        && state.scene == plan.key.scene
        && plan.key.target == ReadTarget::Preview(draft.id)
        && plan.key.generation == draft.generation
}
pub fn qualified_rows(
    state: &PersonalState,
) -> &[QualifiedIndependentSelectionV1] {
    let Some(draft) = &state.draft else {
        return &[];
    };
    state
        .selection
        .working
        .as_ref()
        .filter(|working| working.draft_id == draft.id)
        .and_then(|working| working.plan.as_ref())
        .filter(|plan| plan_current(state, plan, draft))
        .map_or(&[], |plan| plan.rows.as_slice())
}
/// Display keeps the user's context during preview loading; edit admission
/// still requires qualified_rows at the exact current draft generation.
pub fn display_rows(
    state: &PersonalState,
) -> &[QualifiedIndependentSelectionV1] {
    let Some(draft) = &state.draft else {
        return &[];
    };
    if !state.visible || !advertised(state) {
        return &[];
    }
    state
        .selection
        .working
        .as_ref()
        .filter(|working| working.draft_id == draft.id)
        .and_then(|working| working.display.as_ref())
        .filter(|plan| {
            state.authority.as_ref() == Some(&plan.key.authority)
                && state.scene == plan.key.scene
        })
        .map_or(&[], |plan| plan.rows.as_slice())
}
pub fn saved_rows(state: &PersonalState) -> &[QualifiedIndependentSelectionV1] {
    let page = &state.selection.page;
    if !state.visible
        || !advertised(state)
        || !matches!(page.status, PageStatus::Loaded | PageStatus::Loading)
        || state
            .authority
            .as_ref()
            .zip(page.scope.as_ref())
            .is_none_or(|(authority, (scope, scene))| {
                authority != scope || state.scene != *scene
            })
    {
        return &[];
    }
    &page.items
}
pub(super) fn save_blocked(
    state: &PersonalState,
    draft: &Draft,
    preview: &Preview,
) -> Option<&'static str> {
    let Some(working) = state.selection.working.as_ref().filter(|working| {
        working.draft_id == draft.id && !working.edits.is_empty()
    }) else {
        return None;
    };
    if !enabled(state) {
        return Some("Episode selection isn’t available on this server.");
    }
    if working.plan.as_ref().is_none_or(|plan| {
        !plan_current(state, plan, draft) || plan.preview_id != preview.id
    }) {
        return Some("Preview your episode changes before saving.");
    }
    None
}
// Compare deterministic unions only; wire locators/canonical identity remain server-owned.
pub(super) fn normalized(
    selection: &IndependentSeriesSelectionV1,
) -> IndependentSeriesSelectionV1 {
    let IndependentSeriesSelectionV1::Only { windows } = selection else {
        return selection.clone();
    };
    let mut seasons: BTreeMap<u16, Vec<(u16, u16)>> = BTreeMap::new();
    let mut whole = std::collections::HashSet::new();
    for window in windows {
        match (window.first_episode, window.last_episode) {
            (Some(first), Some(last)) => seasons
                .entry(window.season_number)
                .or_default()
                .push((first, last)),
            (None, None) => {
                whole.insert(window.season_number);
                seasons.entry(window.season_number).or_default();
            }
            _ => {}
        }
    }
    let mut result = vec![];
    for (season, mut ranges) in seasons {
        if whole.contains(&season) {
            result.push(SeriesEpisodeWindowV1 {
                season_number: season,
                first_episode: None,
                last_episode: None,
            });
            continue;
        }
        ranges.sort_unstable();
        let mut merged: Vec<(u16, u16)> = vec![];
        for (first, last) in ranges {
            if let Some(previous) = merged
                .last_mut()
                .filter(|previous| first <= previous.1.saturating_add(1))
            {
                previous.1 = previous.1.max(last);
            } else {
                merged.push((first, last));
            }
        }
        result.extend(merged.into_iter().map(|(first, last)| {
            SeriesEpisodeWindowV1 {
                season_number: season,
                first_episode: Some(first),
                last_episode: Some(last),
            }
        }));
    }
    IndependentSeriesSelectionV1::Only { windows: result }
}
pub(super) fn install_preview(
    state: &mut PersonalState,
    key: &ReadKey,
    preview: &Preview,
    rows: Option<Vec<QualifiedIndependentSelectionV1>>,
    review: bool,
) -> bool {
    let Some(draft) = state.draft.as_ref().filter(|draft| {
        key.target == ReadTarget::Preview(draft.id)
            && key.generation == draft.generation
    }) else {
        return false;
    };
    let id = draft.id;
    state.selection.bind_draft(id);
    let working = state.selection.working.as_mut().unwrap();
    let Some(rows) = rows else {
        state.selection.missing_route = true;
        working.plan = None;
        working.display = None;
        return working.edits.is_empty() && !review;
    };
    if !review
        && working.edits.iter().any(|(canonical, edit)| {
            rows.iter()
                .find(|row| row.canonical_series_key == *canonical)
                .is_none_or(|row| {
                    row.selection_revision != edit.expected_selection_revision
                        || row.selection != normalized(&edit.selection)
                })
        })
    {
        state.selection.error = Some(
            "Couldn’t confirm the episode changes. Reload them before saving."
                .into(),
        );
        return false;
    }
    let plan = Plan {
        key: key.clone(),
        preview_id: preview.id,
        rows,
    };
    working.display = Some(plan.clone());
    if review {
        working.review = Some(plan);
        working.review_requested = false;
    } else {
        working.plan = Some(plan);
        working.review = None;
    }
    state.selection.error = None;
    true
}
pub(super) fn capture_save(
    state: &mut PersonalState,
    id: Uuid,
    payload: &WritePayload,
) {
    let WritePayload::Save { draft, .. } = payload else {
        return;
    };
    let Some(working) = state
        .selection
        .working
        .as_ref()
        .filter(|working| working.draft_id == draft.id)
    else {
        return;
    };
    state
        .selection
        .submitted
        .retain(|id, _| state.writes.contains_key(id));
    state
        .selection
        .submitted
        .entry(id)
        .or_insert_with(|| Submitted {
            draft_id: draft.id,
            edits: working.edits.clone(),
        });
}
pub(super) fn saved(state: &mut PersonalState, command: Uuid, channel: Uuid) {
    if let Some(submitted) = state.selection.submitted.remove(&command) {
        if let Some(working) = state
            .selection
            .working
            .as_mut()
            .filter(|working| working.draft_id == submitted.draft_id)
        {
            working.edits.retain(|canonical, edit| {
                submitted.edits.get(canonical) != Some(edit)
            });
            working.plan = None;
            working.review = None;
        }
    }
    if state.selection.page.channel_id == Some(channel) {
        state.selection.page = Page::default();
    }
}
pub fn update(state: &mut PersonalState, message: Message) -> Vec<Effect> {
    match message {
        Message::Load(channel) => request_page(state, channel, None),
        Message::More => {
            let page = &state.selection.page;
            let (Some(channel), Some(cursor)) =
                (page.channel_id, page.next_cursor.clone())
            else {
                return vec![];
            };
            request_page(state, channel, Some(cursor))
        }
        other => {
            let Some(draft) = state.draft.as_ref() else {
                return vec![];
            };
            if !state.visible
                || !matches!(state.presentation.route,Route::Sources(id) if id==draft.id)
                || (!enabled(state)
                    && !matches!(other, Message::UseSaved | Message::Retain(_)))
                || state.unresolved_save(draft.id)
            {
                return vec![];
            }
            let id = draft.id;
            match other {
                Message::Set {
                    canonical_series_key,
                    selection,
                } => {
                    if !selection.valid()
                        || matches!(&selection,IndependentSeriesSelectionV1::Only { windows } if windows.len()>100)
                    {
                        state.selection.error = Some(
                            "Review the season and episode ranges.".into(),
                        );
                        return vec![];
                    }
                    let Some(row) = qualified_rows(state)
                        .iter()
                        .find(|row| {
                            row.canonical_series_key == canonical_series_key
                        })
                        .cloned()
                    else {
                        return vec![];
                    };
                    if !row.editable {
                        state.selection.error=Some("Add this series to an independent source before changing its episodes.".into());
                        return vec![];
                    }
                    let Some(series_id) = row.series_id else {
                        return vec![];
                    };
                    let working = state.selection.working.as_mut().unwrap();
                    working.edits.insert(
                        canonical_series_key,
                        IndependentSelectionEditV1 {
                            series_id,
                            expected_selection_revision: row.selection_revision,
                            selection,
                        },
                    );
                    working.plan = None;
                    working.review = None;
                    working.review_requested = false;
                }
                Message::Retain(canonical) => {
                    let Some(working) = state
                        .selection
                        .working
                        .as_mut()
                        .filter(|working| working.draft_id == id)
                    else {
                        return vec![];
                    };
                    if working.edits.remove(&canonical).is_none() {
                        return vec![];
                    }
                    working.plan = None;
                    working.review = None;
                    working.review_requested = false;
                }
                Message::ReviewSaved => {
                    state.selection.bind_draft(id);
                    state
                        .selection
                        .working
                        .as_mut()
                        .unwrap()
                        .review_requested = true;
                    state.draft.as_mut().unwrap().changed();
                    return state.preview();
                }
                Message::PreviewChanges => {
                    let Some(review) = state
                        .selection
                        .working
                        .as_ref()
                        .and_then(|working| working.review.as_ref())
                        .filter(|review| {
                            plan_current(
                                state,
                                review,
                                state.draft.as_ref().unwrap(),
                            )
                        })
                        .cloned()
                    else {
                        return vec![];
                    };
                    let working = state.selection.working.as_mut().unwrap();
                    let mut rebased = working.edits.clone();
                    for (canonical, edit) in &mut rebased {
                        let Some(row) = review
                            .rows
                            .iter()
                            .find(|row| row.canonical_series_key == *canonical)
                        else {
                            state.selection.error=Some("Couldn’t confirm this series. Reload the episode settings.".into());
                            return vec![];
                        };
                        if !row.editable {
                            state.selection.error=Some("Add an independent source to edit this selection.".into());
                            return vec![];
                        }
                        let Some(series_id) = row.series_id else {
                            state.selection.error =
                                Some("This series is unavailable.".into());
                            return vec![];
                        };
                        edit.series_id = series_id;
                        edit.expected_selection_revision =
                            row.selection_revision;
                    }
                    working.edits = rebased;
                    working.review = None;
                    working.plan = None;
                }
                Message::UseSaved => {
                    let Some(working) = state
                        .selection
                        .working
                        .as_mut()
                        .filter(|working| working.draft_id == id)
                    else {
                        return vec![];
                    };
                    working.edits.clear();
                    working.plan = None;
                    working.review = None;
                    working.review_requested = false;
                }
                _ => unreachable!(),
            }
            state.draft.as_mut().unwrap().changed();
            state.selection.error = None;
            state.preview()
        }
    }
}
fn request_page(
    state: &mut PersonalState,
    channel: Uuid,
    cursor: Option<String>,
) -> Vec<Effect> {
    if !state.visible || !advertised(state) || channel.is_nil() {
        return vec![];
    }
    let Some(authority) = state.authority.clone() else {
        return vec![];
    };
    let page = &mut state.selection.page;
    if page.pending.as_ref().is_some_and(|key| {
        key.authority == authority && key.scene == state.scene
    }) {
        return vec![];
    }
    if cursor.is_some()
        && (page.channel_id != Some(channel)
            || page.scope.as_ref() != Some(&(authority.clone(), state.scene)))
    {
        return vec![];
    }
    if cursor.is_none() {
        *page = Page {
            channel_id: Some(channel),
            ..Default::default()
        };
    }
    // Independent page ledger reuses the existing channel-scoped key envelope,
    // never the session gate/cache. Unique request IDs distinguish parallel reads.
    let key = ReadKey {
        authority,
        scene: state.scene,
        target: ReadTarget::Session(channel),
        request: Uuid::new_v4(),
        generation: Uuid::new_v4(),
    };
    page.pending = Some(key.clone());
    page.cursor = cursor.clone();
    page.status = PageStatus::Loading;
    page.error = None;
    state.selection.missing_route = false;
    vec![Effect::Read {
        key,
        request: ReadRequest::Selections {
            channel_id: channel,
            cursor,
        },
    }]
}
pub(super) fn read_completed(
    state: &mut PersonalState,
    key: ReadKey,
    result: PersonalResult<ReadResponse>,
) -> Vec<Effect> {
    let page = &mut state.selection.page;
    if page.pending.as_ref() != Some(&key) {
        return vec![];
    }
    page.pending = None;
    if state.authority.as_ref() != Some(&key.authority)
        || state.scene != key.scene
        || !state.visible
    {
        return vec![];
    }
    match result {
        Ok(ReadResponse::Selections(Some(response))) => {
            let malformed = page.channel_id != Some(response.channel_id)
                || (page.cursor.is_some()
                    && (page.definition_revision
                        != Some(response.definition_revision)
                        || response.items.iter().any(|row| {
                            page.items.iter().any(|old| {
                                old.canonical_series_key
                                    == row.canonical_series_key
                            })
                        })
                        || page
                            .items
                            .first()
                            .zip(response.items.first())
                            .is_some_and(|(old, new)| {
                                old.content_revision != new.content_revision
                                    || old.policy_revision
                                        != new.policy_revision
                            })));
            if malformed {
                page.items.clear();
                page.next_cursor = None;
                page.scope = None;
                page.status = PageStatus::Failed;
                page.error = Some(PersonalChannelError::protocol(
                    PersonalDelivery::ReadOnly,
                ));
            } else {
                if page.cursor.is_none() {
                    page.items = response.items;
                } else {
                    page.items.extend(response.items);
                }
                page.definition_revision = Some(response.definition_revision);
                page.next_cursor = response.next_cursor;
                page.scope = Some((key.authority, key.scene));
                page.status = PageStatus::Loaded;
            }
        }
        Ok(ReadResponse::Selections(None)) => {
            *page = Page {
                channel_id: page.channel_id,
                status: PageStatus::Unsupported,
                ..Default::default()
            };
            state.selection.missing_route = true;
        }
        Err(error) => {
            page.status = PageStatus::Failed;
            page.error = Some(error);
            page.next_cursor = None;
        }
        _ => {
            page.status = PageStatus::Failed;
            page.error = Some(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
        }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::super::{
        Message as ParentMessage,
        tests::{board, ready},
    };
    use super::*;
    use ferrex_model::{MediaID, SeriesID, channels::CanonicalProvider};
    use ferrex_player_api::channels::{
        PresetDescriptorV1, StandardDesktopChannelsCapabilityV1,
    };
    fn feature_state() -> PersonalState {
        let mut state = ready();
        state.standard = Some(StandardDesktopChannelsCapabilityV1 {
            version: 1,
            presets: Vec::<PresetDescriptorV1>::new(),
            home_summaries_version: None,
            independent_selection_version: Some(1),
            recent_activity_version: Some(1),
        });
        state
    }
    fn row(
        editable: bool,
        revision: u64,
        series: SeriesID,
    ) -> QualifiedIndependentSelectionV1 {
        QualifiedIndependentSelectionV1 {
            canonical_series_key: CanonicalSeriesKey {
                provider: CanonicalProvider::Tmdb,
                series_id: 42,
            },
            selection: IndependentSeriesSelectionV1::All,
            selection_revision: revision,
            content_revision: 123,
            policy_revision: 77,
            series_id: Some(MediaID::Series(series)),
            title: Some("Qualified series".into()),
            editable,
        }
    }
    fn key(effects: &[Effect]) -> ReadKey {
        effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Read { key, .. } => Some(key.clone()),
                _ => None,
            })
            .expect("read")
    }
    fn reply(
        state: &mut PersonalState,
        effects: &[Effect],
        rows: Vec<QualifiedIndependentSelectionV1>,
        review: bool,
    ) -> Vec<Effect> {
        let key = key(effects);
        let draft = state.draft.as_ref().unwrap();
        let preview = Preview {
            id: Uuid::new_v4(),
            expires_at: i64::MAX,
            content_hash: "selected-plan".into(),
            draft_id: draft.id,
            generation: draft.generation,
            initialization: HashMap::new(),
            forecast: ForecastView::default(),
        };
        super::super::update(
            state,
            ParentMessage::ReadCompleted {
                key,
                result: Ok(ReadResponse::SelectionPreview {
                    preview,
                    selections: Some(rows),
                    review,
                }),
            },
        )
    }
    fn editor(
        editable: bool,
    ) -> (PersonalState, QualifiedIndependentSelectionV1, Uuid) {
        let mut state = feature_state();
        let channel = Uuid::new_v4();
        let mut current = board(channel, 1);
        current.sources[0].progress = Progress::Independent;
        let SourceTarget::Series(series) = current.sources[0].target else {
            panic!("series");
        };
        state.boards.insert(channel, current);
        let effects =
            super::super::update(&mut state, ParentMessage::Edit(channel));
        let row = row(editable, 6, series);
        reply(&mut state, &effects, vec![row.clone()], false);
        (state, row, channel)
    }
    fn only(first: u16, last: u16) -> IndependentSeriesSelectionV1 {
        IndependentSeriesSelectionV1::Only {
            windows: vec![SeriesEpisodeWindowV1 {
                season_number: 2,
                first_episode: Some(first),
                last_episode: Some(last),
            }],
        }
    }
    #[test]
    fn episode_form_combines_windows_only_after_an_explicit_preview_and_declines_old_actions()
     {
        use super::super::episodes::{Change, Field, update as apply};
        let (mut state, series, _) = editor(true);
        let id = state.draft.as_ref().unwrap().id;
        let open = Change::Open {
            scene: state.scene,
            preview: state.preview.as_ref().unwrap().id,
            key: series.canonical_series_key,
        };
        apply(&mut state, open.clone());
        assert!(state.episodes.is_some());
        assert!(!state.save_enabled());
        apply(&mut state, Change::Type(Field::Season, "2".into()));
        let tick = ParentMessage::ForecastDue {
            authority: state.authority.clone().unwrap(),
            scene: state.scene,
        };
        assert!(super::super::update(&mut state, tick).is_empty());
        assert!(!state.reads.in_flight(&ReadTarget::Preview(id)));
        apply(&mut state, Change::Type(Field::Start, "7".into()));
        apply(&mut state, Change::Type(Field::End, "5".into()));
        apply(&mut state, Change::Add);
        assert!(apply(&mut state, Change::Apply).is_empty());
        assert!(state.episodes.is_some());
        apply(&mut state, Change::Type(Field::End, "8".into()));
        apply(&mut state, Change::Add);
        apply(&mut state, Change::Type(Field::Season, "2".into()));
        apply(&mut state, Change::Type(Field::Start, "6".into()));
        apply(&mut state, Change::Add);
        assert!(state.selection.edits(id).is_empty());
        let effects = apply(&mut state, Change::Apply);
        assert!(
            matches!(&effects[..],[Effect::Read{request:ReadRequest::SelectionPreview{edits,..},..}] if edits.len()==1 && edits[0].selection==only(6,8))
        );
        assert!(state.episodes.is_none());
        apply(&mut state, open);
        assert!(state.episodes.is_none());
        assert!(state.writes.is_empty());
    }

    #[test]
    fn selection_can_be_removed_when_the_negotiated_route_disappears() {
        let (mut state, series, _) = editor(true);
        let id = state.draft.as_ref().unwrap().id;
        let selection = update(
            &mut state,
            Message::Set {
                canonical_series_key: series.canonical_series_key,
                selection: only(1, 3),
            },
        );
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: key(&selection),
                result: Ok(ReadResponse::SelectionUnavailable(id)),
            },
        );
        assert!(state.selection.missing_route);
        assert!(!state.save_enabled());
        assert_eq!(state.selection.edits(id).len(), 1);
        let effects = update(&mut state, Message::UseSaved);
        assert!(state.selection.edits(id).is_empty());
        assert!(matches!(
            &effects[..],
            [Effect::Read {
                request: ReadRequest::Preview(_),
                ..
            }]
        ));
    }

    #[test]
    fn selection_activity_canonical_aliases_share_one_edit_and_normalized_preview_base()
     {
        let (mut state, mut qualified, _) = editor(true);
        let canonical = qualified.canonical_series_key;
        let effects = update(
            &mut state,
            Message::Set {
                canonical_series_key: canonical,
                selection: only(2, 7),
            },
        );
        assert!(
            matches!(&effects[0],Effect::Read { request:ReadRequest::SelectionPreview { edits,.. },.. } if edits.len()==1 && edits[0].expected_selection_revision==6)
        );
        qualified.selection = only(2, 7);
        qualified.series_id = Some(MediaID::Series(SeriesID(Uuid::new_v4())));
        reply(&mut state, &effects, vec![qualified.clone()], false);
        let overlapping = IndependentSeriesSelectionV1::Only {
            windows: vec![
                SeriesEpisodeWindowV1 {
                    season_number: 2,
                    first_episode: Some(3),
                    last_episode: Some(6),
                },
                SeriesEpisodeWindowV1 {
                    season_number: 2,
                    first_episode: Some(5),
                    last_episode: Some(10),
                },
            ],
        };
        let effects = update(
            &mut state,
            Message::Set {
                canonical_series_key: canonical,
                selection: overlapping,
            },
        );
        qualified.selection = only(3, 10);
        reply(&mut state, &effects, vec![qualified.clone()], false);
        let working = state.selection.working.as_ref().unwrap();
        assert_eq!(working.edits.len(), 1);
        assert_eq!(
            working.edits[&canonical].series_id,
            qualified.series_id.unwrap()
        );
        assert_eq!(working.edits[&canonical].expected_selection_revision, 6);
        assert!(state.save_enabled());
    }
    #[test]
    fn selection_activity_removed_and_ordinary_only_rows_wait_for_proposed_independent_membership()
     {
        let (mut state, mut qualified, channel) = editor(false);
        let canonical = qualified.canonical_series_key;
        assert!(
            update(
                &mut state,
                Message::Set {
                    canonical_series_key: canonical,
                    selection: only(1, 3)
                }
            )
            .is_empty()
        );
        assert!(state.selection.working.as_ref().unwrap().edits.is_empty());
        // A proposed independent source is reintroduced; only its qualified preview admits editing.
        state.draft.as_mut().unwrap().sources[0].progress = Progress::Ordinary;
        let source = state.draft.as_ref().unwrap().sources[0].id;
        let effects = super::super::update(
            &mut state,
            ParentMessage::SetProgress(source, Progress::Independent),
        );
        assert!(qualified_rows(&state).is_empty());
        assert!(
            update(
                &mut state,
                Message::Set {
                    canonical_series_key: canonical,
                    selection: only(1, 3)
                }
            )
            .is_empty()
        );
        qualified.editable = true;
        reply(&mut state, &effects, vec![qualified.clone()], false);
        assert!(
            !update(
                &mut state,
                Message::Set {
                    canonical_series_key: canonical,
                    selection: IndependentSeriesSelectionV1::All
                }
            )
            .is_empty()
        );
        assert_eq!(
            state.selection.working.as_ref().unwrap().edits[&canonical]
                .expected_selection_revision,
            6
        );
        assert_eq!(state.boards[&channel].definition_revision, 1);
        assert!(state.playback_pending.is_none());
    }
    #[test]
    fn selection_activity_omitted_maps_and_unknown_support_preserve_edits_without_all_fallback()
     {
        let (mut state, mut qualified, _) = editor(true);
        let canonical = qualified.canonical_series_key;
        let effects = update(
            &mut state,
            Message::Set {
                canonical_series_key: canonical,
                selection: IndependentSeriesSelectionV1::Only {
                    windows: vec![],
                },
            },
        );
        qualified.selection =
            IndependentSeriesSelectionV1::Only { windows: vec![] };
        reply(&mut state, &effects, vec![qualified], false);
        let id = state.draft.as_ref().unwrap().id;
        state
            .standard
            .as_mut()
            .unwrap()
            .independent_selection_version = Some(2);
        assert!(state.preview().is_empty());
        assert!(!state.save_enabled());
        assert_eq!(state.selection.edits(id).len(), 1);
        assert!(
            state.selection.working.as_ref().unwrap().edits[&canonical]
                .selection
                == IndependentSeriesSelectionV1::Only { windows: vec![] }
        );
        // Explicit Use saved removes the proposal when support returns; omission preserves stored settings.
        state
            .standard
            .as_mut()
            .unwrap()
            .independent_selection_version = Some(1);
        let effects = update(&mut state, Message::UseSaved);
        assert!(
            matches!(&effects[0],Effect::Read { request:ReadRequest::SelectionPreview { edits,.. },.. } if edits.is_empty())
        );
        assert!(state.selection.edits(id).is_empty());
    }
    #[test]
    fn selection_activity_saved_revision_review_is_explicit_and_keeps_the_current_turn()
     {
        let (mut state, mut qualified, channel) = editor(true);
        let canonical = qualified.canonical_series_key;
        let current = state.boards.get_mut(&channel).unwrap();
        current.session_revision = 12;
        current.current = Some(TurnView {
            key: "protected-turn".into(),
            source_id: current.sources[0].id,
            source_title: "A series".into(),
            progress: Progress::Independent,
            partial: false,
            items: vec![ItemView {
                media_id: MediaID::Episode(ferrex_model::EpisodeID(
                    Uuid::new_v4(),
                )),
                title: "Protected episode".into(),
                subtitle: None,
                duration_ms: Some(100_000),
                position_ms: 25_000,
                occurrence_id: Some(Uuid::new_v4()),
            }],
        });
        let occurrence =
            current.current.as_ref().unwrap().items[0].occurrence_id;
        let proposal = update(
            &mut state,
            Message::Set {
                canonical_series_key: canonical,
                selection: only(4, 9),
            },
        );
        let old = key(&proposal);
        let review = update(&mut state, Message::ReviewSaved);
        assert!(review.is_empty());
        let effects = super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: old,
                result: Err(PersonalChannelError::protocol(
                    PersonalDelivery::ReadOnly,
                )),
            },
        );
        assert!(
            matches!(&effects[0], Effect::Read { request: ReadRequest::SelectionPreview { review:true, edits, .. }, .. } if edits.is_empty())
        );
        qualified.selection_revision = 8;
        qualified.selection = only(1, 2);
        reply(&mut state, &effects, vec![qualified], true);
        assert_eq!(
            state.selection.working.as_ref().unwrap().edits[&canonical]
                .expected_selection_revision,
            6
        );
        assert!(!state.save_enabled());
        let effects = update(&mut state, Message::PreviewChanges);
        assert!(
            matches!(&effects[0],Effect::Read { request:ReadRequest::SelectionPreview { edits,.. },.. } if edits[0].expected_selection_revision==8 && edits[0].selection==only(4,9))
        );
        let current = state.boards[&channel].current.as_ref().unwrap();
        assert_eq!(current.key, "protected-turn");
        assert_eq!(current.items[0].occurrence_id, occurrence);
        assert_eq!(current.items[0].position_ms, 25_000);
        assert_eq!(state.boards[&channel].session_revision, 12);
    }
    #[test]
    fn selection_activity_uncertain_save_retries_its_original_private_plan_after_source_edits()
     {
        let (mut state, mut qualified, _) = editor(true);
        let canonical = qualified.canonical_series_key;
        let effects = update(
            &mut state,
            Message::Set {
                canonical_series_key: canonical,
                selection: only(4, 9),
            },
        );
        qualified.selection = only(4, 9);
        reply(&mut state, &effects, vec![qualified], false);
        let effects = super::super::update(&mut state, ParentMessage::Save);
        let [
            Effect::Write {
                command_id,
                payload: WritePayload::Save { preview, .. },
                ..
            },
        ] = effects.as_slice()
        else {
            panic!("save");
        };
        let command = *command_id;
        let original = preview.id;
        let auth = state.authority.clone().unwrap();
        super::super::update(
            &mut state,
            ParentMessage::WriteCompleted {
                authority: auth.clone(),
                command_id: command,
                result: Err(PersonalChannelError::protocol(
                    PersonalDelivery::Uncertain,
                )),
            },
        );
        assert!(
            update(
                &mut state,
                Message::Set {
                    canonical_series_key: canonical,
                    selection: only(1, 2)
                }
            )
            .is_empty()
        );
        super::super::update(
            &mut state,
            ParentMessage::NameChanged("Retained source edits".into()),
        );
        state
            .standard
            .as_mut()
            .unwrap()
            .independent_selection_version = None;
        let effects = super::super::update(
            &mut state,
            ParentMessage::RetryWrite(command),
        );
        assert!(
            matches!(effects.as_slice(),[Effect::Write { command_id,payload:WritePayload::Save { preview,.. },.. }] if *command_id==command && preview.id==original)
        );
        assert_eq!(
            state.selection.submitted[&command].edits[&canonical].selection,
            only(4, 9)
        );
        super::super::update(&mut state,ParentMessage::WriteCompleted { authority:auth,command_id:command,result:Err(PersonalChannelError { code:ferrex_player_api::channels::PersonalChannelCode::PreviewStale,delivery:PersonalDelivery::Rejected,status:Some(409) ,
message: None,
}) });
        assert_eq!(state.writes[&command].phase, WritePhase::Uncertain);
    }
    #[test]
    fn selection_activity_selection_paging_never_mixes_maps_or_clears_parallel_session_reads()
     {
        let mut state = feature_state();
        let channel = Uuid::new_v4();
        let session = state.request(
            ReadTarget::Session(channel),
            ReadRequest::Session(channel),
        );
        let page = update(&mut state, Message::Load(channel));
        let page_key = key(&page);
        let series = SeriesID(Uuid::new_v4());
        let first = row(false, 6, series);
        let response = ferrex_player_api::channels::IndependentSelectionsV1 {
            version: 1,
            channel_id: channel,
            definition_revision: 5,
            items: vec![first],
            next_cursor: Some("opaque-next".into()),
        };
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: page_key,
                result: Ok(ReadResponse::Selections(Some(response))),
            },
        );
        assert!(state.reads.in_flight(&ReadTarget::Session(channel)));
        let more = update(&mut state, Message::More);
        let key = key(&more);
        let response = ferrex_player_api::channels::IndependentSelectionsV1 {
            version: 1,
            channel_id: channel,
            definition_revision: 6,
            items: vec![],
            next_cursor: None,
        };
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key,
                result: Ok(ReadResponse::Selections(Some(response))),
            },
        );
        assert_eq!(state.selection.page.status, PageStatus::Failed);
        assert!(
            state.selection.page.items.is_empty()
                && state.selection.page.scope.is_none()
        );
        assert!(state.reads.in_flight(&ReadTarget::Session(channel)));
        let _ = session;
    }
    #[test]
    fn selection_activity_original_save_ack_keeps_new_intent_without_inferred_selector_revision()
     {
        let (mut state, mut qualified, channel) = editor(true);
        let canonical = qualified.canonical_series_key;
        let effects = update(
            &mut state,
            Message::Set {
                canonical_series_key: canonical,
                selection: only(4, 9),
            },
        );
        assert!(qualified_rows(&state).is_empty());
        assert_eq!(
            display_rows(&state)[0].title.as_deref(),
            Some("Qualified series")
        );
        qualified.selection = only(4, 9);
        reply(&mut state, &effects, vec![qualified.clone()], false);
        let effects = super::super::update(&mut state, ParentMessage::Save);
        let [Effect::Write { command_id, .. }] = effects.as_slice() else {
            panic!("save");
        };
        let command = *command_id;
        let authority = state.authority.clone().unwrap();
        super::super::update(
            &mut state,
            ParentMessage::WriteCompleted {
                authority: authority.clone(),
                command_id: command,
                result: Err(PersonalChannelError::protocol(
                    PersonalDelivery::Rejected,
                )),
            },
        );
        let effects = update(
            &mut state,
            Message::Set {
                canonical_series_key: canonical,
                selection: only(1, 2),
            },
        );
        qualified.selection = only(1, 2);
        reply(&mut state, &effects, vec![qualified], false);
        super::super::update(&mut state, ParentMessage::RetryWrite(command));
        super::super::update(
            &mut state,
            ParentMessage::WriteCompleted {
                authority,
                command_id: command,
                result: Ok(super::super::WriteResponse::Saved {
                    board: board(channel, 2),
                }),
            },
        );
        let draft = state.draft.as_ref().expect("new intent retained");
        let edits = state.selection.edits(draft.id);
        assert_eq!(edits[0].selection, only(1, 2));
        assert_eq!(edits[0].expected_selection_revision, 6); // Only a fresh server-qualified review may advance it.
        assert!(state.selection.working.as_ref().unwrap().plan.is_none());
        assert!(!state.save_enabled());
    }
    #[test]
    fn selection_activity_first_server_qualification_enters_range_preview_and_existing_save()
     {
        // Exact projection dependency: 5fa4bdacc751036f715725211d02684b91de9baa.
        // Same strict path for a direct Series and a never-filtered collection member.
        for collection_member in [false, true] {
            let mut state = feature_state();
            super::super::update(&mut state, ParentMessage::New);
            let series = SeriesID(Uuid::new_v4());
            let draft = state.draft.as_mut().unwrap();
            draft.title = "First episode range".into();
            let target = if collection_member {
                SourceTarget::Collection(
                    ferrex_core::api::types::collections::CollectionId(
                        Uuid::new_v4(),
                    ),
                )
            } else {
                SourceTarget::Series(series)
            };
            let source = draft
                .add_source(target.clone(), "A chosen source".into())
                .unwrap();
            let source = draft.source_mut(source).unwrap();
            source.progress = Progress::Independent;
            source.start = Some(StartAt::Beginning); // Explicit first-start choice, never a preset inference.
            let draft_id = state.draft.as_ref().unwrap().id;
            let first = state.preview();
            assert!(
                matches!(&first[0], Effect::Read { request: ReadRequest::SelectionPreview { edits, review: false, .. }, .. } if edits.is_empty())
            );
            assert!(qualified_rows(&state).is_empty());
            assert!(state.selection.edits(draft_id).is_empty());
            // This is supplied by the server's proposed-member projection, not inferred from the locator.
            let mut qualified = row(true, 0, series);
            reply(&mut state, &first, vec![qualified.clone()], false);
            assert_eq!(
                qualified_rows(&state)[0].selection,
                IndependentSeriesSelectionV1::All
            );
            assert_eq!(qualified_rows(&state)[0].selection_revision, 0);
            assert!(state.selection.edits(draft_id).is_empty()); // Qualification alone creates no saved-All edit.
            assert!(state.writes.is_empty());
            let canonical = qualified.canonical_series_key;
            let proposal = update(
                &mut state,
                Message::Set {
                    canonical_series_key: canonical,
                    selection: only(3, 6),
                },
            );
            assert!(
                matches!(&proposal[0], Effect::Read { request: ReadRequest::SelectionPreview { edits, .. }, .. }
        if edits.len() == 1 && edits[0].series_id == qualified.series_id.unwrap()
            && edits[0].expected_selection_revision == 0 && edits[0].selection == only(3, 6))
            );
            qualified.selection = only(3, 6);
            reply(&mut state, &proposal, vec![qualified], false);
            let preview_id = state.preview.as_ref().unwrap().id;
            let save = super::super::update(&mut state, ParentMessage::Save);
            let [
                Effect::Write {
                    command_id,
                    payload: WritePayload::Save { draft, preview },
                    ..
                },
            ] = save.as_slice()
            else {
                panic!("existing atomic Save");
            };
            assert!(draft.editing.is_none());
            assert_eq!(draft.sources.len(), 1);
            assert_eq!(draft.sources[0].target, target); // No standalone enrollment for the collection member.
            assert_eq!(preview.id, preview_id);
            let command = *command_id;
            let authority = state.authority.clone().unwrap();
            let mut saved = board(Uuid::new_v4(), 1);
            saved.title = draft.title.clone();
            saved.sources = draft.sources.clone();
            saved.source_order = draft.source_order;
            saved.turn_size =
                draft.turn_size(state.limits.as_ref().unwrap()).unwrap();
            let acknowledgement = super::super::update(
                &mut state,
                ParentMessage::WriteCompleted {
                    authority,
                    command_id: command,
                    result: Ok(super::super::WriteResponse::Saved {
                        board: saved,
                    }),
                },
            );
            assert_eq!(state.writes[&command].phase, WritePhase::Committed);
            assert!(state.draft.is_none());
            assert!(state.selection.edits(draft_id).is_empty());
            assert!(state.selection.page.items.is_empty()); // No predicted committed selector revision.
            assert!(
                state.activity.items.is_empty()
                    && state.playback_pending.is_none()
            );
            assert!(acknowledgement.iter().all(|effect| !matches!(
                effect,
                Effect::Write { .. } | Effect::Playback { .. }
            )));
        }
    }
}
