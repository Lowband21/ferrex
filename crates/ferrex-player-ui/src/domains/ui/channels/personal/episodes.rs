//! The server supplies the editable series and their selection revisions.
//! Only apply to the same qualified preview, never reconstruct a selection
//! from visible episodes, a forecast sample, or a collection's current page.
use super::{
    Effect, Message, PersonalState,
    model::*,
    selection::{self, Message as Select},
    visual::{self, Context},
};
use ferrex_model::channels::CanonicalSeriesKey;
use ferrex_player_api::channels::{
    IndependentSeriesSelectionV1 as Choice,
    QualifiedIndependentSelectionV1 as Series, SeriesEpisodeWindowV1 as Range,
};
use ferrex_player_kit::Icon;
use iced::{
    Alignment, Element, Length,
    widget::{column, container, row, text_input},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Season,
    Start,
    End,
}

#[derive(Clone, Debug)]
pub enum Change {
    Open {
        scene: Uuid,
        preview: Uuid,
        key: CanonicalSeriesKey,
    },
    Type(Field, String),
    Add,
    Drop(usize),
    All,
    Apply,
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Editor {
    scene: Uuid,
    draft: DraftId,
    preview: Uuid,
    series: Series,
    choice: Choice,
    season: String,
    first: String,
    last: String,
}
impl Editor {
    pub(super) fn input(
        &self,
        state: &PersonalState,
        field: Field,
    ) -> Option<&str> {
        self.current(state).then_some(match field {
            Field::Season => &self.season,
            Field::Start => &self.first,
            Field::End => &self.last,
        })
    }
    fn pending(&self) -> bool {
        [&self.season, &self.first, &self.last]
            .iter()
            .any(|s| !s.trim().is_empty())
    }
    fn range(&self) -> Option<Range> {
        let field = |s: &str| {
            let s = s.trim();
            s.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| s.parse::<u16>().ok())
                .flatten()
        };
        let season_number = field(&self.season)?;
        let (first_episode, last_episode) =
            if self.first.trim().is_empty() && self.last.trim().is_empty() {
                (None, None)
            } else {
                let first = field(&self.first)?;
                let last = if self.last.trim().is_empty() {
                    first
                } else {
                    field(&self.last)?
                };
                if last < first {
                    return None;
                }
                (Some(first), Some(last))
            };
        Some(Range {
            season_number,
            first_episode,
            last_episode,
        })
    }
    fn proposal(&self) -> Option<Choice> {
        let range = self.range()?;
        let mut windows = match &self.choice {
            Choice::All => vec![],
            Choice::Only { windows } => windows.clone(),
        };
        windows.push(range);
        let result = selection::normalized(&Choice::Only { windows });
        (result != self.choice
            && !matches!(&result,Choice::Only{windows} if windows.len()>100))
        .then_some(result)
    }
    fn clear(&mut self) {
        self.season.clear();
        self.first.clear();
        self.last.clear();
    }
    fn current(&self, s: &PersonalState) -> bool {
        s.scene == self.scene
            && s.visible
            && matches!(s.presentation.route,Route::Sources(id) if id==self.draft)
            && s.preview.as_ref().is_some_and(|p| p.id == self.preview)
            && s.draft.as_ref().is_some_and(|d| d.id == self.draft)
            && !s.reads.in_flight(&ReadTarget::Preview(self.draft))
            && selection::enabled(s)
            && selection::qualified_rows(s).contains(&self.series)
            && !s.unresolved_save(self.draft)
    }
}

pub fn update(state: &mut PersonalState, change: Change) -> Vec<Effect> {
    if matches!(change, Change::Cancel) {
        state.episodes = None;
        return vec![];
    }
    if let Change::Open {
        scene,
        preview,
        key,
    } = change
    {
        let Some(draft) = state.draft.as_ref() else {
            return vec![];
        };
        let Some(row) = selection::qualified_rows(state).iter().find(|row| {
            row.canonical_series_key == key
                && row.editable
                && row.series_id.is_some()
                && row.title.is_some()
        }) else {
            return vec![];
        };
        let editor = Editor {
            scene,
            draft: draft.id,
            preview,
            series: row.clone(),
            choice: row.selection.clone(),
            season: String::new(),
            first: String::new(),
            last: String::new(),
        };
        if editor.current(state) && state.episodes.is_none() {
            state.episodes = Some(editor);
        }
        return vec![];
    }
    if !state.episodes.as_ref().is_some_and(|e| e.current(state)) {
        return vec![];
    }
    let Some(editor) = &mut state.episodes else {
        return vec![];
    };
    match change {
        Change::Type(field, value) => {
            let input = match field {
                Field::Season => &mut editor.season,
                Field::Start => &mut editor.first,
                Field::End => &mut editor.last,
            };
            *input = value;
        }
        Change::Add => {
            if let Some(next) = editor.proposal() {
                editor.choice = next;
                editor.clear();
            }
        }
        Change::Drop(index) => {
            if let Choice::Only { windows } = &mut editor.choice
                && index < windows.len()
            {
                windows.remove(index);
            }
        }
        Change::All => {
            editor.choice = Choice::All;
            editor.clear();
        }
        Change::Apply if !editor.pending() => {
            let editor = state.episodes.take().expect("matched editor");
            if editor.choice != editor.series.selection {
                return selection::update(
                    state,
                    Select::Set {
                        canonical_series_key: editor
                            .series
                            .canonical_series_key,
                        selection: editor.choice,
                    },
                );
            }
        }
        _ => {}
    }
    vec![]
}

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    editor: &'a Editor,
) -> Element<'a, Message> {
    let cancel = c.action(
        "Back to draft",
        Message::Episodes(Change::Cancel),
        true,
        false,
    );
    let p = c.palette;
    if !editor.current(state) {
        return container(column![c.label("The preview changed. Refresh the draft to choose episodes again.",17.),cancel]
            .spacing(c.scale(14.))).padding(c.inset()).into();
    }
    let all = matches!(editor.choice, Choice::All);
    let mut selected = column![
        c.label(editor.series.title.as_deref().unwrap_or("Series"), 23.),
        c.muted(
            "This applies wherever the series uses independent watch history.",
            15.
        ),
        c.action(
            "Include all episodes",
            Message::Episodes(Change::All),
            !all || editor.pending(),
            false
        ),
    ]
    .spacing(c.scale(12.));
    match &editor.choice {
        Choice::All => {
            selected = selected
                .push(c.label("All episodes included", 17.).color(p.accent))
        }
        Choice::Only { windows } if windows.is_empty() => {
            selected = selected.push(c.label(
                "No episodes selected. This series will be skipped.",
                16.,
            ));
        }
        Choice::Only { windows } => {
            for (index, range) in windows.iter().enumerate() {
                let label = match (range.first_episode, range.last_episode) {
                    (Some(a), Some(b)) if a == b => format!(
                        "Season {}  ·  Episode {a}",
                        range.season_number
                    ),
                    (Some(a), Some(b)) => format!(
                        "Season {}  ·  Episodes {a}–{b}",
                        range.season_number
                    ),
                    _ => format!(
                        "Season {}  ·  All episodes",
                        range.season_number
                    ),
                };
                selected = selected.push(
                    row![
                        c.label(label, 16.).width(Length::Fill),
                        c.helper(
                            Icon::X,
                            "Remove",
                            Message::Episodes(Change::Drop(index)),
                            true
                        )
                    ]
                    .spacing(c.scale(8.))
                    .align_y(Alignment::Center),
                );
            }
        }
    }
    let input = |label: &'static str, text: &'a str, field| {
        column![
            c.muted(label, 14.),
            super::entry::field(
                state,
                c,
                super::entry::Field::Window(field),
                text_input("", text)
                    .style(crate::domains::ui::theme::TextInput::style())
                    .on_input(move |s| Message::Episodes(Change::Type(
                        field, s
                    )))
                    .id(iced::widget::Id::from(format!(
                        "episode-window-{field:?}"
                    )))
                    .size(c.scale(17.))
                    .padding(c.scale(10.))
                    .width(c.scale(118.))
            )
        ]
        .spacing(c.scale(6.))
    };
    let mut add=column![
        c.label("Choose seasons or episodes",19.),
        c.muted("Enter just a season for all its episodes. To include one episode, enter its number in First. Add Last for a range.",15.),
        row![input("Season",&editor.season,Field::Season),input("First",&editor.first,Field::Start),
            input("Last",&editor.last,Field::End)].spacing(c.scale(10.)).wrap(),
        c.action(if all{"Use this selection"}else{"Add to selection"},Message::Episodes(Change::Add),editor.proposal().is_some(),true),
    ].spacing(c.scale(14.));
    if editor.pending() {
        add = add.push(c.muted(
            if editor.range().is_none() {
                "Enter whole numbers and make sure Last is at least First."
            } else if editor.proposal().is_none() {
                "This range is already included or the selection is full."
            } else {
                "Add the range to include it in your preview."
            },
            15.,
        ));
    }
    let footer = row![
        c.action(
            "Preview episode choices",
            Message::Episodes(Change::Apply),
            !editor.pending(),
            true
        ),
        cancel
    ]
    .spacing(c.scale(12.))
    .wrap();
    container(
        column![
            c.label("Included episodes", 24.),
            c.split(selected.into(), add.into(), None),
            footer
        ]
        .spacing(c.scale(18.)),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
    .into()
}

/// Expose only server-qualified series, including collection members. A
/// previously editable series can be shown during a refresh but never edited.
pub fn choices<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    draft: &Draft,
) -> Option<Element<'a, Message>> {
    let working = state
        .selection
        .working
        .as_ref()
        .filter(|w| w.draft_id == draft.id)?;
    let rows = selection::display_rows(state);
    if working.edits.is_empty()
        && (!selection::enabled(state) || !rows.iter().any(|r| r.editable))
    {
        return None;
    }
    let busy = state.unresolved_save(draft.id);
    let mut list = column![
        c.label("Included episodes", 19.),
        c.muted(
            "Choose seasons or ranges for series with independent watch history.",
            14.
        )
    ]
    .spacing(c.scale(10.));
    if let Some(error) = &state.selection.error {
        list = list.push(c.label(error, 15.));
    }
    let reviewing = working.review.as_ref().is_some_and(|review| {
        review.key.scene == state.scene
            && review.key.generation == draft.generation
    });
    if reviewing {
        list = list.push(c.label("Review saved episode choices", 17.));
    }
    for series in rows {
        let edited = working.edits.get(&series.canonical_series_key);
        if !series.editable && edited.is_none() {
            continue;
        }
        let mut lines = column![c.label(
            series.title.as_deref().unwrap_or("Unavailable series"),
            16.
        )]
        .spacing(c.scale(6.))
        .width(Length::Fill);
        if series.title.is_some() {
            lines = lines
                .push(c.muted(visual::selection_label(&series.selection), 14.));
        }
        let mut buttons = row![].spacing(c.scale(8.));
        if reviewing {
            if let Some(edit) = edited
                && series.title.is_some()
            {
                lines = lines.push(c.muted(
                    format!(
                        "Your draft  ·  {}",
                        visual::selection_label(&edit.selection)
                    ),
                    14.,
                ));
            }
        } else if let Some(preview) = &state.preview
            && series.editable
        {
            let allowed = !busy
                && !state.reads.in_flight(&ReadTarget::Preview(draft.id))
                && selection::enabled(state)
                && series.editable
                && series.title.is_some()
                && selection::qualified_rows(state).contains(series);
            buttons = buttons.push(c.action(
                "Choose episodes",
                Message::Episodes(Change::Open {
                    scene: state.scene,
                    preview: preview.id,
                    key: series.canonical_series_key,
                }),
                allowed,
                false,
            ));
        }
        if edited.is_some() {
            buttons = buttons.push(c.helper(
                Icon::Undo2,
                "Undo change",
                Message::Selection(Select::Retain(series.canonical_series_key)),
                !busy,
            ));
        }
        let p = c.palette;
        list = list.push(
            container(lines.push(buttons.wrap()))
                .padding(c.scale(12.))
                .width(Length::Fill)
                .style(move |_| p.panel(p.panel)),
        );
    }
    if !working.edits.is_empty() {
        if reviewing {
            list = list.push(c.action(
                "Preview my choices",
                Message::Selection(Select::PreviewChanges),
                !busy,
                true,
            ));
        } else {
            list = list.push(c.action(
                "Review saved choices",
                Message::Selection(Select::ReviewSaved),
                !busy && selection::enabled(state),
                false,
            ));
        }
        list = list.push(c.action(
            "Use saved episode choices",
            Message::Selection(Select::UseSaved),
            !busy,
            false,
        ));
    }
    Some(list.into())
}

pub fn saved<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    board: &Board,
) -> Option<Element<'a, Message>> {
    if !selection::advertised(state)
        || !board
            .sources
            .iter()
            .any(|s| s.progress == Progress::Independent)
    {
        return None;
    }
    let page = &state.selection.page;
    let same = page.channel_id == Some(board.channel_id);
    let rows = if same {
        selection::saved_rows(state)
    } else {
        &[]
    };
    let busy = same
        && page
            .pending
            .as_ref()
            .is_some_and(|key| key.scene == state.scene);
    let (sign, word) = if busy {
        (Icon::RefreshCw, "Checking…")
    } else if rows.is_empty() {
        (Icon::ChevronDown, "Show episode choices")
    } else {
        (Icon::RefreshCw, "Refresh episode choices")
    };
    let load = Message::Selection(Select::Load(board.channel_id));
    let mut list = column![
        c.label("Included episodes", 18.),
        c.helper(sign, word, load, !busy)
    ]
    .spacing(c.scale(10.));
    if same && !busy && rows.is_empty() {
        match page.status {
            selection::PageStatus::Failed => {
                list =
                    list.push(c.muted("Couldn’t check episode choices.", 14.))
            }
            selection::PageStatus::Unsupported => {
                list =
                    list.push(c.muted(
                        "This server doesn’t provide episode choices.",
                        14.,
                    ))
            }
            selection::PageStatus::Loaded
                if page
                    .scope
                    .as_ref()
                    .is_some_and(|(_, scene)| *scene == state.scene) =>
            {
                list = list
                    .push(c.muted("No individual episode choices saved.", 14.))
            }
            _ => {}
        }
    }
    for row in rows {
        list = list.push(
            c.label(row.title.as_deref().unwrap_or("Unavailable series"), 16.),
        );
        if row.title.is_some() {
            list = list
                .push(c.muted(visual::selection_label(&row.selection), 14.));
        }
    }
    if same && page.next_cursor.is_some() && !rows.is_empty() {
        list = list.push(c.helper(
            Icon::ArrowDown,
            "More series",
            Message::Selection(Select::More),
            !busy,
        ));
    }
    Some(list.into())
}
