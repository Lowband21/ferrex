//! The ten-foot form uses the desktop draft, collection picker, validation
//! and save flow. Bind remote actions to the draft the viewer reviewed.
use super::*;
use crate::domains::ui::channels::{
    keypad::{Input, Key, Kind},
    update as dispatch,
};
use iced::widget::{Id, column};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Title,
    Genre,
    Runtime,
    Search,
    Collection(Uuid),
}

#[derive(Debug, Clone)]
pub enum Message {
    Open(Field),
    DesktopEditor,
    Enter(Uuid, Key),
    Activate(Box<Activation>),
}

#[derive(Debug, Clone)]
pub struct Activation {
    shown: Snapshot,
    message: ChannelsMessage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    epoch: Uuid,
    visit: Uuid,
    generation: Uuid,
    selected: Option<(Uuid, u64)>,
    preview: Option<Uuid>,
    save: Option<(Uuid, authoring::Phase)>,
    question: Option<(Uuid, Intent)>,
    collection: Option<Uuid>,
}
impl Snapshot {
    fn read(s: &ChannelsState) -> Self {
        Self {
            epoch: s.epoch,
            visit: s.lineup.visit,
            generation: s.draft_generation,
            selected: s
                .definitions
                .iter()
                .find(|d| Some(d.id) == s.selected && !d.archived)
                .map(|d| (d.id, d.revision)),
            preview: s.preview.as_ref().map(|p| p.preview_id),
            save: s.save_attempt.as_ref().map(|a| (a.id, a.phase)),
            question: s.lineup.pending,
            collection: s.lineup.collections.as_ref().map(|p| p.visit),
        }
    }
}
pub(crate) fn bind(
    s: &ChannelsState,
    message: ChannelsMessage,
) -> ChannelsMessage {
    ChannelsMessage::LineupEditor(Message::Activate(Box::new(Activation {
        shown: Snapshot::read(s),
        message,
    })))
}

#[derive(Debug)]
pub(super) struct Entry {
    target: Snapshot,
    field: Field,
    input: Input,
}

fn idle(s: &ChannelsState) -> bool {
    s.draft.is_some()
        && !s.busy
        && s.commands.pending.is_none()
        && s.preview_request.is_none()
        && s.save_attempt.is_none()
        && s.archive_request.is_none()
}

impl Field {
    fn read(self, s: &ChannelsState) -> Option<(&'static str, Kind, &str)> {
        let d = s.draft.as_ref()?;
        if s.preview.is_some()
            || s.save_attempt.is_some()
            || s.lineup.pending.is_some()
        {
            return None;
        }
        if let Some(p) = &s.lineup.collections {
            return (self == Self::Collection(p.visit)).then_some((
                "Find a collection",
                Kind::Search,
                p.query.as_str(),
            ));
        }
        if self == Self::Name {
            return Some(("Channel name", Kind::Name, &d.title));
        }
        if s.lineup.picked.is_some() || d.protected_source().is_some() {
            return None;
        }
        Some(match self {
            Self::Search if d.manual => (
                "Find a movie, series or episode",
                Kind::Search,
                &s.picker_query,
            ),
            Self::Genre if !d.manual => ("Genre", Kind::Text, &d.genre),
            Self::Title if !d.manual => {
                ("Title contains", Kind::Text, &d.filter_title)
            }
            Self::Runtime if !d.manual => {
                ("Maximum minutes", Kind::Number, &d.max_runtime)
            }
            _ => return None,
        })
    }

    fn commit(self, value: String) -> ChannelsMessage {
        match self {
            Self::Name => ChannelsMessage::Title(value),
            Self::Title => ChannelsMessage::FilterTitle(value),
            Self::Genre => ChannelsMessage::Genre(value),
            Self::Runtime => ChannelsMessage::Runtime(value),
            Self::Search => ChannelsMessage::SearchText(value),
            Self::Collection(id) => ChannelsMessage::Collection(
                collection::Message::Query(id, value),
            ),
        }
    }
}

impl ChannelsState {
    pub(crate) fn can_open_lineup_draft(&self, generation: Uuid) -> bool {
        self.personal_finite
            && self.draft_generation == generation
            && idle(self)
            && self.preview.is_none()
            && self.upcoming.is_none()
            && self.lineup_input().is_none()
            && self.lineup.pending.is_none()
            && self.lineup.collections.is_none()
    }

    pub(crate) fn lineup_input(&self) -> Option<&Input> {
        let e = self.lineup.entry.as_ref()?;
        if Snapshot::read(self) != e.target {
            return None;
        }
        e.field.read(self)?;
        Some(&e.input)
    }
    pub(crate) fn close_lineup_input(&mut self) {
        self.lineup.entry = None;
    }

    pub(crate) fn editor_back(&self) -> ChannelsMessage {
        if let Some(input) = self.lineup_input() {
            ChannelsMessage::LineupEditor(Message::Enter(
                input.id,
                Key::Press(
                    crate::domains::search::keyboard::TenFootKeyboardKey::Done,
                ),
            ))
        } else if let Some(p) = &self.lineup.collections {
            ChannelsMessage::Collection(collection::Message::Close(p.visit))
        } else if self.lineup.pending.is_some() {
            ChannelsMessage::Lineup(Action::Keep)
        } else if self.preview.is_some() && idle(self) {
            ChannelsMessage::EditDraft
        } else {
            ChannelsMessage::PersonalDirectory
        }
    }

    pub(crate) fn editor_scene(&self) -> Option<(String, Id)> {
        self.draft.as_ref()?;
        if self.upcoming.is_some() {
            return None;
        }
        let visit = self.lineup.visit;
        let (stage, focus) = if let Some(input) = self.lineup_input() {
            (format!("field:{}", input.id), "channel-entry:0:0")
        } else if let Some((token, choice)) = self.lineup.pending {
            (format!("confirm:{token}:{choice:?}"), "lineup:Keep editing")
        } else if let Some(p) = &self.lineup.collections {
            (format!("collection:{}", p.visit), "lineup:Back to lineup")
        } else if let Some(preview) = self
            .save_attempt
            .as_ref()
            .map(|a| &a.preview)
            .or(self.preview.as_ref())
        {
            (format!("review:{}", preview.preview_id), "lineup:first")
        } else {
            ("edit".to_owned(), "lineup:field:Name")
        };
        Some((
            format!("lineup:{}:{visit}:{stage}", self.epoch),
            Id::from(focus),
        ))
    }
}

pub(in crate::domains::ui::channels) fn update(
    state: &mut State,
    action: Message,
) -> DomainUpdateResult {
    let no = || DomainUpdateResult::task(Task::none());
    if !state.interface_mode.is_tenfoot()
        || !matches!(state.domains.ui.state.view, ViewState::Channels)
        || state.domains.search.state.presentation.is_open()
        || !state
            .domains
            .ui
            .state
            .channels
            .personal_content
            .as_ref()
            .is_some_and(|a| a.is_current(state))
    {
        return no();
    }
    let s = &mut state.domains.ui.state.channels;
    if !s.personal_finite || s.upcoming.is_some() {
        return no();
    }
    match action {
        Message::Activate(attempt) => {
            if Snapshot::read(s) != attempt.shown || s.lineup_input().is_some()
            {
                return no();
            }
            let abandon_new = matches!(
                &attempt.message,
                ChannelsMessage::Lineup(Action::Confirm(_, Intent::Discard))
            ) && s
                .draft
                .as_ref()
                .is_some_and(|d| d.editing.is_none());
            let mut result = dispatch(state, attempt.message);
            if abandon_new && state.domains.ui.state.channels.draft.is_none() {
                result.task = Task::batch([
                    result.task,
                    dispatch(state, ChannelsMessage::PersonalDirectory).task,
                ]);
            }
            return result;
        }
        Message::DesktopEditor
            if s.can_open_lineup_draft(s.draft_generation) =>
        {
            use crate::domains::ui::shell_ui::tenfoot::{self, EditorTarget};
            let target = EditorTarget::RetainedLineupDraft(s.draft_generation);
            return tenfoot::enter_editor(state, target);
        }
        Message::Open(field) if idle(s) && s.lineup_input().is_none() => {
            if let Some((title, kind, value)) = field.read(s) {
                s.lineup.entry = Some(Entry {
                    target: Snapshot::read(s),
                    field,
                    input: Input::new(title, kind, value),
                });
            }
        }
        Message::Enter(id, key)
            if s.lineup_input().is_some_and(|input| input.id == id) =>
        {
            let Some(accept) =
                s.lineup.entry.as_mut().and_then(|e| e.input.press(key))
            else {
                return no();
            };
            if let Some(entry) = s.lineup.entry.take()
                && accept
                && idle(s)
            {
                let search = entry.field == Field::Search
                    && !entry.input.text.trim().is_empty();
                let mut result =
                    dispatch(state, entry.field.commit(entry.input.text));
                if search {
                    result.task = Task::batch([
                        result.task,
                        dispatch(state, ChannelsMessage::Search).task,
                    ]);
                }
                return result;
            }
        }
        _ => {}
    }
    no()
}

pub(super) fn input<'a>(
    c: Context<'a>,
    field: Field,
    enabled: bool,
    desktop: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    if !c.root.interface_mode.is_tenfoot() {
        return desktop.into();
    }
    let s = &c.root.domains.ui.state.channels;
    let Some((title, _, value)) = field.read(s) else {
        return c.muted("Unavailable", 16.).into();
    };
    let label = if value.is_empty() {
        format!("{title}…")
    } else {
        format!("{title}   ·   {value}")
    };
    control(
        c,
        label,
        ChannelsMessage::LineupEditor(Message::Open(field)),
        enabled,
        false,
    )
}

pub(crate) fn view(state: &State) -> Element<'_, UiMessage> {
    if !lineup_ready(state) {
        return crate::domains::ui::views::library_surface::catalogue_bootstrap::loading(state);
    }
    if let Some(confirmation) = super::confirmation(state) {
        return confirmation;
    }
    if let Some(review) = presentation::view(state) {
        return review;
    }
    iced::widget::responsive(move |bounds| {
        let s = &state.domains.ui.state.channels;
        let c = Context::new(state).measured(bounds);
        let Some(draft) = s.draft.as_ref() else {
            return c.label("Choose a lineup", 22.).into();
        };
        let enabled = idle(s);
        let mut body = column![].spacing(c.scale(14.)).width(Length::Fill);
        for message in [
            s.error.as_ref(),
            s.preview_notice.as_ref(),
            s.runtime_notice.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            body = body.push(c.label(message, 17.));
        }
        if s.busy {
            body = body.push(c.muted(
                if s.preview_request.is_some() {
                    "Checking the lineup…"
                } else {
                    "Checking channels…"
                },
                17.,
            ));
        } else if !s.available {
            body = body.push(c.muted(
                "Lineups aren’t available. Reload channels to check again.",
                17.,
            ));
        }
        if s.commands.pending.is_some() && !s.busy {
            body = body
                .push(control(
                    c,
                    "Retry command",
                    ChannelsMessage::RetryCommand,
                    true,
                    false,
                ))
                .push(control(
                    c,
                    "Reload channel state",
                    ChannelsMessage::Recover,
                    true,
                    false,
                ));
        }
        for attempt in &s.unresolved_saves {
            body = body
                .push(c.muted(
                    format!(
                        "Save not confirmed · {}",
                        attempt.preview.request.title
                    ),
                    16.,
                ))
                .push(control(
                    c,
                    "Retry retained save",
                    ChannelsMessage::RetryRetainedSave(attempt.id),
                    enabled,
                    false,
                ));
        }
        body = body.push(editor(state, bounds, draft, enabled));
        let hint = draft.hint();
        let mut footer = column![].spacing(c.scale(6.));
        if let Some(reason) = &hint {
            footer = footer.push(c.muted(reason.clone(), 16.));
        }
        footer = footer.push(
            row![
                control(
                    c,
                    "Review lineup",
                    ChannelsMessage::Preview,
                    enabled && hint.is_none() && s.available,
                    true
                ),
                control(
                    c,
                    "Keep draft & return",
                    ChannelsMessage::PersonalDirectory,
                    !s.busy,
                    false
                ),
                control(
                    c,
                    "Discard draft",
                    ChannelsMessage::Cancel,
                    enabled,
                    false
                ),
                control(
                    c,
                    "Desktop editor",
                    ChannelsMessage::LineupEditor(Message::DesktopEditor),
                    s.can_open_lineup_draft(s.draft_generation),
                    false
                ),
            ]
            .spacing(c.scale(12.))
            .wrap(),
        );
        container(
            column![
                scrollable(
                    container(body)
                        .padding(iced::Padding::ZERO.right(c.scale(18.)))
                        .width(Length::Fill)
                )
                .height(Length::Fill)
                .id("lineup-tv-form"),
                container(scrollable(footer).id("lineup-tv-footer"))
                    .max_height(bounds.height * 0.35)
            ]
            .spacing(c.scale(14.)),
        )
        .padding(c.scale(20.))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.background))
        .into()
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_review_fences_delayed_save_and_discard_even_if_the_same_draft_returns()
     {
        let mut s = ChannelsState {
            draft_generation: Uuid::new_v4(),
            draft: Some(ChannelDraft {
                item_libraries: Default::default(),
                editing: None,
                title: "Repeat".into(),
                library_id: LibraryId(Uuid::new_v4()),
                additional_library_ids: vec![],
                manual: false,
                items: vec![],
                genre: "Drama".into(),
                max_runtime: String::new(),
                filter_title: String::new(),
                policy: ChannelPolicy::default(),
                original_source: None,
            }),
            ..Default::default()
        };
        let token = s.draft_generation;
        let ChannelsMessage::LineupEditor(Message::Activate(action)) =
            bind(&s, ChannelsMessage::Save)
        else {
            panic!()
        };
        assert_eq!(action.shown, Snapshot::read(&s));
        s.lineup.pending = Some((token, Intent::Discard));
        assert_ne!(action.shown, Snapshot::read(&s));
        assert!(matches!(
            s.editor_back(),
            ChannelsMessage::Lineup(Action::Keep)
        ));
        let cancel = Snapshot::read(&s);
        super::super::update(&mut s, Action::Keep);
        assert_ne!(cancel, Snapshot::read(&s));
        s.draft_generation = Uuid::new_v4();
        assert_ne!(action.shown, Snapshot::read(&s));
        let (label, kind, value) = Field::Genre.read(&s).unwrap();
        s.lineup.entry = Some(Entry {
            target: Snapshot::read(&s),
            field: Field::Genre,
            input: Input::new(label, kind, value),
        });
        assert_eq!(s.lineup_input().unwrap().text, "Drama");
        s.begin_editor();
        assert!(s.lineup_input().is_none());
        assert_ne!(action.shown, Snapshot::read(&s));
    }
}
