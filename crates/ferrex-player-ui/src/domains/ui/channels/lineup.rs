//! Local editor state lives beside the finite draft. Confirmation never
//! changes a channel, starts playback, or submits a save.
use super::*;
use crate::domains::ui::{
    views::components::{
        metadata::{fact, media_icon},
        primitives::couch_helper,
    },
    widgets::keyboard_action::keyboard_action_with_id,
};
use ferrex_player_kit::{Icon, action, dialog, dialog::Dialog, ends};
use iced::widget::column;
pub(super) mod changes;
pub mod collection;
pub mod tv;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Discard,
    ReplaceSource,
}

#[derive(Debug, Clone, Copy)]
pub enum Action {
    AskToReplace,
    Confirm(Uuid, Intent),
    Keep,
    RestoreSource,
    Limit(u16),
}

#[derive(Default, Debug)]
pub(crate) struct Workspace {
    visit: Uuid,
    entry: Option<tv::Entry>,
    pub(super) collections: Option<collection::Picker>,
    picked: Option<collection::Picked>,
    pub(super) suggested_preview: Option<Uuid>,
    pub search: Option<Uuid>,
    pub searched: bool,
    pub pending: Option<(Uuid, Intent)>,
    original: Option<Box<ChannelDraft>>,
    pub(super) review: Option<SavedOrder>,
    pub(super) ending: Option<(Uuid, Delivery)>,
    pub(super) archive: Option<ArchiveChoice>,
}

impl ChannelsState {
    /// Re-evaluating the accepted source is distinct from using Replace
    /// source. Keep the observed definition revision and its requirements
    /// through both preview and initial save.
    pub(super) fn matches_programming(
        &self,
        draft: &ChannelDraft,
        preview: &ChannelPreview,
    ) -> bool {
        if !matches!(
            draft.original_source,
            Some(ChannelSource::Proposal { .. })
        ) {
            return true;
        }
        self.definitions.iter().any(|saved| {
            draft.editing == Some((saved.id, saved.revision))
                && !saved.archived
                && preview.preserves_selection(&saved.preview)
        })
    }
}

impl ChannelsState {
    pub(super) fn reset_picker(&mut self) {
        self.picker_query.clear();
        self.invalidate_results();
    }
    pub(super) fn invalidate_results(&mut self) {
        self.picker_results.clear();
        self.lineup.search = None;
        self.lineup.searched = false;
    }
    pub(super) fn begin_editor(&mut self) {
        self.last_saved_definition = None;
        self.reset_picker();
        self.lineup = Workspace {
            visit: Uuid::new_v4(),
            ..Default::default()
        };
    }

    pub(super) fn finish_search(
        &mut self,
        id: Uuid,
        result: Result<Vec<CollectionPickerItem>, String>,
    ) {
        if self.lineup.search != Some(id)
            || !self.draft.as_ref().is_some_and(|d| d.manual)
        {
            return;
        }
        self.lineup.search = None;
        match result {
            Ok(rows) => {
                self.picker_results = rows;
                self.lineup.searched = true;
            }
            Err(error) => {
                self.error = Some(error);
            }
        }
    }
}

/// Finite previews expire in Unix seconds. A save already sent to the
/// server must still use the same receipt, even past the preview deadline.
pub(super) fn expired(preview: &ChannelPreview) -> bool {
    preview.expires_at <= authoring::personal::now_ms() / 1000
}

/// A single-library manual selection establishes the source of each pick.
/// For a mixed lineup only trust unambiguous records in the current grant.
pub(super) fn saved_pick_libraries(
    state: &State,
) -> std::collections::HashMap<MediaID, LibraryId> {
    let s = &state.domains.ui.state.channels;
    let Some(definition) =
        s.definitions.iter().find(|d| Some(d.id) == s.selected)
    else {
        return Default::default();
    };
    let request = &definition.preview.request;
    let ChannelSource::Manual { media_ids } = &request.source else {
        return Default::default();
    };
    let c = Context::new(state);
    media_ids
        .iter()
        .filter_map(|&id| {
            let library = if request.additional_library_ids.is_empty() {
                request.library_id
            } else {
                c.media_library(id)?
            };
            Some((id, library))
        })
        .collect()
}

pub(super) const LIBRARY_LIMIT: usize = 50;
impl ChannelDraft {
    pub(super) fn libraries(&self) -> impl Iterator<Item = LibraryId> + '_ {
        std::iter::once(self.library_id)
            .chain(self.additional_library_ids.iter().copied())
    }
    pub(super) fn missing_library(&self, id: MediaID) -> Option<LibraryId> {
        if !self.manual {
            return None;
        }
        let library = *self.item_libraries.get(&id)?;
        (!self.libraries().any(|selected| selected == library))
            .then_some(library)
    }

    pub(super) fn toggle_library(&mut self, id: LibraryId) -> bool {
        if self.library_id == id {
            if self.additional_library_ids.is_empty() {
                return false;
            }
            self.library_id = self.additional_library_ids.remove(0);
        } else if let Some(index) = self
            .additional_library_ids
            .iter()
            .position(|row| *row == id)
        {
            self.additional_library_ids.remove(index);
        } else if self.additional_library_ids.len() + 1 < LIBRARY_LIMIT {
            self.additional_library_ids.push(id);
        } else {
            return false;
        }
        true
    }
    /// Only editable predicates which round trip through the complete request
    /// builder can seed these fields. Retain advanced rules and authored
    /// sources verbatim, including their ordering and expansion policy.
    pub(super) fn hydrate_filter(&mut self) {
        let Some(ChannelSource::Filter { rule }) = &self.original_source else {
            return;
        };
        let CollectionRulePredicate::All { clauses } = &rule.predicate else {
            return;
        };
        let mut draft = self.clone();
        draft.original_source = None;
        for clause in clauses {
            match clause {
                CollectionRulePredicate::Field {
                    field: CollectionRuleField::Genre,
                    operator: CollectionRuleOperator::Contains,
                    value: CollectionRuleValue::String(value),
                } => draft.genre = value.clone(),
                CollectionRulePredicate::Field {
                    field: CollectionRuleField::Title,
                    operator: CollectionRuleOperator::Contains,
                    value: CollectionRuleValue::String(value),
                } => draft.filter_title = value.clone(),
                CollectionRulePredicate::Field {
                    field: CollectionRuleField::RuntimeMinutes,
                    operator: CollectionRuleOperator::LessThanOrEqual,
                    value: CollectionRuleValue::Integer(minutes),
                } => draft.max_runtime = minutes.to_string(),
                _ => return,
            }
        }
        if draft
            .request()
            .is_ok_and(|request| Some(request.source) == self.original_source)
        {
            *self = draft;
        }
    }
    pub(super) fn protected_source(&self) -> Option<&'static str> {
        match &self.original_source {
            Some(ChannelSource::Proposal { .. }) => Some("Saved programming"),
            Some(ChannelSource::Collection { .. }) => Some("Saved collection"),
            Some(ChannelSource::Filter { .. }) => Some("Advanced filters"),
            _ => None,
        }
    }
    pub(super) fn accepts(&self, item: &CollectionPickerItem) -> bool {
        self.manual
            && self.protected_source().is_none()
            && matches!(
                item.media_id,
                MediaID::Movie(_) | MediaID::Series(_) | MediaID::Episode(_)
            )
            && item.library_id.is_some_and(|id| {
                id == self.library_id
                    || self.additional_library_ids.contains(&id)
            })
    }
    pub(super) fn hint(&self) -> Option<String> {
        if self.title.trim().is_empty() {
            return Some("Name this channel to continue.".into());
        }
        if self.manual && self.items.is_empty() {
            return Some(
                "Search for a movie, series or episode to add.".into(),
            );
        }
        if self.manual && self.items.len() > CHANNEL_MAX_ENTRIES {
            return Some(format!(
                "Choose at most {CHANNEL_MAX_ENTRIES} titles."
            ));
        }
        if !(1..=CHANNEL_MAX_ENTRIES as u16).contains(&self.policy.max_entries)
        {
            return Some("Choose a valid lineup length.".into());
        }
        self.request().err()
    }
}

pub(super) fn update(s: &mut ChannelsState, action: Action) {
    if matches!(action, Action::Keep) {
        s.lineup.pending = None;
        s.lineup.archive = None;
        return;
    }
    let Some(draft) = &mut s.draft else {
        return;
    };
    match action {
        Action::AskToReplace
            if draft.protected_source().is_some()
                && s.lineup.picked.is_none() =>
        {
            s.lineup.pending =
                Some((s.draft_generation, Intent::ReplaceSource));
            return;
        }
        Action::Confirm(token, intent)
            if s.draft_generation == token
                && s.lineup.pending == Some((token, intent)) =>
        {
            match intent {
                Intent::Discard => {
                    s.draft = None;
                    s.begin_editor();
                }
                Intent::ReplaceSource if draft.protected_source().is_some() => {
                    s.lineup.original = Some(Box::new(draft.clone()));
                    draft.original_source = None;
                    draft.manual = true;
                    draft.items.clear();
                    draft.item_libraries.clear();
                }
                Intent::ReplaceSource => return,
            }
        }
        Action::RestoreSource if s.lineup.picked.is_none() => {
            let Some(original) = s.lineup.original.take() else {
                return;
            };
            let title = std::mem::take(&mut draft.title);
            *draft = *original;
            draft.title = title;
            s.reset_picker();
        }
        Action::Limit(limit)
            if (1..=CHANNEL_MAX_ENTRIES as u16).contains(&limit)
                && (draft.protected_source().is_none()
                    || s.lineup.picked.is_some()) =>
        {
            draft.policy.max_entries = limit;
        }
        _ => return,
    }
    s.lineup.pending = None;
    s.draft_generation = Uuid::new_v4();
    reset_preview(s);
}

/// Bind the guide action to a delivery. Checkpoints can advance the saved
/// position while the question is visible, but a new ticket or lineup
/// requires another choice even if the same movie plays twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delivery {
    epoch: Uuid,
    channel: Uuid,
    session: Uuid,
    lineup: Uuid,
    directive: Uuid,
    last: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuideAdvance {
    Request(Delivery),
    Cancel(Uuid),
    Finish(Uuid),
}

impl ChannelsState {
    pub(super) fn selected_shares_progress(&self) -> bool {
        self.selected
            .is_some_and(|id| self.personal.guide.shared(id))
    }

    pub(super) fn guide_delivery(&self) -> Option<Delivery> {
        let channel = self.selected?;
        let run = selected_session(self)?;
        let ticket = run.ticket.as_ref()?;
        if self.selected_shares_progress()
            || self.mode.mode.active_channel_id != Some(channel)
            || self.device_id.is_nil()
            || self.mode.mode.device_id != Some(self.device_id)
            || ticket.channel_id != channel
            || ticket.session_id != run.id
            || run.status == ChannelSessionStatus::Exhausted
            || run.lineup.entries.get(run.cursor)?.occurrence_id
                != ticket.occurrence_id
            || self.draft.is_some()
            || self.upcoming.is_some()
        {
            return None;
        }
        Some(Delivery {
            epoch: self.epoch,
            channel,
            session: run.id,
            lineup: run.lineup.id,
            directive: ticket.directive_id,
            last: run.cursor + 1 == run.lineup.entries.len(),
        })
    }

    pub(crate) fn ending_lineup(&self) -> Option<Uuid> {
        let (token, delivery) = self.lineup.ending?;
        (self.guide_delivery() == Some(delivery)).then_some(token)
    }

    pub(super) fn choose_advance(&mut self, action: GuideAdvance) -> bool {
        if let GuideAdvance::Cancel(token) = action {
            if self.lineup.ending.is_some_and(|(id, _)| id == token) {
                self.lineup.ending = None;
            }
            return false;
        }
        if !self.available
            || self.busy
            || self.reconcile_pending
            || self.commands.pending.is_some()
            || self.refresh_request.is_some()
            || self.lineup.archive.is_some()
            || self.archive_request.is_some()
        {
            return false;
        }
        match action {
            GuideAdvance::Request(delivery)
                if self.ending_lineup().is_none()
                    && self.guide_delivery() == Some(delivery) =>
            {
                if !delivery.last {
                    return true;
                }
                self.lineup.ending = Some((Uuid::new_v4(), delivery));
            }
            GuideAdvance::Finish(token)
                if self.ending_lineup() == Some(token) =>
            {
                self.lineup.ending = None;
                return true;
            }
            _ => {}
        }
        false
    }
}

pub(super) const ENDING: &str =
    "Skipping ends this lineup without marking the title as watched.";

/// What has to be answered before something ends or is thrown away.
pub(super) struct Question {
    title: String,
    copy: &'static str,
    /// The button that changes nothing.
    keep: (&'static str, ChannelsMessage),
    /// The one that goes ahead, and whether it can do so right now.
    go: Option<(&'static str, ChannelsMessage, bool)>,
    /// Whether going ahead throws something away.
    danger: bool,
}

pub(super) fn question(state: &State) -> Option<Question> {
    let s = &state.domains.ui.state.channels;
    if let Some(token) = s.ending_lineup() {
        let keep = ChannelsMessage::GuideNext(GuideAdvance::Cancel(token));
        let skip = ChannelsMessage::GuideNext(GuideAdvance::Finish(token));
        let can = !s.busy
            && s.commands.pending.is_none()
            && s.refresh_request.is_none();
        return Some(Question {
            title: "Skip the last title?".into(),
            copy: ENDING,
            keep: ("Cancel", keep),
            go: Some(("Skip last title", skip, can)),
            danger: false,
        });
    }
    if let Some(change) = s.lineup.archive {
        return Some(archive_question(s, change));
    }
    let (token, intent) = s.lineup.pending.filter(|(token, _)| {
        *token == s.draft_generation && s.draft.is_some()
    })?;
    let (title, copy, ok) = match intent {
        Intent::Discard => (
            "Discard this draft?",
            "Your saved channels and current viewing position will stay as they are.",
            "Discard draft",
        ),
        Intent::ReplaceSource => (
            "Replace the saved source?",
            "Choose individual titles or create new filters. You can restore the original source in this draft until you save.",
            "Replace source",
        ),
    };
    let keep = ChannelsMessage::Lineup(Action::Keep);
    let apply = ChannelsMessage::Lineup(Action::Confirm(token, intent));
    let busy = s.busy
        || s.commands.pending.is_some()
        || s.archive_request.is_some()
        || s.save_attempt.is_some()
        || s.preview_request.is_some();
    Some(Question {
        title: title.into(),
        copy,
        keep: ("Keep editing", keep),
        go: Some((ok, apply, !busy)),
        danger: intent == Intent::Discard,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ArchiveChoice {
    pub token: Uuid,
    id: Uuid,
    revision: u64,
    archive: bool,
}

impl ChannelsState {
    pub(super) fn can_archive(&self) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        self.personal_finite
            && self.personal.guide.can_edit(id)
            && self.available
            && !self.busy
            && self.commands.pending.is_none()
            && self.preview_request.is_none()
            && self.save_attempt.is_none()
            && self.refresh_request.is_none()
            && self.archive_request.is_none()
            && self.draft.is_none()
            && self.upcoming.is_none()
            && self.reviewing_saved_order().is_none()
            && self.mode.mode.active_channel_id != Some(id)
            && self.definitions.iter().any(|d| d.id == id)
    }

    pub(super) fn offer_archive(&mut self) {
        if !self.can_archive() {
            return;
        }
        if let Some(d) = self
            .definitions
            .iter()
            .find(|d| Some(d.id) == self.selected)
        {
            self.lineup.archive = Some(ArchiveChoice {
                token: Uuid::new_v4(),
                id: d.id,
                revision: d.revision,
                archive: !d.archived,
            });
        }
    }

    fn archive_subject(
        &self,
        choice: ArchiveChoice,
    ) -> Option<&ChannelDefinition> {
        self.definitions.iter().find(|d| {
            Some(d.id) == self.selected
                && d.id == choice.id
                && d.revision == choice.revision
                && d.archived != choice.archive
        })
    }

    pub(super) fn take_archive(
        &mut self,
        token: Uuid,
    ) -> Option<(Uuid, ArchiveChannelRequest)> {
        let choice = self.lineup.archive.filter(|a| a.token == token)?;
        self.lineup.archive = None;
        if !self.can_archive() || self.archive_subject(choice).is_none() {
            self.error = Some(
                "The channel changed. Check it again before continuing.".into(),
            );
            return None;
        }
        Some((
            choice.id,
            ArchiveChannelRequest {
                expected_revision: choice.revision,
                archived: choice.archive,
            },
        ))
    }
}

fn archive_question(s: &ChannelsState, choice: ArchiveChoice) -> Question {
    let subject = s.archive_subject(choice);
    let (title, copy, ok) = match subject {
        Some(d) if choice.archive => (
            format!("Archive “{}”?", d.preview.request.title),
            "This channel will leave the guide. You can restore it later from Archived.",
            "Archive channel",
        ),
        Some(d) => (
            format!("Restore “{}”?", d.preview.request.title),
            "This channel will return to the guide. You can choose when to play it.",
            "Restore channel",
        ),
        None => (
            "Channel changed".into(),
            "Close this message and check the channel again.",
            "",
        ),
    };
    let apply = ChannelsMessage::ConfirmArchive(choice.token);
    Question {
        title,
        copy,
        keep: (
            subject.map_or("Close", |_| "Cancel"),
            ChannelsMessage::Lineup(Action::Keep),
        ),
        go: subject.map(|_| (ok, apply, s.can_archive())),
        danger: false,
    }
}

/// A question in front of its page, for the desktop.
pub(super) fn ask<'a>(
    state: &State,
    question: Question,
) -> Dialog<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let (word, keep) = question.keep;
    let keep = UiMessage::from(keep);
    // One that takes the place of another starts on its own button.
    let first = iced::widget::Id::from(format!("keep:{}", question.title));
    let ask = dialog(kit, question.title, keep.clone())
        .say(question.copy)
        .action(action(kit, word).id(first.clone()).on_press(keep))
        .starts_on(first);
    let Some((word, send, can)) = question.go else {
        return ask;
    };
    let go = action(kit, word).on_press_maybe(can.then(|| send.into()));
    ask.action(if question.danger {
        go.danger()
    } else {
        go.lead()
    })
}

/// A question instead of its page, for television.
fn card(c: Context<'_>, question: Question) -> Element<'_, UiMessage> {
    let (word, keep) = question.keep;
    let mut actions =
        row![control(c, word, keep, true, true)].spacing(c.scale(12.));
    if let Some((word, send, can)) = question.go {
        actions = actions.push(control(c, word, send, can, false));
    }
    let card = container(
        column![
            c.label(question.title, 24.),
            c.muted(question.copy, 16.),
            actions.wrap()
        ]
        .spacing(c.scale(18.)),
    )
    .padding(c.scale(24.))
    .max_width(c.scale(560.))
    .style(move |_| c.palette.panel(c.palette.panel));
    scrollable(container(card).padding(c.scale(20.)).center_x(Length::Fill))
        .id("lineup-question")
        .height(Length::Fill)
        .into()
}

/// Keep the longer names for focus, hints and assistive tools. The TV
/// interface and consequential choices in dialogs retain visible labels.
fn desktop_tool(
    c: Context<'_>,
    title: &str,
    intent: &ChannelsMessage,
) -> Option<ferrex_player_kit::action::Action<'static, UiMessage>> {
    if c.root.interface_mode.is_tenfoot() {
        return None;
    }
    let kit = c.root.domains.ui.state.size_provider.kit();
    let sign = match intent {
        ChannelsMessage::Programme(_) => Icon::Info,
        ChannelsMessage::PersonalDirectory => Icon::ArrowLeft,
        ChannelsMessage::New(_) => Icon::Plus,
        ChannelsMessage::UndoTail => Icon::Undo2,
        ChannelsMessage::Collection(collection::Message::Use(..)) => {
            Icon::ChevronRight
        }
        ChannelsMessage::TailMove(..) => match title {
            "Up" => Icon::ArrowUp,
            "Down" => Icon::ArrowDown,
            "To start" => Icon::ArrowUpToLine,
            "To end" => Icon::ArrowDownToLine,
            _ => return None,
        },
        ChannelsMessage::TailRemove(_) => Icon::X,
        ChannelsMessage::EditTail => Icon::Pencil,
        ChannelsMessage::TailDiscardPrompt(true) => Icon::Trash2,
        ChannelsMessage::ReviewTail | ChannelsMessage::ApplyTail => {
            let button = if matches!(intent, ChannelsMessage::ReviewTail) {
                action(&kit, "Review").icon(Icon::ChevronRight)
            } else {
                action(&kit, "Apply").icon(Icon::Check)
            };
            return Some(
                button
                    .lead()
                    .named(title.to_owned())
                    .explained(title.to_owned()),
            );
        }
        ChannelsMessage::Add(item)
            if c.root.domains.ui.state.channels.draft.as_ref().is_some_and(
                |draft| draft.items.iter().any(|(id, _)| *id == item.media_id),
            ) =>
        {
            Icon::Check
        }
        ChannelsMessage::Add(_) => Icon::Plus,
        ChannelsMessage::Search => Icon::Search,
        _ => tool_sign(intent)?,
    };
    Some(action(&kit, title.to_owned()).only_icon(sign).quiet())
}

/// The sign of a command that helps beside a lineup, or stands in every row of
/// one. It has no ground, and the TV interface shows its word as well.
fn tool_sign(intent: &ChannelsMessage) -> Option<Icon> {
    Some(match intent {
        ChannelsMessage::Refresh => Icon::RefreshCw,
        ChannelsMessage::Collection(collection::Message::Close(_)) => {
            Icon::ArrowLeft
        }
        ChannelsMessage::Collection(collection::Message::Undo(_))
        | ChannelsMessage::Lineup(Action::RestoreSource) => Icon::Undo2,
        ChannelsMessage::Move(_, true) => Icon::ArrowUp,
        ChannelsMessage::Move(_, false) => Icon::ArrowDown,
        ChannelsMessage::Remove(_) => Icon::X,
        _ => return None,
    })
}

/// The ID of a control, and what it sends. A change of the session only counts
/// for the draft that it was made in.
fn addressed(
    c: Context<'_>,
    title: &str,
    intent: ChannelsMessage,
) -> (iced::widget::Id, UiMessage) {
    let key = match &intent {
        ChannelsMessage::LineupEditor(tv::Message::Open(field)) => {
            format!("field:{field:?}")
        }
        ChannelsMessage::RetryRetainedSave(id) => format!("retry:{id}"),
        ChannelsMessage::Collection(collection::Message::Use(_, id)) => {
            format!("collection:{}", id.0)
        }
        ChannelsMessage::Programme(row) => {
            format!("details:{}", row.occurrence)
        }
        ChannelsMessage::Add(item) => format!("add:{:?}", item.media_id),
        ChannelsMessage::Move(index, _) | ChannelsMessage::Remove(index) => {
            format!("{title}:{index}")
        }
        ChannelsMessage::TailMove(index, _)
        | ChannelsMessage::TailRemove(index) => {
            let occurrence = c
                .root
                .domains
                .ui
                .state
                .channels
                .upcoming
                .as_ref()
                .and_then(|draft| draft.order.get(*index));
            format!("{title}:{occurrence:?}")
        }
        ChannelsMessage::Library(id) => format!("library:{id:?}"),
        _ => title.to_owned(),
    };
    let intent = match c.root.domains.ui.state.channels.upcoming.as_ref() {
        Some(draft)
            if matches!(
                intent,
                ChannelsMessage::TailMove(..)
                    | ChannelsMessage::TailRemove(_)
                    | ChannelsMessage::ReviewTail
                    | ChannelsMessage::EditTail
                    | ChannelsMessage::TailDiscardPrompt(_)
                    | ChannelsMessage::UndoTail
                    | ChannelsMessage::DiscardTail
                    | ChannelsMessage::ApplyTail
            ) =>
        {
            draft.bind(intent)
        }
        _ => intent,
    };
    let s = &c.root.domains.ui.state.channels;
    let event: UiMessage = if c.root.interface_mode.is_tenfoot()
        && s.personal_finite
        && s.draft.is_some()
    {
        tv::bind(s, intent).into()
    } else {
        intent.into()
    };
    (iced::widget::Id::from(format!("lineup:{key}")), event)
}

/// A command without a ground that keeps its word on the desktop too.
fn helper<'a>(
    c: Context<'a>,
    sign: Icon,
    title: impl Into<String>,
    intent: ChannelsMessage,
    enabled: bool,
) -> Element<'a, UiMessage> {
    let sizes = &c.root.domains.ui.state.size_provider;
    let title = title.into();
    let (id, event) = addressed(c, &title, intent);
    let press = enabled.then(|| event.clone());
    if c.root.interface_mode.is_tenfoot() {
        let size = if c.tv_editor() { 21.0 } else { 15.0 };
        let control = couch_helper(sizes, sign, title, size)
            .padding([c.scale(9.), c.scale(12.)])
            .on_press_maybe(press);
        return if enabled {
            keyboard_action_with_id(control, event, sizes.scale, id)
        } else {
            control.into()
        };
    }
    action(&sizes.kit(), title)
        .bare()
        .icon(sign)
        .id(id)
        .on_press_maybe(press)
        .into()
}

pub(super) fn control<'a>(
    c: authoring::personal::PresentationContext<'a>,
    title: impl Into<String>,
    intent: ChannelsMessage,
    enabled: bool,
    primary: bool,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::{
        theme, views::components::primitives::ControlRole,
        widgets::keyboard_action::couch_action_with_ring,
    };
    let title = title.into();
    if let Some(tool) = desktop_tool(c, &title, &intent) {
        let (id, event) = addressed(c, &title, intent);
        return tool.id(id).on_press_maybe(enabled.then_some(event)).into();
    }
    if let Some(sign) = tool_sign(&intent) {
        return helper(c, sign, title, intent, enabled);
    }
    let chosen = primary
        && matches!(
            intent,
            ChannelsMessage::Library(_)
                | ChannelsMessage::AllLibraries(_)
                | ChannelsMessage::Manual(_)
        );
    let (style, role) = if chosen {
        (theme::Button::Chosen, ControlRole::Secondary)
    } else if !enabled {
        (theme::Button::Disabled, ControlRole::Secondary)
    } else if primary {
        (theme::Button::Primary, ControlRole::Primary)
    } else {
        (theme::Button::Secondary, ControlRole::Secondary)
    };
    let style = style.style();
    let (id, event) = addressed(c, &title, intent);
    let b = button(
        text(title)
            .size(
                c.root
                    .domains
                    .ui
                    .state
                    .size_provider
                    .scale_font(if c.tv_editor() { 21. } else { 15. }),
            )
            .font(role.font()),
    )
    .padding([c.scale(9.), c.scale(14.)])
    .on_press_maybe(enabled.then(|| event.clone()))
    .style(move |theme, status| {
        // What is chosen says so, also when it cannot be pressed.
        style(
            theme,
            if chosen && !enabled {
                button::Status::Active
            } else {
                status
            },
        )
    });
    if !enabled {
        b.into()
    } else if c.tv_editor() && chosen {
        // It has a line in the accent already.
        couch_action_with_ring(b, event, c.scale(1.), id, c.palette.ink)
    } else if c.tv_editor() && primary {
        // The accent does not stand out from copper.
        couch_action_with_ring(b, event, c.scale(1.), id, c.palette.background)
    } else {
        keyboard_action_with_id(b, event, c.scale(1.), id)
    }
}

use authoring::personal::PresentationContext as Context;
use iced::Alignment;

fn panel<'a>(
    c: Context<'a>,
    body: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    container(body)
        .padding(c.scale(if c.short() { 12. } else { 16. }))
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: iced::Border {
                color: c.palette.line,
                width: 1.,
                ..Default::default()
            },
            ..c.palette.panel(c.palette.panel)
        })
        .into()
}

fn kind(id: MediaID) -> &'static str {
    match id {
        MediaID::Movie(_) => "Movie",
        MediaID::Series(_) => "Series · Unwatched episodes",
        MediaID::Episode(_) => "Episode",
        _ => "Title",
    }
}

pub(super) fn editor<'a>(
    state: &'a State,
    bounds: iced::Size,
    d: &'a ChannelDraft,
    enabled: bool,
) -> Element<'a, UiMessage> {
    let c = Context::new(state).measured(bounds);
    let s = &state.domains.ui.state.channels;
    let limit = d.policy.max_entries;
    let name = tv::input(
        c,
        tv::Field::Name,
        enabled,
        text_input("Channel name", &d.title)
            .style(crate::domains::ui::theme::TextInput::style())
            .padding(c.scale(10.))
            .on_input_maybe(
                enabled.then_some(|v| ChannelsMessage::Title(v).into()),
            ),
    );
    let mut body = column![
        row![
            c.label(
                if d.editing.is_some() {
                    "Edit saved lineup"
                } else {
                    "Build a lineup"
                },
                25.
            )
            .width(Length::Fill),
            control(
                c,
                "Reload channels",
                ChannelsMessage::Refresh,
                !s.busy,
                false
            )
        ]
        .spacing(c.scale(10.))
        .align_y(Alignment::Center),
        c.muted("Channel name", 15.),
        name
    ]
    .spacing(c.scale(12.))
    .width(Length::Fill);
    let limits = row![
        c.label("Lineup limit", 16.),
        if enabled && !c.tv_editor() && bounds.width > c.scale(500.) {
            Element::from(
                iced::widget::slider(
                    1..=CHANNEL_MAX_ENTRIES as u16,
                    limit,
                    |next| {
                        UiMessage::from(ChannelsMessage::Lineup(Action::Limit(
                            next,
                        )))
                    },
                )
                .style(crate::domains::ui::theme::Slider::style())
                .width(c.scale(160.)),
            )
        } else {
            Element::from(iced::widget::Space::new())
        },
        control(
            c,
            "−",
            ChannelsMessage::Lineup(Action::Limit(limit.saturating_sub(1))),
            enabled && limit > 1,
            false
        ),
        c.label(
            format!("{limit} {}", if limit == 1 { "title" } else { "titles" }),
            16.
        ),
        control(
            c,
            "+",
            ChannelsMessage::Lineup(Action::Limit(limit.saturating_add(1))),
            enabled && limit < CHANNEL_MAX_ENTRIES as u16,
            false
        ),
    ]
    .align_y(Alignment::Center)
    .spacing(c.scale(10.))
    .wrap();
    if let Some(picked) = &s.lineup.picked {
        let undo = control(
            c,
            "Undo collection choice",
            ChannelsMessage::Collection(collection::Message::Undo(
                s.draft_generation,
            )),
            enabled,
            false,
        );
        let name = column![
            c.label("From collection", 16.).color(c.palette.accent),
            c.label(&picked.title, 20.),
        ]
        .spacing(c.scale(6.));
        let details = c.muted(
            "The saved lineup keeps this order even if the collection changes.",
            15.,
        );
        let selected = if c.tv_editor() {
            column![name, details, limits, undo]
        } else {
            column![ends(name, undo).gap(c.scale(10.)).wraps(), details, limits]
        }
        .spacing(c.scale(10.));
        return body.push(panel(c, selected)).into();
    }
    if let Some(label) = d.protected_source() {
        let copy=column![
            c.label(label,19.),
            c.muted(if matches!(d.original_source,Some(ChannelSource::Proposal{..})) {
                "You can rename this lineup. Review runs the saved selection again. Required titles stay in the lineup unless you replace its source."
            } else {
                "Review runs the saved selection again. To choose different titles or rules, replace the source."
            },15.),
            control(c,"Replace source",ChannelsMessage::Lineup(Action::AskToReplace),enabled,false)
        ].spacing(c.scale(12.));
        return body.push(panel(c, copy)).into();
    }
    if s.lineup.original.is_some() {
        body = body.push(control(
            c,
            "Restore original source",
            ChannelsMessage::Lineup(Action::RestoreSource),
            enabled,
            false,
        ));
    }
    let mut libraries = row![].spacing(c.scale(8.));
    let mut ids = Vec::new();
    for library in state
        .domains
        .library
        .state
        .libraries
        .iter()
        .filter(|l| l.enabled)
    {
        let selected = d.libraries().any(|id| id == library.id);
        let available = if selected {
            !d.additional_library_ids.is_empty()
        } else {
            d.additional_library_ids.len() + 1 < LIBRARY_LIMIT
        };
        ids.push(library.id);
        let label = if !selected
            && d.items
                .iter()
                .any(|(id, _)| d.missing_library(*id) == Some(library.id))
        {
            format!("{} · Needed", library.name)
        } else {
            library.name.clone()
        };
        libraries = libraries.push(control(
            c,
            label,
            ChannelsMessage::Library(library.id),
            enabled && available,
            selected,
        ));
    }
    if (2..=LIBRARY_LIMIT).contains(&ids.len()) {
        let all = d.additional_library_ids.len() + 1 == ids.len()
            && d.libraries().all(|id| ids.contains(&id));
        libraries = libraries.push(control(
            c,
            "All libraries",
            ChannelsMessage::AllLibraries(ids),
            enabled && !all,
            all,
        ));
    }
    let mut options = row![
        control(
            c,
            "Choose titles",
            ChannelsMessage::Manual(true),
            enabled,
            d.manual
        ),
        control(
            c,
            "Use filters",
            ChannelsMessage::Manual(false),
            enabled,
            !d.manual
        ),
    ]
    .spacing(c.scale(8.));
    if s.collection_supported {
        options = options.push(control(
            c,
            "From collection",
            ChannelsMessage::Collection(collection::Message::Begin(
                s.draft_generation,
            )),
            enabled,
            false,
        ));
    }
    let options = options.wrap();

    let setup = column![
        row![options, limits]
            .spacing(c.scale(20.))
            .align_y(Alignment::Center)
            .wrap(),
        c.muted(
            format!(
                "Include titles from  ·  {} selected",
                d.additional_library_ids.len() + 1
            ),
            14.
        ),
        libraries.wrap()
    ]
    .spacing(c.scale(10.));
    body = body.push(panel(c, setup));
    if d.manual {
        let search = results(c, d, enabled);
        let picks = selected(c, d, enabled);
        if bounds.width >= c.scale(1090.) {
            body = body.push(
                row![search, picks]
                    .spacing(c.scale(14.))
                    .width(Length::Fill),
            );
        } else {
            body = body.push(search).push(picks);
        }
    } else {
        let filters=column![
            c.label("Match all filters",18.),
            c.explanation("Leave a field blank to include anything. The server orders the results and expands available unwatched episodes, excluding specials.",15.),
            c.label("Title contains",14.),
            tv::input(c,tv::Field::Title,enabled,text_input("Any title",&d.filter_title).style(crate::domains::ui::theme::TextInput::style()).padding(c.scale(9.)).on_input_maybe(enabled.then_some(|v|ChannelsMessage::FilterTitle(v).into()))),
            c.label("Genre",14.),
            tv::input(c,tv::Field::Genre,enabled,text_input("Any genre",&d.genre).style(crate::domains::ui::theme::TextInput::style()).padding(c.scale(9.)).on_input_maybe(enabled.then_some(|v|ChannelsMessage::Genre(v).into()))),
            c.label("Maximum runtime in minutes",14.),
            tv::input(c,tv::Field::Runtime,enabled,text_input("Any duration",&d.max_runtime).style(crate::domains::ui::theme::TextInput::style()).padding(c.scale(9.)).on_input_maybe(enabled.then_some(|v|ChannelsMessage::Runtime(v).into()))),
        ].spacing(c.scale(9.));
        body = body.push(panel(c, filters));
    }
    body.into()
}

fn results<'a>(
    c: Context<'a>,
    draft: &'a ChannelDraft,
    enabled: bool,
) -> Element<'a, UiMessage> {
    let s = &c.root.domains.ui.state.channels;
    let searching = s.lineup.search.is_some();
    let allowed = enabled && !searching && !s.picker_query.trim().is_empty();
    let search = tv::input(
        c,
        tv::Field::Search,
        enabled,
        text_input("Movie, series or episode", &s.picker_query)
            .style(crate::domains::ui::theme::TextInput::style())
            .padding(c.scale(10.))
            .on_input_maybe(
                enabled.then_some(|v| ChannelsMessage::SearchText(v).into()),
            )
            .on_submit_maybe(allowed.then(|| ChannelsMessage::Search.into())),
    );
    let mut content = column![
        c.label("Find titles", 18.),
        if c.tv_editor() {
            search
        } else {
            row![
                search,
                control(c, "Search", ChannelsMessage::Search, allowed, false)
            ]
            .spacing(c.scale(10.))
            .align_y(Alignment::Center)
            .into()
        },
    ]
    .spacing(c.scale(10.))
    .width(Length::Fill);
    let mut matches = 0;
    for item in s.picker_results.iter().filter(|i| draft.accepts(i)) {
        matches += 1;
        let added = draft.items.iter().any(|pair| pair.0 == item.media_id);
        let mut label = column![c.label(&item.title, 16.)]
            .spacing(c.scale(4.))
            .width(Length::Fill);
        label = label.push(c.muted(
            item.subtitle.as_deref().unwrap_or(kind(item.media_id)),
            14.,
        ));
        let add = control(
            c,
            if added { "Added" } else { "Add" },
            ChannelsMessage::Add(item.clone()),
            enabled && !added && draft.items.len() < CHANNEL_MAX_ENTRIES,
            false,
        );
        let mut result =
            row![].align_y(Alignment::Center).spacing(c.scale(10.));
        if c.bounds.width >= c.scale(620.) {
            result = result.push(
                c.artwork(
                    item.media_id,
                    format!("lineup-picker:{:?}", item.media_id),
                    40.,
                )
                .map(|_| {
                    ChannelsMessage::Personal(
                        authoring::personal::Message::Noop,
                    )
                    .into()
                }),
            );
        }
        content = content.push(result.push(label).push(add));
    }
    if searching {
        content = content.push(c.muted("Searching…", 15.));
    } else if matches == 0 && s.lineup.searched {
        content=content.push(c.muted("No matches in the selected libraries. Try another title or change the library.",15.));
    } else if draft.items.len() >= CHANNEL_MAX_ENTRIES {
        content = content
            .push(c.muted("Remove a title to make room for another.", 15.));
    }
    panel(c, content)
}

fn selected<'a>(
    c: Context<'a>,
    draft: &'a ChannelDraft,
    enabled: bool,
) -> Element<'a, UiMessage> {
    let mut content=column![
        c.label(format!("Play order  ·  {} of {CHANNEL_MAX_ENTRIES}",draft.items.len()),18.),
        c.explanation(if draft.items.len() > usize::from(draft.policy.max_entries) {
            "Some picks won’t fit. Raise the lineup limit or check which ones fit in the preview."
        } else {
            "A series adds unwatched episodes. Pick an individual episode to rewatch it."
        },14.)
    ].spacing(c.scale(12.)).width(Length::Fill);
    for (index, (id, title)) in draft.items.iter().enumerate() {
        let mut tools = row![].spacing(c.scale(4.));
        if draft.items.len() > 1 || c.tv_editor() {
            tools = tools
                .push(control(
                    c,
                    "Up",
                    ChannelsMessage::Move(index, true),
                    enabled && index > 0,
                    false,
                ))
                .push(control(
                    c,
                    "Down",
                    ChannelsMessage::Move(index, false),
                    enabled && index + 1 < draft.items.len(),
                    false,
                ));
        }
        let tools = tools.push(control(
            c,
            "Remove",
            ChannelsMessage::Remove(index),
            enabled,
            false,
        ));
        let mut detail = vec![fact(
            media_icon(*id),
            format!("{:02}   ·   {}", index + 1, kind(*id)),
        )];
        if let Some(library) = draft.missing_library(*id) {
            let name = c
                .root
                .domains
                .library
                .state
                .libraries
                .iter()
                .find(|l| l.enabled && l.id == library)
                .map(|l| l.name.as_str())
                .unwrap_or("this title’s library");
            detail.push(fact(
                Icon::Library,
                format!("Select {name} to include this title"),
            ));
        }
        let group = column![
            c.facts(detail, 14.),
            c.label(
                if matches!(id, MediaID::Series(_)) {
                    c.selected_series_title(*id)
                        .unwrap_or_else(|| title.clone())
                } else {
                    title.clone()
                },
                17.
            )
        ]
        .spacing(c.scale(6.))
        .width(Length::Fill);
        content = if c.tv_editor() {
            content.push(group.push(tools.wrap()))
        } else {
            content.push(
                ends(group, tools)
                    .keep(c.scale(180.))
                    .gap(c.scale(10.))
                    .wraps(),
            )
        };
    }
    if draft.items.is_empty() {
        content =
            content.push(c.muted("Add a title from the search results.", 15.));
    }
    panel(c, content)
}

/// Keep the current programme above the fold even near the end of a long
/// session. Positions in the editor and in this list are the original
/// ordinals. Viewing earlier titles does not rotate the committed lineup.
pub(super) fn display_order(
    session: Option<&ChannelSession>,
    len: usize,
) -> Vec<(usize, Option<&'static str>)> {
    let finished =
        session.is_some_and(|s| s.status == ChannelSessionStatus::Exhausted);
    let cursor = if finished {
        0
    } else {
        session.map_or(0, |s| s.cursor.min(len.saturating_sub(1)))
    };
    (cursor..len)
        .chain(0..cursor)
        .map(|index| {
            let heading = if index == cursor {
                Some(if finished {
                    "Finished lineup"
                } else if session.is_some_and(|s| s.has_started) {
                    "Current programme"
                } else {
                    "First up"
                })
            } else if index == 0 {
                Some("Earlier in this lineup")
            } else if index == cursor + 1 && !finished {
                Some("Up next")
            } else {
                None
            };
            (index, heading)
        })
        .collect()
}

/// Starting a new revision replaces the retained cursor. Keep the exact
/// channel, session and selection which were shown at confirmation time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedOrder {
    epoch: Uuid,
    device: Uuid,
    channel: Uuid,
    preview: Uuid,
    definition: u64,
    session: Uuid,
    lineup: Uuid,
    revision: u64,
    mode: u64,
    generation: u64,
}

#[derive(Debug, Clone, Copy)]
pub enum OrderAction {
    Review(SavedOrder),
    Cancel(SavedOrder),
    Start(SavedOrder),
}

impl ChannelsState {
    pub(crate) fn reviewing_saved_order(&self) -> Option<SavedOrder> {
        self.lineup
            .review
            .filter(|order| self.saved_order() == Some(*order))
    }

    pub(crate) fn saved_order(&self) -> Option<SavedOrder> {
        let channel = self.selected?;
        let session = selected_session(self)?;
        let d = self.definitions.iter().find(|d| d.id == channel)?;
        if self.selected_shares_progress()
            || !self.available
            || self.device_id.is_nil()
            || self.draft.is_some()
            || self.upcoming.is_some()
            || self.busy
            || self.reconcile_pending
            || self.commands.pending.is_some()
            || self.refresh_request.is_some()
            || self.archive_request.is_some()
            || self.preview_request.is_some()
            || self.save_attempt.is_some()
            || d.archived
            || d.preview.entries.is_empty()
            || session.lineup.definition_revision >= d.revision
            || d.collection_source_state
                == Some(CollectionSourceState::Unavailable)
            || session.ticket.is_some()
            || !authoring::can_install_definition(self, d)
        {
            return None;
        }
        Some(SavedOrder {
            epoch: self.epoch,
            device: self.device_id,
            channel,
            preview: d.preview.preview_id,
            definition: d.revision,
            session: session.id,
            lineup: session.lineup.id,
            revision: session.revision,
            mode: self.mode.mode.revision,
            generation: self.mode.mode.generation,
        })
    }

    pub(crate) fn displayed_session(&self) -> Option<&ChannelSession> {
        if self.selected_shares_progress()
            || self.reviewing_saved_order().is_some()
        {
            None
        } else {
            selected_session(self)
        }
    }

    pub(crate) fn review_explanation(&self) -> &'static str {
        if selected_session(self).is_some_and(|run| {
            run.has_started && run.status == ChannelSessionStatus::Paused
        }) {
            "Starting this order replaces your current lineup and saved place. Cancel to keep watching the current one."
        } else {
            "Start with the first title in this saved order."
        }
    }

    pub(super) fn choose_order(
        &mut self,
        action: OrderAction,
    ) -> Option<ChannelCommand> {
        match action {
            OrderAction::Review(order) if self.saved_order() == Some(order) => {
                self.lineup.review = Some(order);
                self.error = None;
            }
            OrderAction::Cancel(order) if self.lineup.review == Some(order) => {
                self.lineup.review = None
            }
            OrderAction::Start(order)
                if self.reviewing_saved_order() == Some(order) =>
            {
                self.lineup.review = None;
                return Some(ChannelCommand::Start {
                    channel_id: order.channel,
                });
            }
            _ => {}
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Programme {
    epoch: Uuid,
    channel: Uuid,
    revision: u64,
    session: Option<Uuid>,
    occurrence: Uuid,
    item: MediaID,
}

impl Programme {
    pub(super) fn target(
        s: &ChannelsState,
        entry: &ChannelEntry,
    ) -> Option<Self> {
        let channel = s.selected?;
        if !s.available
            || !s.personal_finite
            || s.draft.is_some()
            || s.upcoming.is_some()
            || s.save_attempt.is_some()
        {
            return None;
        }
        let definition = s
            .definitions
            .iter()
            .find(|d| d.id == channel && !d.archived)?;
        let session = s.displayed_session();
        let entries = session
            .map(|session| &session.lineup.entries)
            .unwrap_or(&definition.preview.entries);
        if !entries.iter().any(|row| {
            row.occurrence_id == entry.occurrence_id
                && row.media_id == entry.media_id
        }) {
            return None;
        }
        Some(Self {
            epoch: s.epoch,
            channel,
            revision: definition.revision,
            session: session.map(|s| s.id),
            occurrence: entry.occurrence_id,
            item: entry.media_id,
        })
    }
    pub(super) fn open(self, state: &mut State) -> DomainUpdateResult {
        use crate::domains::ui::shell_ui::{UiShellMessage, update_shell_ui};
        let s = &state.domains.ui.state.channels;
        let closed = || DomainUpdateResult::task(Task::none());
        if !matches!(state.domains.ui.state.view, ViewState::Channels)
            || s.busy
            || s.commands.pending.is_some()
            || state.domains.ui.state.artwork.editor.is_some()
            || state.domains.search.state.presentation.is_open()
            || !s
                .personal_content
                .as_ref()
                .is_some_and(|a| a.is_current(state))
        {
            return closed();
        }
        let entries = s
            .displayed_session()
            .map(|session| &session.lineup.entries)
            .or_else(|| {
                s.definitions
                    .iter()
                    .find(|d| d.id == self.channel)
                    .map(|d| &d.preview.entries)
            });
        if entries
            .and_then(|rows| {
                rows.iter().find(|e| e.occurrence_id == self.occurrence)
            })
            .and_then(|e| Self::target(s, e))
            != Some(self)
        {
            return closed();
        }
        let open = match self.item {
            MediaID::Movie(id) => UiShellMessage::ViewMovieDetails(id),
            MediaID::Episode(id) => UiShellMessage::ViewEpisode(id),
            _ => return closed(),
        };
        update_shell_ui(state, open)
    }
}

pub(super) fn takeover(s: &ChannelsState) -> Option<ChannelsMessage> {
    let (channel_id, refused) = s.takeover_offer?;
    (s.selected == Some(channel_id)
        && !s.selected_shares_progress()
        && s.personal_finite
        && s.draft.is_none()
        && s.upcoming.is_none()
        && s.commands.pending.is_none()
        && !s.busy
        && s.available
        && s.definitions
            .iter()
            .any(|d| d.id == channel_id && !d.archived))
    .then_some(ChannelsMessage::MovePlaybackHere(channel_id, refused))
}
