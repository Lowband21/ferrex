//! Local guide preferences and server facts. Titles in this table are only
//! the current authorized occurrence. Forecasts belong to the board.
use super::{Effect, Message, PersonalState, ReadRequest, model::*};
use crate::domains::search::keyboard::{
    QueryEdit, TenFootKeyboardAction, TenFootKeyboardKey, TenFootKeyboardState,
};
use ferrex_core::api::types::channels as wire;
use ferrex_core::api::types::sharing::ChannelProgress;
use ferrex_model::MediaID;
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Personal,
    Lineups,
    Archived,
}
impl Filter {
    pub const ALL: [Self; 4] =
        [Self::All, Self::Personal, Self::Lineups, Self::Archived];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Personal => "Personal",
            Self::Lineups => "Lineups",
            Self::Archived => "Archived",
        }
    }
    pub fn includes(self, row: &ChannelRow) -> bool {
        if row.archived {
            return self == Self::Archived;
        }
        match self {
            Self::All => true,
            Self::Personal => row.personal,
            Self::Lineups => !row.personal,
            Self::Archived => false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub access: Option<wire::ChannelAccess>,
    /// Consumed once by the matching artwork session on the guide route.
    pub artwork: Option<ferrex_core::api::types::artwork::ArtworkPresentation>,
    pub revision: u64,
    pub count: usize,
    pub collection_unavailable: bool,
    pub selected: bool,
    pub title: Option<String>,
    /// The programme disclosed for this viewer, if there is one.
    pub current_media: Option<MediaID>,
    pub position: u64,
    pub duration: Option<u64>,
    pub note: Option<&'static str>,
}

pub type GuideFacts = HashMap<Uuid, Facts>;

impl Facts {
    pub fn new(revision: u64, count: usize) -> Self {
        Self {
            revision,
            count,
            ..Default::default()
        }
    }
    pub(super) fn from_directory(
        entry: &wire::ChannelDirectoryEntryV1,
    ) -> Self {
        use wire::ChannelDirectoryStateV1::*;
        let mut facts = Self::new(entry.revision, entry.count);
        facts.selected = entry.selected;
        facts.artwork = entry.artwork.clone();
        facts.access = entry.access.clone();
        facts.note = match &entry.state {
            Waiting => Some("Waiting for new episodes"),
            Exhausted => Some("Lineup finished"),
            NeedsAttention => Some("Needs attention"),
            CollectionUnavailable => {
                facts.collection_unavailable = true;
                Some("Collection unavailable")
            }
            Ready | Current { .. } if entry.selected => Some("Selected"),
            _ => None,
        };
        if let Current {
            media_id,
            title,
            position_ms,
            duration_ms,
        } = &entry.state
        {
            facts.title = Some(title.clone());
            facts.current_media = Some(*media_id);
            facts.position = *position_ms;
            facts.duration = *duration_ms;
        }
        facts
    }

    pub fn from_lineup(d: &wire::ChannelDefinition) -> Self {
        let mut facts = Self::new(d.revision, d.preview.entries.len());
        facts.collection_unavailable = d.collection_source_state
            == Some(wire::CollectionSourceState::Unavailable);
        if facts.collection_unavailable {
            facts.note = Some("Collection unavailable");
        }
        facts
    }
    pub fn finite(&mut self, session: &wire::ChannelSession, selected: bool) {
        use wire::ChannelSessionStatus::*;
        self.selected = selected;
        self.title = None;
        self.current_media = None;
        self.position = 0;
        self.duration = None;
        if self.collection_unavailable {
            return;
        }
        self.note = match session.status {
            Exhausted => Some("Lineup finished"),
            NeedsAttention => Some("Needs attention"),
            _ if selected => Some("Selected"),
            _ => None,
        };
        if matches!(session.status, Playing | Paused)
            && let Some(item) = session.lineup.entries.get(session.cursor)
        {
            self.title = Some(item.title.clone());
            self.current_media = Some(item.media_id);
            self.position = session.position_ms;
            self.duration = session.duration_ms.or(item.duration_ms);
        }
    }

    pub fn personal(
        &mut self,
        session: &wire::PersonalChannelSessionV2,
        selected: bool,
    ) {
        use wire::PersonalSessionStatus::*;
        self.selected = selected;
        self.title = None;
        self.current_media = None;
        self.position = 0;
        self.duration = None;
        self.note = match session.status {
            Waiting => Some("Waiting for new episodes"),
            NeedsAttention => Some("Needs attention"),
            _ if selected => Some("Selected"),
            _ => None,
        };
        if matches!(session.status, Playing | Paused)
            && let Some(item) = session
                .current_turn
                .as_ref()
                .and_then(|t| t.items.get(usize::from(session.item_index)))
        {
            if session.item_withdrawn(item.occurrence_id) {
                self.note = Some("Needs attention");
                return;
            }
            if item.title.trim().is_empty() {
                return;
            }
            self.title = Some(item.title.clone());
            self.current_media = Some(item.media_id);
            self.position = session.position_ms;
            self.duration = session.duration_ms.or(item.duration_ms);
        }
    }
}

/// Share one qualified lookup between the guide and its search index.
/// Only the current, admitted episode can contribute its parent name.
pub(crate) fn add_series_titles(
    rows: &[ChannelRow],
    facts: &mut GuideFacts,
    mut lookup: impl FnMut(MediaID) -> Option<String>,
) {
    for row in rows.iter().filter(|row| !row.archived) {
        if let Some(fact) = facts.get_mut(&row.id)
            && let Some(episode @ MediaID::Episode(_)) = fact.current_media
            && let Some(title) = fact.title.as_mut()
            && let Some(show) = lookup(episode)
            && !show.is_empty()
            && !title.eq_ignore_ascii_case(&show)
            && !title
                .to_lowercase()
                .starts_with(&format!("{} · ", show.to_lowercase()))
        {
            *title = format!("{show} · {title}");
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub id: Uuid,
    pub revision: u64,
    pub archived: bool,
    pub personal: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Guide {
    pub filter: Filter,
    pub query: String,
    pub finding: Option<(Uuid, String)>,
    pub follow_choice: Option<(Uuid, super::standard::SeriesChoice)>,
    pub creating: bool,
    pub generation: Uuid,
    pub facts: GuideFacts,
    pub confirm: Option<Archive>,
    pub sending: Option<(Uuid, Archive)>,
    pub feedback: Option<String>,
}

impl Guide {
    pub fn rows<'a>(&self, rows: &'a [ChannelRow]) -> Vec<&'a ChannelRow> {
        self.matching(rows, &self.query)
    }
    pub fn matching<'a>(
        &self,
        rows: &'a [ChannelRow],
        phrase: &str,
    ) -> Vec<&'a ChannelRow> {
        let query = phrase.trim().to_lowercase();
        let mut result = rows
            .iter()
            .filter(|row| {
                self.filter.includes(row)
                    && (query.is_empty()
                        || row.title.to_lowercase().contains(&query)
                        || !row.archived
                            && self
                                .facts
                                .get(&row.id)
                                .and_then(|it| it.title.as_ref())
                                .is_some_and(|name| {
                                    name.to_lowercase().contains(&query)
                                }))
            })
            .collect::<Vec<_>>();
        result.sort_by_key(|row| {
            !self.facts.get(&row.id).is_some_and(|f| f.selected)
        });
        result
    }

    pub fn progress(&self, id: Uuid) -> Option<ChannelProgress> {
        self.facts.get(&id)?.access.as_ref()?.channel_progress
    }

    pub fn playback_description(&self, id: Uuid) -> Option<&'static str> {
        let access = self.facts.get(&id)?.access.as_ref()?;
        let progress = access.channel_progress?;
        Some(
            if access.visibility
                == ferrex_core::api::types::sharing::SharingVisibility::Private
            {
                "Play joins your other screens at the same scene. Control playback from any screen. Use Devices to add, move or remove a screen."
            } else {
                crate::domains::ui::channels::tuning::description(progress)
            },
        )
    }

    pub fn shared(&self, id: Uuid) -> bool {
        self.progress(id) == Some(ChannelProgress::Shared)
    }

    /// Group progress comes from the guide. Keep the viewer's own turn
    /// available for switching back to individual progress.
    pub fn shared_bookmark(&self, id: Uuid) -> Option<String> {
        if !self.shared(id) {
            return None;
        }
        let facts = self.facts.get(&id)?;
        Some(match facts.title.as_deref() {
            Some(title) if facts.position >= 1000 => {
                format!("{title}  ·  {}", super::guide_clock(facts.position))
            }
            Some(title) => title.to_owned(),
            None => facts.note.unwrap_or("Ready to play").to_owned(),
        })
    }

    pub fn can_edit(&self, id: Uuid) -> bool {
        self.facts
            .get(&id)
            .and_then(|f| f.access.as_ref())
            .is_none_or(|a| a.is_owner)
    }

    pub fn offer(&self, row: &ChannelRow) -> Option<Archive> {
        if !self.can_edit(row.id) {
            return None;
        }
        let facts = self.facts.get(&row.id)?;
        (!facts.selected && self.sending.is_none()).then_some(Archive {
            id: row.id,
            revision: facts.revision,
            personal: row.personal,
            archived: !row.archived,
        })
    }
}

#[derive(Debug, Clone)]
pub enum Action {
    Search(String),
    Find,
    FindSeries,
    ReviewFollow(super::standard::SeriesChoice),
    ConfirmFollow(Uuid),
    Key(Uuid, TenFootKeyboardKey),
    Show(Filter),
    Create,
    Ask(Archive),
    Cancel,
    Apply(Archive),
    Answer {
        authority: Authority,
        operation: Uuid,
        success: bool,
    },
    NewLineup,
    CollectionLineup,
    ContinueLineup,
    CheckLineupSave(Uuid),
    ContinueDraft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineupStart {
    New,
    Collection,
    Resume,
    CheckSave(Uuid),
}

fn valid(state: &PersonalState, change: Archive) -> bool {
    state.visible
        && !state.reads.in_flight(&ReadTarget::Directory)
        && state.playback_pending.is_none()
        && state
            .draft
            .as_ref()
            .and_then(|d| d.editing)
            .is_none_or(|(id, _)| id != change.id)
        && state
            .channels
            .iter()
            .find(|r| r.id == change.id)
            .and_then(|r| state.guide.offer(r))
            == Some(change)
}

/// A finite lineup can also have unsaved work in its own editor. Recheck
/// at dispatch time as well as when the guide is drawn.
pub(crate) fn can_archive(
    state: &PersonalState,
    root: &crate::state::State,
    change: Archive,
) -> bool {
    if !valid(state, change) || state.authority.is_none() {
        return false;
    }
    let finite = &root.domains.ui.state.channels;
    change.personal
        || (!finite.busy
            && finite.save_attempt.is_none()
            && finite
                .draft
                .as_ref()
                .and_then(|d| d.editing)
                .is_none_or(|(id, _)| id != change.id)
            && (finite.selected != Some(change.id)
                || finite.upcoming.is_none()))
}

pub fn update(state: &mut PersonalState, action: Action) -> Vec<Effect> {
    if let Action::Answer {
        authority,
        operation,
        success,
    } = action
    {
        if state.authority.as_ref() != Some(&authority) {
            return vec![];
        }
        let Some((_, change)) =
            state.guide.sending.filter(|(id, _)| *id == operation)
        else {
            return vec![];
        };
        state.guide.sending = None;
        // Archive has no replay key. Drop the old control until a fresh
        // directory read has established the authoritative revision.
        state.guide.generation = Uuid::new_v4();
        state.guide.facts.remove(&change.id);
        state.following.invalidate();
        state.boards.remove(&change.id);
        if !success {
            state.error = Some("The change couldn’t be confirmed. Check the refreshed guide before trying again.".into());
        } else if change.archived {
            state.guide.feedback = Some(
                "Channel archived. Find it in Archived to restore it.".into(),
            );
        } else {
            state.guide.filter = Filter::All;
            state.guide.query.clear();
            state.guide.feedback = Some("Channel restored.".into());
        }
        return state.request(ReadTarget::Directory, ReadRequest::Directory);
    }
    if matches!(action, Action::ContinueDraft)
        && state.visible
        && matches!(
            state.presentation.route,
            Route::Directory | Route::Board(_)
        )
    {
        let Some(id) = state.draft.as_ref().map(|d| d.id) else {
            return vec![];
        };
        if super::standard::following_entry(state) {
            state.presentation.picker_tab = PickerTab::Series;
            let mut effects = state.navigate(
                Route::Picker(id),
                FocusKey::PickerTab(PickerTab::Series),
                true,
            );
            effects.extend(state.picker(false));
            effects.extend(state.refresh_following());
            return effects;
        }
        let mut effects =
            state.navigate(Route::Sources(id), FocusKey::Name(id), true);
        effects.extend(state.preview());
        return effects;
    }
    let series = super::standard::following_picker(state);
    if series {
        if !state.visible {
            return vec![];
        }
        match &action {
            Action::ReviewFollow(shown)
                if state.guide.follow_choice.is_none()
                    && state.guide.finding.is_none()
                    && shown.row(state).is_some()
                    && shown.channel.is_none() =>
            {
                state.guide.follow_choice =
                    Some((Uuid::new_v4(), shown.clone()));
                return vec![];
            }
            Action::ConfirmFollow(token) => {
                if state
                    .guide
                    .follow_choice
                    .as_ref()
                    .is_some_and(|(id, _)| id == token)
                    && let Some((_, shown)) = state.guide.follow_choice.take()
                {
                    return super::update(
                        state,
                        Message::ChooseFollowing(shown),
                    );
                }
                return vec![];
            }
            Action::Cancel => {
                state.guide.follow_choice = None;
                state.guide.finding = None;
                return vec![];
            }
            Action::Find | Action::Key(_, _)
                if state.guide.follow_choice.is_none() => {}
            _ => return vec![],
        }
    } else if !matches!(state.presentation.route, Route::Directory) {
        return vec![];
    }
    match action {
        Action::FindSeries if state.visible => {
            return super::standard::find_series(state);
        }
        Action::Search(s) => {
            state.guide.finding = None;
            state.guide.query = s;
        }
        Action::Find if state.visible => {
            let query = if series {
                &state.presentation.series_query
            } else {
                &state.guide.query
            };
            state.guide.finding = Some((Uuid::new_v4(), query.clone()));
        }
        Action::Key(visit, key) => {
            let Some((owner, query)) = &mut state.guide.finding else {
                return vec![];
            };
            if !state.visible || visit != *owner {
                return vec![];
            }
            match TenFootKeyboardState::action_for_key(key) {
                TenFootKeyboardAction::Edit(edit) => match edit {
                    QueryEdit::Insert(text) => query.push_str(&text),
                    QueryEdit::Backspace => {
                        query.pop();
                    }
                    QueryEdit::Clear => query.clear(),
                },
                TenFootKeyboardAction::ExecuteSearch => {
                    let query = query.trim().to_owned();
                    state.guide.finding = None;
                    if series {
                        return super::update(
                            state,
                            Message::PickerQuery(query),
                        );
                    }
                    state.guide.query = query;
                }
                TenFootKeyboardAction::CloseKeyboard => {
                    state.guide.finding = None
                }
            }
        }
        Action::Cancel => state.guide.finding = None,
        Action::Show(filter) => state.guide.filter = filter,
        Action::Create => state.guide.creating = !state.guide.creating,
        Action::Ask(change) if valid(state, change) => {
            state.guide.confirm = Some(change);
            state.guide.feedback = None;
            return vec![];
        }
        Action::Apply(change)
            if state.guide.confirm == Some(change) && valid(state, change) =>
        {
            let Some(authority) = state.authority.clone() else {
                return vec![];
            };
            let operation = Uuid::new_v4();
            state.guide.sending = Some((operation, change));
            state.guide.confirm = None;
            return vec![Effect::Archive {
                authority,
                operation,
                change,
            }];
        }
        Action::NewLineup => return vec![Effect::Lineup(LineupStart::New)],
        Action::CollectionLineup
            if state.visible && state.collection_lineups =>
        {
            return vec![Effect::Lineup(LineupStart::Collection)];
        }
        Action::CheckLineupSave(id) => {
            return vec![Effect::Lineup(LineupStart::CheckSave(id))];
        }
        Action::ContinueLineup => {
            return vec![Effect::Lineup(LineupStart::Resume)];
        }
        _ => {}
    }
    state.guide.confirm = None;
    state.guide.feedback = None;
    vec![]
}

pub fn draft_in_use(state: &mut PersonalState) -> bool {
    if state.draft.is_none() {
        return false;
    }
    state.error=Some("Continue or discard the unfinished draft in Channels before editing another channel.".into());
    true
}

pub fn send(action: Action) -> Message {
    Message::Guide(action)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, ready};
    use super::*;

    fn populated() -> (PersonalState, Uuid, Uuid) {
        let mut state = ready();
        let one = Uuid::new_v4();
        let two = Uuid::new_v4();
        state.channels = vec![
            ChannelRow {
                id: one,
                title: "Morning".into(),
                personal: true,
                archived: false,
            },
            ChannelRow {
                id: two,
                title: "Double bill".into(),
                personal: false,
                archived: false,
            },
        ];
        state.guide.facts.insert(one, Facts::new(2, 3));
        state.guide.facts.insert(
            two,
            Facts {
                selected: true,
                title: Some("The last train".into()),
                ..Facts::new(3, 2)
            },
        );
        (state, one, two)
    }
    #[test]
    fn guide_pins_the_selected_channel_without_opening_it_and_scopes_search() {
        let (mut s, one, two) = populated();
        assert_eq!(s.guide.rows(&s.channels)[0].id, two);
        assert!(s.guide.offer(&s.channels[1]).is_none());
        assert!(update(&mut s, Action::Search("  train ".into())).is_empty());
        assert_eq!(s.guide.rows(&s.channels).len(), 1);
        update(&mut s, Action::Show(Filter::Personal));
        assert!(s.guide.rows(&s.channels).is_empty());
        update(&mut s, Action::Search(String::new()));
        assert_eq!(s.guide.rows(&s.channels)[0].id, one);
        s.channels[0].archived = true;
        assert!(s.guide.rows(&s.channels).is_empty());
        update(&mut s, Action::Show(Filter::Archived));
        assert_eq!(s.guide.rows(&s.channels)[0].id, one);
        assert!(!s.guide.offer(&s.channels[0]).unwrap().archived);
        // Archived cards expose only the channel name, not a current programme.
        s.guide.facts.get_mut(&one).unwrap().title = Some("Hidden item".into());
        update(&mut s, Action::Search("hidden".into()));
        assert!(s.guide.rows(&s.channels).is_empty());
        update(&mut s, Action::Search("morning".into()));
        assert_eq!(s.guide.rows(&s.channels)[0].id, one);
    }

    #[test]
    fn episode_search_only_uses_the_parent_of_a_visible_delivery() {
        use crate::domains::ui::channels::desktop_rework_tests as fixtures;
        use ferrex_core::player_prelude::EpisodeID;
        let (mut s, _, two) = populated();
        let mut ticket = fixtures::ticket(two, 1);
        ticket.media_id = MediaID::Episode(EpisodeID(Uuid::new_v4()));
        let mut run = fixtures::session(ticket, 2);
        s.guide.facts.get_mut(&two).unwrap().finite(&run, true);
        add_series_titles(&s.channels, &mut s.guide.facts, |_| {
            Some("Coast Road".to_owned())
        });
        update(&mut s, Action::Search("Coast".into()));
        assert_eq!(s.guide.rows(&s.channels)[0].id, two);
        run.status = wire::ChannelSessionStatus::NeedsAttention;
        s.guide.facts.get_mut(&two).unwrap().finite(&run, true);
        add_series_titles(&s.channels, &mut s.guide.facts, |_| {
            panic!("unavailable episode")
        });
        assert!(s.guide.rows(&s.channels).is_empty());
        assert!(s.guide.facts[&two].duration.is_none());
    }

    #[test]
    fn couch_find_cancels_locally_and_ignores_late_keystrokes() {
        use TenFootKeyboardKey as K;
        let (mut s, one, _) = populated();
        update(&mut s, Action::Search("train".into()));
        update(&mut s, Action::Find);
        let first = s.guide.finding.as_ref().unwrap().0;
        for key in [K::Clear, K::Character('T'), K::Done] {
            assert!(update(&mut s, Action::Key(first, key)).is_empty());
        }
        assert_eq!(s.guide.query, "train");
        assert!(s.guide.finding.is_none());
        update(&mut s, Action::Find);
        let second = s.guide.finding.as_ref().unwrap().0;
        update(&mut s, Action::Key(first, K::Clear));
        assert_eq!(s.guide.finding.as_ref().unwrap().1, "train");
        for key in [
            K::Clear,
            K::Character('X'),
            K::Backspace,
            K::Character('D'),
            K::Character('O'),
            K::Search,
        ] {
            assert!(update(&mut s, Action::Key(second, key)).is_empty());
        }
        assert_eq!(s.guide.query, "do");
        assert!(!s.guide.rows(&s.channels).iter().any(|row| row.id == one));
        assert_eq!(s.guide.rows(&s.channels).len(), 1);
    }

    #[test]
    fn sharing_allows_viewing_but_blocks_stale_edit_and_archive_actions() {
        let (mut s, id, _) = populated();
        let offered = s.guide.offer(&s.channels[0]).unwrap();
        update(&mut s, Action::Ask(offered));
        s.guide.facts.get_mut(&id).unwrap().access =
            Some(wire::ChannelAccess {
                shared_bookmark: None,
                channel_progress: None,
                visibility:
                    ferrex_core::api::types::sharing::SharingVisibility::Shared,
                is_owner: false,
            });
        assert!(s.guide.rows(&s.channels).iter().any(|row| row.id == id));
        assert!(s.guide.offer(&s.channels[0]).is_none());
        assert!(update(&mut s, Action::Apply(offered)).is_empty());
        assert!(super::super::update(&mut s, Message::Edit(id)).is_empty());
        assert!(s.draft.is_none());
    }

    #[test]
    fn archive_requires_the_reviewed_revision_and_a_fresh_read_after_lost_ack()
    {
        let (mut s, one, _) = populated();
        let offered = s.guide.offer(&s.channels[0]).unwrap();
        assert!(update(&mut s, Action::Apply(offered)).is_empty());
        update(&mut s, Action::Ask(offered));
        s.guide.facts.get_mut(&one).unwrap().revision += 1;
        assert!(update(&mut s, Action::Apply(offered)).is_empty());
        let current = s.guide.offer(&s.channels[0]).unwrap();
        update(&mut s, Action::Ask(current));
        let effects = update(&mut s, Action::Apply(current));
        let [
            Effect::Archive {
                authority,
                operation,
                change,
            },
        ] = effects.as_slice()
        else {
            panic!("expected one archive write");
        };
        assert_eq!(*change, current);
        assert!(update(&mut s, Action::Apply(current)).is_empty());
        let answer = Action::Answer {
            authority: authority.clone(),
            operation: *operation,
            success: false,
        };
        let effects = update(&mut s, answer.clone());
        assert!(matches!(
            &effects[..],
            [Effect::Read {
                request: ReadRequest::Directory,
                ..
            }]
        ));
        assert!(s.guide.offer(&s.channels[0]).is_none());
        assert!(update(&mut s, answer).is_empty());
        assert!(s.guide.sending.is_none());
        assert!(!s.channels[0].archived);
    }

    #[test]
    fn a_retired_archive_cannot_remove_another_accounts_board() {
        let (mut s, one, _) = populated();
        let change = s.guide.offer(&s.channels[0]).unwrap();
        let mut old = s.authority.clone().unwrap();
        old.epoch = Uuid::new_v4();
        let operation = Uuid::new_v4();
        s.guide.sending = Some((operation, change));
        s.boards.insert(one, board(one, 2));
        assert!(
            update(
                &mut s,
                Action::Answer {
                    authority: old,
                    operation,
                    success: true
                }
            )
            .is_empty()
        );
        assert!(s.guide.sending.is_some());
        assert!(s.boards.contains_key(&one));
    }

    #[test]
    fn backing_out_keeps_the_exact_draft_and_never_retargets_it_to_another_channel()
     {
        let (mut s, one, _) = populated();
        s.boards.insert(one, board(one, 2));
        super::super::update(&mut s, Message::New);
        super::super::update(&mut s, Message::NameChanged("On Fridays".into()));
        let id = s.draft.as_ref().unwrap().id;
        super::super::update(&mut s, Message::Back);
        assert!(super::super::update(&mut s, Message::New).is_empty());
        assert!(super::super::update(&mut s, Message::Edit(one)).is_empty());
        update(&mut s, Action::ContinueDraft);
        assert_eq!(s.presentation.route, Route::Sources(id));
        assert_eq!(s.draft.as_ref().unwrap().title, "On Fridays");
        assert!(s.draft.as_ref().unwrap().editing.is_none());
    }
}
