//! The editor that opens from the desktop Browse header.

use super::browse_controls::{Message, message};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        library_ui::query_state::FilterDraft, messages::UiMessage,
        shell_ui::Scope, tabs::TabState,
    },
    state::State,
};
use ferrex_core::{
    api::types::filters::PARENTAL_RATINGS,
    player_prelude::{
        LibraryType, UiDecade, UiGenre, UiResolution, UiWatchStatus,
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, footer, height, icon, item, label, menu,
    paint::Paint, pinned::PinnedPanel, ruled, scroll, space, surface, toggle,
    tone,
};
use iced::{
    Alignment, Element, Length, Size, Task,
    widget::{
        Column, Row, column, container, operation::scroll_to, row,
        scrollable::AbsoluteOffset,
    },
};

pub(super) const FIRST: &str = "browse-filter-genres";
// Room for both bars and two rows before overlapping the opener.
pub(super) const MIN_ROOM: f32 =
    height::BAR + height::ACTIONS + 2.0 * height::ENTRY + space::TINY;
const BODY: &str = "browse-filter-body";

#[derive(Clone, Copy)]
pub(crate) struct Layout {
    stacked: bool,
    tight: bool,
    pin_header: bool,
}

impl Layout {
    pub(crate) fn new(kit: &Kit, size: Size) -> Self {
        Self {
            stacked: size.width < kit.px(320.),
            tight: size.width < kit.px(215.),
            pin_header: size.height >= kit.px(MIN_ROOM),
        }
    }

    fn row_height(self) -> f32 {
        if self.stacked {
            height::ENTRY
        } else {
            height::ROW
        }
    }
}

/// Edits belong to this opening of the popup. Only Apply transfers them to
/// the library's query, even if a refresh completes while it is open.
#[derive(Debug)]
pub(super) struct Editor {
    scope: Scope,
    epoch: u64,
    expanded: Option<Group>,
    pub(super) draft: FilterDraft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Genres,
    ParentalRating,
    Decade,
    Resolution,
    WatchStatus,
}

const GROUPS: [Group; 5] = [
    Group::Genres,
    Group::ParentalRating,
    Group::Decade,
    Group::Resolution,
    Group::WatchStatus,
];

#[derive(Debug, Clone, Copy)]
pub enum Edit {
    Expand(Group),
    Genre(UiGenre),
    ParentalRating(&'static str),
    Decade(Option<UiDecade>),
    Resolution(UiResolution),
    WatchStatus(UiWatchStatus),
    Clear,
}

impl Editor {
    pub(super) fn new(state: &State) -> Self {
        let ui = &state.domains.ui.state;
        Self {
            scope: ui.scope,
            epoch: state.connection.epoch(),
            expanded: None,
            draft: FilterDraft::from_ui(ui),
        }
    }

    pub(super) fn current(&self, state: &State) -> bool {
        self.scope == state.domains.ui.state.scope
            && self.epoch == state.connection.epoch()
    }

    pub(super) fn edit(
        &mut self,
        edit: Edit,
        kit: &Kit,
        size: Size,
    ) -> Task<DomainMessage> {
        let draft = &mut self.draft;
        match edit {
            Edit::Expand(group) => {
                self.expanded = (self.expanded != Some(group)).then_some(group);
                // Only this group can be expanded. Bring its first choices
                // into view even when another long group just folded away.
                if self.expanded.is_some() {
                    let above =
                        GROUPS.iter().take_while(|&&one| one != group).count();
                    return reveal_group(kit, size, above);
                }
            }
            Edit::Genre(genre) => change(&mut draft.genres, genre),
            Edit::ParentalRating(rating) => {
                change(&mut draft.content_ratings, rating.to_owned());
                draft.content_ratings.sort_unstable();
            }
            Edit::Decade(decade) => draft.decade = decade,
            Edit::Resolution(resolution) => draft.resolution = resolution,
            Edit::WatchStatus(status) => draft.watch_status = status,
            Edit::Clear => *draft = FilterDraft::default(),
        }
        Task::none()
    }
}

fn change<T: PartialEq>(values: &mut Vec<T>, value: T) {
    if let Some(index) = values.iter().position(|one| *one == value) {
        values.remove(index);
    } else {
        values.push(value);
    }
}

pub(crate) fn reveal_group(
    kit: &Kit,
    size: Size,
    above: usize,
) -> Task<DomainMessage> {
    let layout = Layout::new(kit, size);
    let top = if layout.pin_header {
        0.
    } else {
        kit.px(height::BAR)
    };
    let y = top + above as f32 * kit.px(layout.row_height());
    scroll_to(BODY, AbsoluteOffset { x: 0., y })
}

fn edit(action: Edit) -> UiMessage {
    message(Message::EditFilters(action))
}

pub(super) fn view<'a>(
    state: &'a State,
    editor: &'a Editor,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let layout = Layout::new(kit, state.window_size);
    let draft = &editor.draft;
    let count = draft.genres.len()
        + draft.content_ratings.len()
        + usize::from(draft.decade.is_some())
        + usize::from(draft.resolution != UiResolution::Any)
        + usize::from(draft.watch_status != UiWatchStatus::Any);

    let body = Column::with_children(GROUPS.map(|group| {
        let expanded = editor.expanded == Some(group);
        let line = group.line(kit, draft, expanded, layout);
        // Keep one column per group so inserting choices never moves the
        // keyboard to a different group.
        let choices = expanded.then(|| group.choices(kit, state, draft));
        Column::new().push(line).push(choices).into()
    }));
    frame(
        state,
        count,
        edit(Edit::Clear),
        message(Message::ApplyFilters),
        body,
    )
}

/// Common anchored editor. Each source owns a separate draft and controls
/// the query submitted when Apply is pressed.
pub(crate) fn frame<'a>(
    state: &'a State,
    count: usize,
    clear: UiMessage,
    apply: UiMessage,
    body: Column<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let layout = Layout::new(kit, state.window_size);
    let mut heading = bar(kit, "Filters");
    if count != 0 {
        heading = heading.note(format!("{count} selected"));
    }
    let clear = action(kit, "Clear all")
        .bare()
        .id("browse-filter-clear")
        .disabled(count == 0)
        .on_press(clear);
    let actions = [
        action(kit, "Cancel")
            .id("browse-filter-close")
            .on_press(message(Message::Close)),
        action(kit, "Apply")
            .lead()
            .id("browse-filter-apply")
            .on_press(apply),
    ];
    let (clear, actions) = if layout.tight {
        let [cancel, apply] = actions;
        (
            clear.only_icon(Icon::RotateCcw),
            [cancel.only_icon(Icon::X), apply.only_icon(Icon::Check)],
        )
    } else {
        (clear, actions)
    };
    let header = heading.action(clear);
    let panel = |body| {
        PinnedPanel::new(
            scroll(kit, body).id(BODY).height(Length::Shrink),
            footer(kit, actions),
        )
    };
    // At very large text sizes the header can scroll away, leaving space
    // for an entire option above Cancel and Apply.
    let panel = if layout.pin_header {
        panel(body).header(header)
    } else {
        panel(column![header, body])
    };
    container(menu::panel(kit, 388.0, panel))
        .id("browse-filter-panel")
        .into()
}

pub(crate) fn group_line<'a>(
    kit: &Kit,
    layout: Layout,
    id: &'static str,
    title: &'static str,
    sign: Icon,
    expanded: bool,
    summary: Option<String>,
    first: bool,
    press: UiMessage,
) -> Element<'a, UiMessage> {
    let lit = kit.lit(expanded);
    let title = label(&lit, title).medium();
    let color = if summary.is_some() {
        Ink::Live
    } else {
        Ink::Dim
    };
    let summary = label(&lit, summary.unwrap_or_else(|| "Any".into()))
        .size(Type::Small)
        .ink(color)
        .fill();
    let words: Element<'a, UiMessage> = if layout.stacked {
        column![title, summary].into()
    } else {
        row![title, summary.right()]
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center)
            .into()
    };
    let arrow = if expanded {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let content = Row::new()
        .push(
            (!layout.tight).then(|| icon(&lit, sign).size(17.0).ink(Ink::Soft)),
        )
        .push(words)
        .push(icon(&lit, arrow).size(16.0).ink(Ink::Soft))
        .align_y(Alignment::Center)
        .spacing(kit.px(space::GAP));
    let line = ruled(kit, content)
        .height(layout.row_height())
        .selected(expanded)
        .id(id)
        .on_press(press);
    let line = if layout.tight {
        line.padding(kit.pad(0., space::SMALL))
    } else {
        line
    };
    if first {
        line.first().into()
    } else {
        line.into()
    }
}

impl Group {
    fn line<'a>(
        self,
        kit: &Kit,
        draft: &FilterDraft,
        expanded: bool,
        layout: Layout,
    ) -> Element<'a, UiMessage> {
        let (id, title, sign) = match self {
            Self::Genres => (FIRST, "Genres", Icon::Clapperboard),
            Self::ParentalRating => {
                ("browse-filter-ratings", "Parental rating", Icon::Shield)
            }
            Self::Decade => ("browse-decade", "Decade", Icon::Calendar),
            Self::Resolution => {
                ("browse-resolution", "Resolution", Icon::Monitor)
            }
            Self::WatchStatus => ("browse-watched", "Watch status", Icon::Eye),
        };
        group_line(
            kit,
            layout,
            id,
            title,
            sign,
            expanded,
            self.summary(draft),
            self == Self::Genres,
            edit(Edit::Expand(self)),
        )
    }

    fn summary(self, draft: &FilterDraft) -> Option<String> {
        match self {
            Self::Genres => match draft.genres.as_slice() {
                [] => None,
                [one] => Some(one.to_string()),
                [one, two] => Some(format!("{one} · {two}")),
                many => Some(format!("{} selected", many.len())),
            },
            Self::ParentalRating => match draft.content_ratings.as_slice() {
                [] => None,
                many if many.len() > 3 => {
                    Some(format!("{} selected", many.len()))
                }
                few => Some(
                    few.iter()
                        .map(|s| rating_label(s))
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
            },
            Self::Decade => draft.decade.map(|one| one.to_string()),
            Self::Resolution => (draft.resolution != UiResolution::Any)
                .then(|| draft.resolution.to_string()),
            Self::WatchStatus => (draft.watch_status != UiWatchStatus::Any)
                .then(|| draft.watch_status.to_string()),
        }
    }

    fn choices<'a>(
        self,
        kit: &Kit,
        state: &State,
        draft: &FilterDraft,
    ) -> Element<'a, UiMessage> {
        let single = |prefix: &str, word: &'static str, on, choice| {
            item(kit, word)
                .selected(on)
                .id(format!("browse-{prefix}-{word}"))
                .on_press(edit(choice))
                .into()
        };
        let choices: Element<'a, UiMessage> = match self {
            Self::Genres => words(
                kit,
                genres(state).into_iter().map(|genre| {
                    let on = draft.genres.contains(&genre);
                    toggle(kit, genre.api_name(), on, edit(Edit::Genre(genre)))
                        .id(format!("browse-genre-{genre}"))
                        .into()
                }),
            ),
            Self::ParentalRating => {
                let ratings = PARENTAL_RATINGS
                    .iter()
                    .copied()
                    .chain(["OTHER", "UNRATED"]);
                words(
                    kit,
                    ratings.map(|rating| {
                        let on = draft
                            .content_ratings
                            .iter()
                            .any(|one| one == rating);
                        toggle(
                            kit,
                            rating_label(rating),
                            on,
                            edit(Edit::ParentalRating(rating)),
                        )
                        .id(format!("browse-rating-{rating}"))
                        .into()
                    }),
                )
            }
            Self::Decade => {
                let values = std::iter::once(None)
                    .chain(UiDecade::all().iter().copied().map(Some));
                Column::with_children(values.map(|one| {
                    let word = one.map_or("Any", |decade| decade.label());
                    single(
                        "decade",
                        word,
                        draft.decade == one,
                        Edit::Decade(one),
                    )
                }))
                .into()
            }
            Self::Resolution => {
                Column::with_children(UiResolution::all().iter().map(|&one| {
                    single(
                        "resolution",
                        one.label(),
                        draft.resolution == one,
                        Edit::Resolution(one),
                    )
                }))
                .into()
            }
            Self::WatchStatus => {
                Column::with_children(UiWatchStatus::all().iter().map(|&one| {
                    single(
                        "watched",
                        one.label(),
                        draft.watch_status == one,
                        Edit::WatchStatus(one),
                    )
                }))
                .into()
            }
        };
        surface(Paint::fill(tone::panel()), choices)
            .width(Length::Fill)
            .into()
    }
}

fn genres(state: &State) -> Vec<UiGenre> {
    if let Scope::Library(_) = state.domains.ui.state.scope
        && let TabState::Library(tab) = state.tab_manager.active_tab()
    {
        return UiGenre::for_library_type(tab.library_type).to_vec();
    }
    // All libraries includes both movie and series labels.
    let mut genres = UiGenre::for_library_type(LibraryType::Movies).to_vec();
    genres.extend_from_slice(UiGenre::for_library_type(LibraryType::Series));
    genres.sort_unstable_by_key(UiGenre::api_name);
    genres.dedup();
    genres
}

fn rating_label(rating: &str) -> &str {
    match rating {
        "OTHER" => "Other",
        "UNRATED" => "Not rated",
        rating => rating,
    }
}

fn words<'a>(
    kit: &Kit,
    words: impl IntoIterator<Item = Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let gap = kit.px(space::SMALL);
    let words = Row::with_children(words)
        .spacing(gap)
        .wrap()
        .vertical_spacing(gap);
    container(words)
        .padding(kit.pad(space::SMALL, space::EDGE))
        .width(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests;
