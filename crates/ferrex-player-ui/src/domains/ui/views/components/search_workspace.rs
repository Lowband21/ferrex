//! What a search found, and the picks of a draft: the bar with the input, how
//! much there is, and the titles as cards in as many columns as fit.
mod card;

use super::search_input_scope::{
    ABOUT_DRAFT, considered_id, result_id, tab_id,
};
use crate::domains::ui::catalog::search as catalog_search;
use crate::domains::ui::views::components::metadata::{fact, facts};
use crate::{
    common::messages::DomainMessage as Message,
    domains::{
        search::{
            SearchMessage, SearchState,
            types::{Attempt, SearchMediaTab, SearchPresentation},
        },
        ui::{
            collection_save::CollectionSaveMessage,
            exploration::{
                self,
                view::{self as draft_view, SAVE_SEAM},
            },
            messages::UiMessage,
            search_sessions,
            search_surface::{self, viewport},
            shell_ui::UiShellMessage,
            types::ViewState,
            windows::focus::SEARCH_WINDOW_INPUT_ID,
        },
    },
    state::State,
};
pub(crate) use card::Card;
use ferrex_core::player_prelude::{MediaID, MediaOps};
use ferrex_player_kit::{
    Icon, Ink, Kit, Room, Type, above, action, bar, cell, empty,
    field::{self, key_cap},
    icon, label,
    notice::working,
    paint::Paint,
    prose, scroll, space, split, surface, tabs, tip, tone,
    workbench::sheet_width,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{
        Column, Row, Space, column, container, responsive, row,
        scrollable::Viewport,
    },
};
use std::borrow::Cow;

/// The room between the cards and the edge of the page. The bar of the page
/// lies there, because a card scrolls on its own.
const BESIDE: f32 = 28.0;

/// The input that the page is about. A search keeps it in the same place from
/// its first letter to its results.
pub(crate) fn query<'a>(
    state: &'a State,
    kit: &Kit,
    room: f32,
) -> field::Field<'a, Message> {
    let query = state.domains.search.state.query.as_str();
    let workspace = state.domains.ui.state.search_sessions.workspace;
    let builder = workspace.builder();
    let prompt = if room >= kit.px(670.0) {
        workspace.prompt()
    } else {
        match (builder, room < kit.px(425.0)) {
            (true, true) => "Idea…",
            (true, false) => "Describe a theme…",
            (false, true) => "Search…",
            (false, false) => "Titles and people…",
        }
    };
    let input = field::search(kit, query, prompt)
        .large()
        .id(SEARCH_WINDOW_INPUT_ID);
    let input = if builder {
        input.icon(Icon::Sparkles)
    } else {
        input
    };
    let draft = &state.domains.ui.state.exploration;
    let input = if builder && draft.pending().is_some() {
        input
    } else {
        input.on_input(|value| {
            Message::Search(SearchMessage::UpdateQuery(value))
        })
    };
    match search_sessions::editor_submit(state) {
        Some(submit) => input.on_submit(Message::Search(submit)),
        None => input,
    }
}

pub(crate) fn view(state: &State, detached: bool) -> Element<'_, Message> {
    responsive(move |room| page(state, detached, room)).into()
}

pub(crate) fn results_scrolled(
    search: &SearchState,
    viewport: Viewport,
) -> Message {
    let offset = viewport.absolute_offset().y;
    if search.discovery.is_some() || search.is_discovering {
        return Message::Search(SearchMessage::ResultsScrolled(offset));
    }
    let remaining =
        viewport.content_bounds().height - viewport.bounds().height - offset;
    Message::Search(SearchMessage::ResultsViewport {
        generation: search.generation,
        cursor: search.next_cursor.clone(),
        offset,
        near_end: remaining <= viewport.bounds().height * 0.75,
    })
}

/// An empty tab says nothing about a type the server hasn't looked up yet.
/// Offer a switch when it could help, without claiming matches we haven't seen.
pub(crate) fn empty_results(
    search: &SearchState,
    builder: bool,
) -> (&'static str, Option<(SearchMediaTab, &'static str)>) {
    if builder {
        return ("No picks yet. Try a broader description.", None);
    }
    if search.next_cursor.is_some() {
        return (
            "No matches on this page. Load more titles to keep looking.",
            None,
        );
    }
    let (empty, other, lookup, show) = match search.media_tab {
        SearchMediaTab::Movies => (
            "No matching movies",
            SearchMediaTab::Series,
            "Search series and episodes",
            "Show series matches",
        ),
        SearchMediaTab::Series => (
            "No matching series or episodes",
            SearchMediaTab::Movies,
            "Search movies",
            "Show movie matches",
        ),
    };
    match search.tab_result_count(other) {
        Some(0) => {
            ("No matches. Try a shorter title or a person’s name.", None)
        }
        Some(_) => (empty, Some((other, show))),
        None => (empty, Some((other, lookup))),
    }
}

fn builder(state: &State) -> bool {
    state.domains.ui.state.search_sessions.workspace.builder()
}

/// Whether the results belong to a draft.
fn has_draft(state: &State) -> bool {
    let search = &state.domains.search.state;
    builder(state) && (search.discovery.is_some() || search.is_discovering)
}

/// Whether it is a page of the main window, and not a window of its own or
/// laid over another page.
fn is_page(state: &State, detached: bool) -> bool {
    !detached
        && !state.interface_mode.is_tenfoot()
        && state.domains.search.state.presentation == SearchPresentation::Page
        && matches!(state.domains.ui.state.view, ViewState::Search(_))
}

fn page(state: &State, detached: bool, room: Size) -> Element<'_, Message> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let shelf = builder(state)
        .then(|| draft_view::shelf(state, kit.scale()))
        .flatten();
    // What may come and go has a place of its own, so that the rest keeps the
    // keyboard and stays where it was scrolled to.
    let content = column![
        strip(state, kit, detached, room.width),
        Column::new().push(summary(state, kit, room.width)),
        above(below(state, kit, detached, room), shelf),
    ];
    // A page of the main window shows the picture behind all of them.
    let paint = if is_page(state, detached) {
        Paint::none()
    } else {
        Paint::fill(tone::canvas())
    };
    container(surface(paint.text(kit.ink(Ink::Text)), content).fill())
        .id("search-desktop-panel")
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The input, the way out, and what can be done with all of it.
fn strip<'a>(
    state: &'a State,
    kit: &Kit,
    detached: bool,
    room: f32,
) -> Element<'a, Message> {
    let workspace = state.domains.ui.state.search_sessions.workspace;
    let leaves = |word: &'static str, sign| {
        action(kit, word)
            .only_icon(sign)
            .explained(format!("{word} · Esc"))
            .id("search-close-action")
            .on_press(Message::Ui(UiShellMessage::CloseSearch.into()))
    };
    let (back, close) = if is_page(state, detached) {
        (Some(leaves("Back", Icon::ArrowLeft)), None)
    } else {
        (None, Some(leaves("Close", Icon::X)))
    };
    let history = search_sessions::Message::History;
    let history = action(kit, workspace.history_title(true))
        .only_icon(Icon::History)
        .id("search-history-action")
        .on_press(Message::Ui(UiMessage::SearchSession(history)));
    let pop_out = action(kit, "Pop out")
        .only_icon(Icon::ExternalLink)
        .id("search-pop-out-action")
        .on_press(Message::Ui(UiShellMessage::PopOutSearch.into()));
    // The sign and the word on the button already say that it is a search.
    let named = workspace.builder() && room >= kit.px(760.0);
    let draft = &state.domains.ui.state.exploration;
    let start = workspace.builder()
        && draft.current.is_none()
        && draft.pending().is_none();
    bar(kit, if named { workspace.title() } else { "" })
        .back(back)
        .asks(query(state, kit, room))
        .action(start.then(|| submit(state, kit, room)))
        .action(history)
        .action((!detached).then_some(pop_out))
        .action((!start).then(|| submit(state, kit, room)))
        .action(close)
        .into()
}

/// Searches, builds a draft, or starts another one.
fn submit<'a>(
    state: &'a State,
    kit: &Kit,
    room: f32,
) -> action::Action<'a, Message> {
    let typed = !state.domains.search.state.query.trim().is_empty();
    let sends = |message| typed.then_some(Message::Search(message));
    let draft = &state.domains.ui.state.exploration;
    let (submit, sign) = if !builder(state) {
        let submit = action(kit, "Search")
            .lead()
            .explained("Search · Enter")
            .id("search-lookup-action")
            .on_press_maybe(sends(SearchMessage::ExecuteSearch));
        (submit, Icon::Search)
    } else if draft.pending().is_some() || draft.current.is_some() {
        // The draft itself leads now.
        let another = search_sessions::Message::New;
        let submit = action(kit, "New draft")
            .only_icon(Icon::Plus)
            .id("collection-build-action")
            .on_press(Message::Ui(UiMessage::SearchSession(another)));
        (submit, Icon::Plus)
    } else {
        let builds = sends(SearchMessage::Discover);
        let submit = action(kit, "Build")
            .explained("Build draft · Enter")
            .id("collection-build-action")
            .on_press_maybe(builds.filter(|_| draft.can_start()));
        // A build that stopped is tried again below.
        let submit = if draft.failed_leads() {
            submit
        } else {
            submit.lead()
        };
        (submit, Icon::ArrowRight)
    };
    if room < kit.px(670.0) {
        submit.only_icon(sign)
    } else {
        submit
    }
}

/// What is below: movies or series, or the picks of a draft.
fn summary<'a>(
    state: &'a State,
    kit: &Kit,
    room: f32,
) -> Option<Element<'a, Message>> {
    if builder(state) {
        let draft = &state.domains.ui.state.exploration;
        let saves = draft.journal.as_ref().is_some_and(|j| j.save.is_some());
        let shown = state.domains.search.state.discovery.is_some() && !saves;
        let picks = if draft.preview.is_some() {
            bar(kit, "Updated picks")
        } else {
            bar(kit, "Review picks")
        };
        let picks =
            match crate::domains::ui::channels::personal_root::returning_channel(
                state,
            ) {
                Some(channel) => {
                    picks.note(format!("For {channel} · Private collection"))
                }
                None => picks,
            };
        return shown.then(|| match status(state, kit, room) {
            Some(status) => picks.trail(status).into(),
            None => picks.into(),
        });
    }
    let tabs = catalog_search::tabs(state);
    let can_switch = tabs.is_none_or(|t| t.indexed || t.extra().count() > 1);
    let keys = (can_switch
        && room >= kit.px(if tabs.is_some() { 860. } else { 670. }))
    .then(|| -> Element<'a, Message> {
        let words = "Switch between result tabs";
        tip(kit, key_cap(kit, "Ctrl Tab"), words).into()
    });
    let trail = Row::new()
        .push(status(state, kit, room))
        .push(keys)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    Some(kinds(state, kit).trail(Element::from(trail)).into())
}

/// The available kinds of titles, and how many there are of each.
fn kinds<'a>(state: &'a State, kit: &Kit) -> bar::Tabs<'a, Message> {
    let search = &state.domains.search.state;
    let draft = &state.domains.ui.state.exploration;
    let more = catalog_search::tabs(state);
    let separate = more.is_some_and(|tabs| tabs.shows_results());
    let cells = [SearchMediaTab::Movies, SearchMediaTab::Series]
        .into_iter()
        .filter(|_| more.is_none_or(|t| t.indexed))
        .map(|tab| {
            let count = if builder(state) {
                Some(draft.alternative_count(tab))
            } else {
                search.tab_result_count(tab)
            };
            let one = cell(kit, tab.label())
                .selected(!separate && search.media_tab == tab)
                .id(tab_id(tab))
                .on_press(match more {
                    Some(all) if separate => {
                        all.select(catalog_search::Tab::Indexed(tab))
                    }
                    _ => Message::Search(SearchMessage::SetMediaTab(tab)),
                });
            match count {
                Some(count) => one.note(count.to_string(), Ink::Dim),
                None => one,
            }
        });
    let extra = more.into_iter().flat_map(|all| {
        all.extra().map(move |tab| {
            let cell = cell(kit, tab.label())
                .selected(all.selected == tab)
                .id(tab.id())
                .on_press(all.select(tab));
            if let Some(count) = all.count(state, tab) {
                cell.note(
                    if count == 24 {
                        "24+".to_owned()
                    } else {
                        count.to_string()
                    },
                    Ink::Dim,
                )
            } else {
                cell
            }
        })
    });
    tabs(kit, cells.chain(extra))
}

/// What is going on, or how much of all there is can be seen.
fn status<'a>(
    state: &'a State,
    kit: &Kit,
    room: f32,
) -> Option<Element<'a, Message>> {
    let search = &state.domains.search.state;
    let ui = &state.domains.ui.state;
    let words = |words: Cow<'a, str>| {
        label(kit, words).size(Type::Small).ink(Ink::Soft)
    };
    if catalog_search::selected(state).is_some() {
        return None;
    }
    let waits = if ui.search_sessions.detail_request.is_some() {
        Some("Loading title…")
    } else if builder(state) && ui.exploration.pending().is_some() {
        // The draft shows its own progress.
        return None;
    } else if builder(state) && search.is_discovering {
        Some("Building draft…")
    } else {
        search.is_searching.then_some("Searching…")
    };
    if let Some(waits) = waits {
        let line = row![working(kit), words(waits.into())]
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center);
        return Some(line.into());
    }
    if builder(state)
        && let Some(proposal) = &search.discovery
    {
        let seen = &proposal.coverage;
        let part = if seen.complete {
            ""
        } else {
            " · Partial scan"
        };
        let short = format!(
            "{} suggested · {} considered{part}",
            proposal.choices.len(),
            seen.candidate_works,
        );
        let whole = format!(
            "{} scanned · {} eligible · {} considered",
            seen.scanned_works, seen.eligible_works, seen.candidate_works,
        );
        let summary: Element<'_, Message> =
            if room >= kit.px(960.) && !state.interface_mode.is_tenfoot() {
                let mut items = vec![
                    fact(
                        Icon::Sparkles,
                        format!("{} suggested", proposal.choices.len()),
                    )
                    .primary(),
                    fact(
                        Icon::Layers,
                        format!("{} considered", seen.candidate_works),
                    ),
                ];
                if !seen.complete {
                    items.push(fact(Icon::FileScan, "Partial scan"));
                }
                facts(kit, items)
            } else {
                words(short.into()).into()
            };
        return Some(tip(kit, summary, whole).stop().into());
    }
    let (shown, all) = (search.loaded_groups, search.total_results);
    let count = if all > shown {
        format!("Showing {shown} of {all}")
    } else if all > 0 && search.tab_result_count(search.media_tab).is_none() {
        // A page that was restored from an older version has no count of each
        // kind.
        match all {
            1 => "1 match".to_owned(),
            all => format!("{all} matches"),
        }
    } else {
        return None;
    };
    Some(words(count.into()).into())
}

/// What did not work, and the way to try just that again.
pub(crate) fn problem(
    state: &State,
) -> Option<crate::domains::ui::feedback_ui::alerts::Alert> {
    use crate::domains::ui::feedback_ui::alerts::Alert;
    let search = &state.domains.search.state;
    if catalog_search::selected(state).is_some() {
        return None;
    }
    let why = search.error.as_deref()?;
    let (what, again) = match search.failed {
        Attempt::Open(title) => {
            ("The title did not open", opening(state, title))
        }
        Attempt::Save(title) => {
            let saves = CollectionSaveMessage::OpenFromSearch(title);
            ("The title was not saved", Some(Message::Ui(saves.into())))
        }
        // A draft says itself how it goes on.
        _ if builder(state) => ("The draft stopped", None),
        Attempt::Page => {
            let more = Message::Search(SearchMessage::LoadMore);
            ("The search stopped", Some(more))
        }
        Attempt::Search => {
            let typed = !search.query.trim().is_empty();
            let again = Message::Search(SearchMessage::ExecuteSearch);
            ("The search stopped", typed.then_some(again))
        }
    };
    let mut alert = Alert::new(what, why).about(search.generation);
    if search.background_request
        && matches!(search.failed, Attempt::Search | Attempt::Page)
    {
        alert = alert.quietly();
    }
    if let Some(again) = again {
        alert = alert.action("Try again", "search-retry-action", again);
    }
    Some(alert)
}

/// Opens one of the titles, as "Details" on its card does.
fn opening(state: &State, title: MediaID) -> Option<Message> {
    let shown = search_surface::shown(state);
    let mut found = shown.filter_map(|(_, one)| one.media_ref.as_ref());
    let media = found.find(|media| media.media_id() == title)?;
    Some(Message::Search(SearchMessage::SelectResult(media.clone())))
}

/// How the cards share the room.
struct Grid {
    columns: usize,
    card: Size,
    gap: f32,
    sideways: bool,
}

impl Grid {
    fn new(kit: &Kit, room: Size, broad: bool) -> Self {
        let gap = kit.px(16.0).min(room.width * 0.04).round();
        let around = kit.px(space::EDGE) + kit.px(BESIDE);
        let width = (room.width - around).max(1.0);
        // A low page puts the artwork beside the words. A higher one mirrors
        // it below them, which needs less width.
        let sideways = room.height < kit.px(750.0) && width > kit.px(1000.0);
        let least = kit.px(if sideways {
            1000.0
        } else if broad {
            600.0
        } else {
            480.0
        });
        let columns = ((width + gap) / (least + gap)).floor().max(1.0);
        // Each card begins at a whole pixel. Its picture would cover the line
        // around it otherwise.
        let card = ((width - gap * (columns - 1.0)) / columns).floor();
        Self {
            columns: columns as usize,
            card: Size::new(card, room.height),
            gap,
            sideways,
        }
    }

    /// Lines that belong together, with a gap below each. Without any it takes
    /// no room, but it keeps its place among the others.
    fn part<'a>(
        &self,
        lines: Vec<Element<'a, Message>>,
    ) -> Column<'a, Message> {
        let below = if lines.is_empty() { 0.0 } else { self.gap };
        Column::with_children(lines)
            .spacing(self.gap)
            .padding(Padding::ZERO.bottom(below))
    }

    fn row<'a>(&self) -> Row<'a, Message> {
        Row::new().spacing(self.gap)
    }
}

/// The titles, and beside them the form that turns the picks of a draft into
/// a collection. They keep their place and the keyboard when it comes and
/// goes.
fn below<'a>(
    state: &'a State,
    kit: &Kit,
    detached: bool,
    room: Size,
) -> Element<'a, Message> {
    let (kit, page) = (*kit, room.height);
    let titles = responsive(move |room| {
        // The cards keep their height when the bar below the page grows.
        titles(state, &kit, detached, Size::new(room.width, page))
    });
    let draft = &state.domains.ui.state.exploration;
    let refines = draft.journal.as_ref().is_some_and(|j| j.draft.is_some());
    // What should change is asked above the picks.
    let form = (builder(state) && !refines)
        .then(|| draft_view::inspector(state, kit.scale()))
        .flatten();
    let room = Room::new(&kit, room);
    // Without room for a seam, a form that was pushed shut is not there.
    let hidden = room.sheet && draft_view::hides_save(state);
    let (panes, seam) = (&state.domains.settings.panes, SAVE_SEAM);
    let Some(form) = form.filter(|_| !hidden) else {
        let nothing = Space::new();
        return split(&kit, seam, panes, titles, nothing).alone(true).into();
    };
    let split = split(&kit, seam, panes, titles, form);
    if room.sheet {
        let width = sheet_width(&kit, room, seam, panes);
        let close = exploration::Message::CloseSave;
        return split.sheet(width, exploration::message(close)).into();
    }
    let moved =
        |change| exploration::message(exploration::Message::Pane(change));
    split.second().raised().on_change(moved).into()
}

/// Everything that scrolls: what is said about a draft, and the cards.
fn titles<'a>(
    state: &'a State,
    kit: &Kit,
    detached: bool,
    room: Size,
) -> Element<'a, Message> {
    let search = &state.domains.search.state;
    // A kind of titles has the same cards on every page. Series list their
    // episodes, and picks their reasons.
    let broad = has_draft(state) || search.media_tab == SearchMediaTab::Series;
    let grid = &Grid::new(kit, room, broad);
    let other = catalog_search::selected(state);
    let feed = catalog_search::feed_id(state);
    let content = if let Some(matches) =
        crate::domains::ui::catalog::search_results(state)
    {
        column![matches]
    } else {
        column![
            container(about(state, kit, grid)).id(ABOUT_DRAFT),
            grid.part(found(state, kit, grid)),
            considered(state, kit, grid),
            grid.part(rest(state, kit)),
        ]
    }
    .padding(Padding {
        top: grid.gap,
        right: kit.px(BESIDE),
        bottom: 0.0,
        left: kit.px(space::EDGE),
    });
    scroll(kit, content)
        .id(viewport::results_id(state, detached))
        .on_scroll(move |viewport| match other {
            Some(tab) => {
                tab.scroll(feed, detached, viewport.absolute_offset().y)
            }
            None => results_scrolled(search, viewport),
        })
        .into()
}

/// How a draft was understood, and what can be changed about it. Each part
/// keeps its place while the others come and go, and with it the keyboard.
fn about<'a>(state: &'a State, kit: &Kit, grid: &Grid) -> Column<'a, Message> {
    if !builder(state) {
        return Column::new();
    }
    let scale = kit.scale();
    let review = if has_draft(state) {
        draft_view::inline_review(state, scale)
    } else {
        draft_view::interpretation(state, scale)
    };
    let parts = [
        draft_view::status(state, scale),
        draft_view::controls(state, scale),
        review,
        requirements(state, kit),
    ];
    let parts = parts.map(|part| grid.part(part.into_iter().collect()));
    Column::with_children(parts.map(Element::from))
}

/// What a title must have to be picked at all.
fn requirements<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, Message>> {
    let proposal = state.domains.search.state.discovery.as_ref()?;
    let understood = proposal.eligibility.as_ref()?;
    if !matches!(understood.version, 1 | 2) {
        return None;
    }
    let filters = ferrex_player_search::types::describe_discovery_filters(
        &understood.filters,
    );
    if filters.is_empty() {
        return None;
    }
    let words = row![
        icon(kit, Icon::ListFilter).ink(Ink::Dim),
        prose(kit, filters.join(" · "), Type::Body, Ink::Soft)
            .width(Length::Fill),
    ]
    .spacing(kit.px(space::SMALL));
    let source = understood.recognized_clauses.join(" · ");
    let words = tip(kit, words, source).stop();
    let words = container(words).id("search-effective-requirements");
    Some(words.into())
}

/// The titles that were found or picked, or a word when there are none.
fn found<'a>(
    state: &'a State,
    kit: &Kit,
    grid: &Grid,
) -> Vec<Element<'a, Message>> {
    let search = &state.domains.search.state;
    let draft = has_draft(state);
    let mut lines = Vec::new();
    if finds_nothing(state) {
        lines.push(nothing(state, kit, grid.card.height));
    }
    // An episode stays with its series, and keeps the place among all results
    // by which the keyboard and the page find it.
    let mut groups = Vec::new();
    let mut start = 0;
    while start < search.results.len() {
        let group = &search.results[start].group_id;
        let episodes = search.results[start + 1..].iter().take_while(|one| {
            !draft && one.is_episode_match && one.group_id == *group
        });
        let end = start + 1 + episodes.count();
        if search.visible_result(&search.results[start]) {
            groups.push(start..end);
        }
        start = end;
    }
    let section = |place: usize| {
        search.results[place]
            .search_match
            .map(|matched| matched.section)
    };
    for groups in groups.chunk_by(|a, b| section(a.start) == section(b.start)) {
        if !draft && let Some(section) = section(groups[0].start) {
            let name = label(kit, section.label()).size(Type::Heading);
            lines.push(name.strong().ink(Ink::Soft).into());
        }
        for line in groups.chunks(grid.columns) {
            let cards = line.iter().map(|places| -> Element<'a, Message> {
                let card = Card {
                    result: &search.results[places.start],
                    places: places.clone(),
                    considered: None,
                    draft,
                    sideways: grid.sideways,
                    room: grid.card,
                };
                container(card.view(state))
                    .width(grid.card.width)
                    .id(result_id(places.start))
                    .into()
            });
            lines.push(grid.row().extend(cards).into());
        }
    }
    lines
}

/// Whether there is an answer, and it is empty. A draft that ended without
/// one says nothing about the library.
fn finds_nothing(state: &State) -> bool {
    let search = &state.domains.search.state;
    let draft = &state.domains.ui.state.exploration;
    let answered = !builder(state)
        || (search.discovery.is_some()
            && !draft.loading
            && !draft.blocked
            && draft.error.is_none());
    answered
        && search.visible_result_indices().is_empty()
        && !search.query.trim().is_empty()
        && !search.is_searching
        && !search.is_discovering
        && search.error.is_none()
}

/// Says that nothing was found, and what may help.
fn nothing<'a>(state: &'a State, kit: &Kit, room: f32) -> Element<'a, Message> {
    let search = &state.domains.search.state;
    let (words, other) = empty_results(search, builder(state));
    let (title, more) = words.split_once(". ").unwrap_or((words, ""));
    let other = other.map(|(tab, word)| {
        action(kit, word)
            .id("search-empty-switch")
            .on_press(Message::Search(SearchMessage::SetMediaTab(tab)))
    });
    let sign = if builder(state) {
        Icon::Sparkles
    } else {
        Icon::Search
    };
    let nothing = empty(kit, sign, title, more).action(other);
    container(nothing)
        .id("search-empty-results")
        .width(Length::Fill)
        .height((room * 0.6).max(kit.px(260.0)).round())
        .into()
}

/// The titles that a draft considered and did not pick. The way to the other
/// pages keeps its place, and with it the keyboard, however many titles each
/// of them has.
fn considered<'a>(
    state: &'a State,
    kit: &Kit,
    grid: &Grid,
) -> Column<'a, Message> {
    let head = builder(state)
        .then(|| draft_view::considered(state, kit.scale()))
        .flatten();
    let Some(head) = head else {
        return Column::new();
    };
    let draft = &state.domains.ui.state.exploration;
    let paged = draft.displayed_considered_page().is_some();
    let kinds = paged.then(|| Element::from(kinds(state, kit)));
    let mut lines: Vec<Element<'a, Message>> = Vec::new();
    let tab = state.domains.search.state.media_tab;
    let titles: Vec<_> = draft
        .displayed_considered_results()
        .iter()
        .filter(|(id, _)| {
            !draft.displayed_considered_excludes(*id)
                && SearchMediaTab::for_id(*id) == tab
        })
        .collect();
    for line in titles.chunks(grid.columns) {
        let cards = line.iter().map(|(id, result)| -> Element<'a, Message> {
            let card = Card {
                result,
                places: 0..1,
                considered: Some(*id),
                draft: true,
                sideways: grid.sideways,
                room: grid.card,
            };
            container(card.view(state))
                .width(grid.card.width)
                .id(considered_id(*id))
                .into()
        });
        lines.push(grid.row().extend(cards).into());
    }
    let ways = draft_view::considered_navigation(state, kit.scale());
    let parts = [
        vec![head],
        kinds.into_iter().collect(),
        lines,
        ways.into_iter().collect(),
    ];
    let parts = parts.map(|part| grid.part(part));
    Column::with_children(parts.map(Element::from))
}

/// The way to more titles, and what has to be said about a draft.
fn rest<'a>(state: &'a State, kit: &Kit) -> Vec<Element<'a, Message>> {
    let search = &state.domains.search.state;
    let mut lines = Vec::new();
    if search.next_cursor.is_some() {
        let (sign, word) = if search.is_searching {
            (Icon::ArrowDown, "Loading…")
        } else if search.lacks_page() {
            (Icon::RefreshCw, "Retry more titles")
        } else {
            (Icon::ArrowDown, "Load more titles")
        };
        let more = action(kit, word)
            .bare()
            .icon(sign)
            .id("search-load-more")
            .busy(search.is_searching)
            .on_press(Message::Search(SearchMessage::LoadMore));
        lines.push(more.into());
    }
    lines
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tenfoot_input_tests {
    use super::*;
    use crate::domains::ui::{
        collection_save::CollectionSaveMessage, shell_ui::remote_scope,
    };
    use ferrex_core::player_prelude::{MediaID, MovieID};
    use iced::{
        Event,
        keyboard::{
            self, Key,
            key::{Code, Named, Physical},
        },
        widget::column,
    };

    #[tokio::test]
    async fn focused_save_and_keep_each_receive_one_enter_without_selecting_old_result()
     {
        let media = MediaID::Movie(MovieID(uuid::Uuid::from_u128(891)));
        for keep in [false, true] {
            let mut state = State::new("http://127.0.0.1:9".into());
            state.interface_mode = crate::state::InterfaceMode::TenFoot;
            state.domains.search.state.escape_pending = true;
            state.domains.search.state.selected_index = Some(0);
            let save = Message::Ui(
                CollectionSaveMessage::OpenFromSearch(media).into(),
            );
            let keep_event = Message::Ui(UiMessage::Exploration(
                crate::domains::ui::exploration::Message::Keep(media),
            ));
            let kit = &state.domains.ui.state.size_provider.kit();
            let content = column![
                action(kit, "Save").id("focused-test-save").on_press(save),
                action(kit, "Keep")
                    .id("focused-test-keep")
                    .on_press(keep_event),
            ]
            .into();
            let scoped = super::super::search_dropdown::scroll_only_scope(
                &state, content,
            );
            let scoped = remote_scope::scope(
                &state,
                scoped,
                "focused-enter-test".into(),
                Some(iced::widget::Id::from(if keep {
                    "focused-test-keep"
                } else {
                    "focused-test-save"
                })),
                true,
            );
            let mut ui = iced_test::Simulator::new(scoped);
            assert_eq!(ui.tap_key(Named::Enter), iced::event::Status::Captured);
            ui.simulate([Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Enter),
                modified_key: Key::Named(Named::Enter),
                physical_key: Physical::Code(Code::Enter),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::default(),
                text: None,
                repeat: true,
            })]);
            let actions = ui
                .into_messages()
                .filter(|message| {
                    matches!(
                        message,
                        Message::Ui(
                            UiMessage::CollectionSave(_)
                                | UiMessage::Exploration(_)
                        ) | Message::Search(SearchMessage::SelectCurrent)
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(
                actions.len(),
                1,
                "Enter and repeat must not dispatch a stale selected result or a duplicate action"
            );
            if keep {
                assert!(
                    matches!(&actions[0],Message::Ui(UiMessage::Exploration(crate::domains::ui::exploration::Message::Keep(id))) if *id==media)
                );
            } else {
                assert!(
                    matches!(&actions[0],Message::Ui(UiMessage::CollectionSave(CollectionSaveMessage::OpenFromSearch(id))) if *id==media)
                );
            }
        }
    }
}
