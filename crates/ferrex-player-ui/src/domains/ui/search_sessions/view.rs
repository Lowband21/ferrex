//! Where a search or a draft starts: what is typed, what can be tried, and what
//! was looked for before. The whole history has the same rows on its own page.
use super::{
    Focus, Message as Session, PAGE_SIZE, Route, history::Summary, input,
    message,
};
use crate::domains::ui::views::components::metadata::{
    explanation, fact, facts,
};
use crate::{
    common::messages::DomainMessage,
    domains::{
        search::SearchMessage,
        ui::{
            exploration,
            types::ViewState,
            views::components::{search_dropdown, search_workspace},
        },
    },
    state::State,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, actions, attention, bar, dialog, empty, ends,
    field, height, icon, label,
    notice::working,
    over,
    paint::{Paint, Side},
    prose, ruled, scroll, space, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{self, Column, Row, column, container, responsive, row},
};

pub(crate) const IDEAS: [&str; 3] = [
    "Quiet mysteries set by the sea",
    "Fast, funny movies for a Friday night",
    "Short series about people starting over",
];

/// Whether the whole history is shown, and not only its newest rows.
fn full(state: &State) -> bool {
    matches!(
        state.domains.ui.state.view,
        ViewState::Search(Route::History)
    )
}

fn rows(state: &State) -> impl Iterator<Item = &Summary> {
    let s = &state.domains.ui.state.search_sessions;
    let (start, count) = if full(state) {
        (s.page() * PAGE_SIZE, PAGE_SIZE)
    } else {
        (0, 5)
    };
    s.visible_rows().skip(start).take(count)
}

fn examples(state: &State) -> bool {
    !full(state)
        && state.domains.ui.state.search_sessions.workspace.builder()
        && state.domains.search.state.query.is_empty()
}

/// Whether what is typed can be sent.
fn ready(state: &State) -> bool {
    !state.domains.search.state.query.trim().is_empty()
        && super::editor_submit(state).is_some()
}

/// What Tab walks through. The input comes first, because the page is about
/// what is typed there.
pub(super) fn focus_order(
    state: &State,
    controls: &[widget::Id],
) -> Vec<Focus> {
    let s = &state.domains.ui.state.search_sessions;
    if s.confirm_clear {
        return vec![Focus::Cancel, Focus::Confirm];
    }
    if let Some(rename) = &s.rename {
        let mut order = vec![Focus::RenameQuery, Focus::RenameCancel];
        if !rename.saving && !rename.draft.trim().is_empty() {
            order.push(Focus::RenameSave);
        }
        return order;
    }
    let full = full(state);
    let builder = s.workspace.builder();
    let mut items = if full {
        vec![Focus::Back, Focus::New]
    } else {
        vec![Focus::Query, Focus::Back]
    };
    if full && s.can_clear() {
        items.push(Focus::Clear);
    } else if !full && ready(state) {
        items.push(if builder {
            Focus::Discover
        } else {
            Focus::Lookup
        });
    }
    if s.history_problem().is_some() && !s.loading {
        items.push(Focus::Retry);
    }
    if !full && builder {
        items.extend(controls.iter().cloned().map(Focus::BuilderControl));
    }
    if examples(state) {
        items.extend((0..IDEAS.len()).map(Focus::Example));
    }
    for entry in rows(state) {
        items.push(Focus::Open(entry.id));
        if full {
            items.push(Focus::Rename(entry.id));
        }
        if !entry.pending() {
            items.push(Focus::Delete(entry.id));
        }
    }
    if full {
        if s.page() > 0 {
            items.push(Focus::Previous);
        }
        if (s.page() + 1) * PAGE_SIZE < s.row_count() {
            items.push(Focus::Next);
        }
    } else if s.row_count() > 0 {
        items.push(Focus::History);
    }
    items
}

pub(super) fn activation(f: &Focus) -> Option<DomainMessage> {
    Some(match f {
        Focus::Query | Focus::RenameQuery | Focus::BuilderControl(_) => {
            return None;
        }
        Focus::New => message(Session::New),
        Focus::Example(index) => DomainMessage::Search(
            SearchMessage::UpdateQuery(IDEAS.get(*index)?.to_string()),
        ),
        Focus::Lookup => DomainMessage::Search(SearchMessage::ExecuteSearch),
        Focus::Discover => DomainMessage::Search(SearchMessage::Discover),
        Focus::Back => message(Session::Back),
        Focus::Open(id) => message(Session::Resume(*id)),
        Focus::Delete(id) => message(Session::Delete(*id)),
        Focus::Rename(id) => message(Session::Rename(*id)),
        Focus::RenameSave => message(Session::RenameSave),
        Focus::RenameCancel => message(Session::RenameCancel),
        Focus::Retry => message(Session::Retry),
        Focus::History => message(Session::History),
        Focus::Clear => message(Session::AskClear),
        Focus::Cancel => message(Session::CancelClear),
        Focus::Confirm => message(Session::Clear),
        Focus::Previous | Focus::Next => return None,
    })
}

pub fn view(state: &State) -> Element<'_, DomainMessage> {
    let s = &state.domains.ui.state.search_sessions;
    let answered = matches!(
        state.domains.ui.state.view,
        ViewState::Search(Route::Results(id)) if id == s.active
    );
    if answered && !s.loading {
        let results = search_workspace::view(state, false);
        return search_dropdown::desktop_scope(state, results);
    }
    responsive(move |room| page(state, room)).into()
}

fn page(state: &State, room: Size) -> Element<'_, DomainMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let (top, sheets) = if full(state) {
        (above_history(state, kit, room.width), history(state, kit))
    } else {
        (above_entry(state, kit, room.width), start(state, kit))
    };
    let side = kit.px(space::WIDE);
    let gap = if room.width < kit.px(680.0) {
        side
    } else {
        (room.height * 0.075).min(kit.px(64.0)).round()
    };
    let sheets = container(sheets)
        .width(Length::Fill)
        .max_width(kit.px(760.0));
    let sheets = container(sheets).center_x(Length::Fill).padding(Padding {
        top: gap,
        right: side,
        bottom: side,
        left: side,
    });
    let below = scroll(kit, sheets)
        .id("history-scroll")
        .height(Length::Fill);
    // The list keeps its place when a problem comes or goes.
    let page = column![top, Column::new().push(problem(state, kit)), below]
        .height(Length::Fill);
    input::scope(over(page, question(state, kit)), state)
}

/// A channel starts discovery as soon as the new journal is loaded. Its
/// provisional title count isn't the one that will be sent.
fn preparing_picks(state: &State) -> bool {
    state.domains.ui.state.exploration.loading
        && crate::domains::ui::channels::personal_root::returning_channel(state)
            .is_some()
}

/// The input that all of this is about, the way back, and the way on.
fn above_entry<'a>(
    state: &'a State,
    kit: &Kit,
    room: f32,
) -> Element<'a, DomainMessage> {
    let workspace = state.domains.ui.state.search_sessions.workspace;
    let (focus, word, sign) = if workspace.builder() {
        (Focus::Discover, "Build", Icon::ArrowRight)
    } else {
        (Focus::Lookup, "Search", Icon::Search)
    };
    let sends = ready(state).then(|| DomainMessage::Search(workspace.submit()));
    let submit = action(kit, word)
        .lead()
        .id(focus.id())
        .on_press_maybe(sends);
    let submit = if workspace.builder() {
        submit
            .busy(preparing_picks(state))
            .explained("Build draft · Enter")
    } else {
        submit
    };
    let submit = if room < kit.px(425.0) {
        submit.only_icon(sign)
    } else {
        submit
    };
    bar(kit, "")
        .back(back(kit))
        .asks(search_workspace::query(state, kit, room))
        .action(submit)
        .into()
}

fn back<'a>(kit: &Kit) -> action::Action<'a, DomainMessage> {
    action(kit, "Back")
        .only_icon(Icon::ArrowLeft)
        .explained("Back · Esc")
        .id(Focus::Back.id())
        .on_press(message(Session::Back))
}

/// The name of the whole history, and what can be done with all of it.
fn above_history<'a>(
    state: &'a State,
    kit: &Kit,
    room: f32,
) -> Element<'a, DomainMessage> {
    let s = &state.domains.ui.state.search_sessions;
    let new = action(kit, s.workspace.new_label())
        .id(Focus::New.id())
        .on_press(message(Session::New));
    let clear = action(kit, "Clear history")
        .danger()
        .id(Focus::Clear.id())
        .on_press(message(Session::AskClear));
    let (new, clear) = if room < kit.px(560.0) {
        (new.only_icon(Icon::Plus), clear.only_icon(Icon::Trash2))
    } else {
        (new, clear)
    };
    bar(kit, s.workspace.history_title(true))
        .tall()
        .back(back(kit))
        .action(new)
        .action(s.can_clear().then_some(clear))
        .into()
}

/// What did not work, and the way on from there.
fn problem<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let s = &state.domains.ui.state.search_sessions;
    if s.rename.is_some() && s.restore_failure.is_none() {
        // The question says itself why the name was not saved.
        return None;
    }
    let why = s.history_problem()?;
    let what = match (&s.restore_failure, s.workspace.builder()) {
        (None, _) => "There is a problem with the history",
        (Some(_), true) => "The draft did not open",
        (Some(_), false) => "The search did not open",
    };
    let again = action(kit, s.retry_label())
        .id(Focus::Retry.id())
        .on_press_maybe((!s.loading).then(|| message(Session::Retry)));
    Some(attention(kit, what, why).action(again).into())
}

/// What belongs together, on a surface of its own.
pub(crate) fn sheet<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
) -> Element<'a, DomainMessage> {
    surface(Paint::fill(tone::PANEL), content)
        .width(Length::Fill)
        .padding(1.0)
        .outline(tone::SEAM_STRONG)
        .into()
}

/// What is being fetched, if anything.
fn waits<'a>(state: &State, kit: &Kit) -> Option<Element<'a, DomainMessage>> {
    let s = &state.domains.ui.state.search_sessions;
    s.loading.then(|| {
        let words = label(kit, s.history_loading_label())
            .size(Type::Small)
            .ink(Ink::Soft);
        row![working(kit), words]
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
            .into()
    })
}

/// What this page is for, what it starts with, and the newest rows.
fn start<'a>(state: &'a State, kit: &Kit) -> Element<'a, DomainMessage> {
    let s = &state.domains.ui.state.search_sessions;
    let builder = s.workspace.builder();
    let preparing = builder && preparing_picks(state);
    let (title, words) = if preparing {
        ("Build a collection", "Getting your picks ready…")
    } else if builder {
        (
            "Build a collection",
            "Describe a theme, then review the picks from your library.",
        )
    } else {
        (
            "Search your library",
            "Enter a title or a person’s name. Choose Series in the results \
             to find episodes.",
        )
    };
    let title = label(kit, title)
        .size(Type::Statement)
        .strong()
        .lines(2)
        .fill();
    let channel =
        crate::domains::ui::channels::personal_root::returning_channel(state);
    let mut about = column![title].spacing(kit.px(space::SMALL));
    if builder && !state.interface_mode.is_tenfoot() {
        let mut details = Vec::new();
        if let Some(name) = channel {
            details
                .push(fact(Icon::MonitorPlay, format!("For {name}")).primary());
            details.push(fact(Icon::Lock, "Private collection"));
        }
        details.push(fact(Icon::EyeOff, "Watch history is excluded."));
        about = about
            .push(explanation(kit, words))
            .push(facts(kit, details));
    } else {
        about = about.push(prose(kit, words, Type::Body, Ink::Soft));
        if builder {
            about = about.push(prose(
                kit,
                "Watch history is excluded.",
                Type::Small,
                Ink::Dim,
            ));
        }
    }
    let mut sheets = column![about].spacing(kit.px(space::WIDE));
    if builder {
        let draft = &state.domains.ui.state.exploration;
        let stopped = draft.blocked
            || draft.quarantined.is_some()
            || draft.error.is_some();
        let status = stopped
            .then(|| exploration::view::status(state, kit.scale()))
            .flatten();
        if !preparing {
            sheets =
                sheets.push(exploration::view::controls(state, kit.scale()));
        }
        sheets = sheets.push(status);
    }
    if examples(state) {
        sheets = sheets.push(ideas(kit));
    }
    if s.row_count() == 0 {
        return sheets.push(waits(state, kit)).into();
    }
    let head = bar(kit, s.workspace.history_title(false));
    let head = match waits(state, kit) {
        Some(words) => head.trail(words),
        None => head,
    };
    let newest = rows(state).enumerate();
    let newest = newest.map(|(at, entry)| past(kit, entry, at == 0, false));
    let all = if builder {
        "All drafts"
    } else {
        "All searches"
    };
    let all = row![
        label(kit, all).ink(Ink::Soft).fill(),
        icon(kit, Icon::ChevronRight).ink(Ink::Dim),
    ]
    .align_y(Alignment::Center);
    let all = ruled(kit, all)
        .id(Focus::History.id())
        .on_press_maybe(activation(&Focus::History));
    sheets
        .push(sheet(column![head].extend(newest).push(all)))
        .into()
}

/// Ideas to start with. A press puts one into the input.
fn ideas<'a>(kit: &Kit) -> Element<'a, DomainMessage> {
    let lines = IDEAS.into_iter().enumerate().map(|(at, idea)| {
        let focus = Focus::Example(at);
        let words = row![
            label(kit, idea).fill(),
            icon(kit, Icon::ArrowUpLeft).ink(Ink::Dim),
        ]
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
        let line = ruled(kit, words)
            .id(focus.id())
            .on_press_maybe(activation(&focus));
        let line = if at == 0 { line.first() } else { line };
        line.into()
    });
    sheet(column![bar(kit, "Try an idea")].extend(lines))
}

/// One page of the whole history.
fn history<'a>(state: &'a State, kit: &Kit) -> Element<'a, DomainMessage> {
    let s = &state.domains.ui.state.search_sessions;
    let count = s.row_count();
    let waits = waits(state, kit);
    if count == 0 {
        if let Some(waits) = waits {
            return waits;
        }
        let words = if s.workspace.builder() {
            "The ideas you build from are listed here."
        } else {
            "What you search for is listed here."
        };
        let title = s.workspace.empty().trim_end_matches('.');
        let nothing = empty(kit, Icon::History, title, words);
        return sheet(container(nothing).height(kit.px(260.0)));
    }
    let entries = rows(state).enumerate();
    let entries = entries.map(|(at, entry)| past(kit, entry, at == 0, true));
    let list = Column::new()
        .extend(entries)
        .push((count > PAGE_SIZE).then(|| turn(kit, s.page(), count)));
    Column::new()
        .push(waits)
        .push(sheet(list))
        .spacing(kit.px(space::GAP))
        .into()
}

/// The way to newer and older rows.
fn turn<'a>(
    kit: &Kit,
    page: usize,
    count: usize,
) -> Element<'a, DomainMessage> {
    let pages = count.div_ceil(PAGE_SIZE);
    let words = label(kit, format!("Page {} of {pages}", page + 1))
        .size(Type::Small)
        .ink(Ink::Dim);
    let step = |focus: Focus, word: &'static str, sign, to: Option<usize>| {
        action(kit, word)
            .only_icon(sign)
            .id(focus.id())
            .on_press_maybe(to.map(|to| message(Session::Page(to))))
    };
    let newer = page.checked_sub(1);
    let older = Some(page + 1).filter(|next| *next < pages);
    let steps = actions(
        kit,
        [
            step(Focus::Previous, "Previous page", Icon::ChevronLeft, newer),
            step(Focus::Next, "Next page", Icon::ChevronRight, older),
        ],
    );
    surface(Paint::none(), ends(words, steps))
        .width(Length::Fill)
        .padding(kit.pad(space::SMALL, space::EDGE))
        .edge(Side::Top, tone::SEAM)
        .into()
}

/// What somebody looked for, and beside it what can be done with it.
fn past<'a>(
    kit: &Kit,
    entry: &'a Summary,
    first: bool,
    full: bool,
) -> Element<'a, DomainMessage> {
    let name = entry.label();
    let delete = format!("Delete {name} from history");
    let when = chrono::DateTime::from_timestamp_millis(entry.timestamp());
    let when = when.map(|at| {
        let at = at.with_timezone(&chrono::Local);
        let at = at.format("%b %-d · %-I:%M %p").to_string();
        label(kit, at).size(Type::Small).ink(Ink::Dim)
    });
    let pending = entry
        .pending()
        .then(|| label(kit, "Check status").size(Type::Small).ink(Ink::Live));
    let words = Row::new()
        .push(label(kit, name).fill())
        .push(pending)
        .push(when)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let open = Focus::Open(entry.id);
    let open = ruled(kit, words)
        .first()
        .id(open.id())
        .on_press_maybe(activation(&open));
    let step = |focus: Focus, word: &'static str, sign| {
        action(kit, word)
            .quiet()
            .only_icon(sign)
            .id(focus.id())
            .on_press_maybe(activation(&focus))
    };
    // The action beside it deletes without a question.
    let apart = Padding::ZERO.right(kit.px(space::GAP));
    let rename = full.then(|| {
        let focus = Focus::Rename(entry.id);
        let rename = step(focus, "Rename on this device", Icon::Pencil);
        container(rename).padding(apart)
    });
    let delete = (!entry.pending()).then(|| {
        let focus = Focus::Delete(entry.id);
        step(focus, "Delete from history", Icon::X).named(delete)
    });
    // Without it the date still stands below the others.
    let delete =
        container(Row::new().push(delete)).width(kit.px(height::CONTROL));
    let line = Row::new()
        .push(open)
        .push(rename)
        .push(delete)
        .align_y(Alignment::Center);
    let line = surface(Paint::none(), line)
        .width(Length::Fill)
        .at_least(kit.px(height::ROW))
        .padding(Padding {
            top: if first { 0.0 } else { 1.0 },
            right: kit.px(space::SMALL),
            ..Padding::ZERO
        });
    if first {
        line.into()
    } else {
        line.edge(Side::Top, tone::SEAM).into()
    }
}

/// What has to be answered first, if anything.
fn question<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<dialog::Dialog<'a, DomainMessage>> {
    let s = &state.domains.ui.state.search_sessions;
    let answer =
        |word: &'static str, focus: Focus| action(kit, word).id(focus.id());
    if let Some(rename) = &s.rename {
        let hint = if s.workspace.builder() {
            "Draft name"
        } else {
            "Search name"
        };
        let name = field::text(kit, &rename.draft)
            .id("history-rename-input")
            .placeholder(hint)
            .on_input(|name| message(Session::RenameDraft(name)))
            .on_submit(message(Session::RenameSave));
        let save = (!rename.draft.trim().is_empty())
            .then(|| message(Session::RenameSave));
        let cancel = message(Session::RenameCancel);
        let ask = dialog(kit, "Name on this device", cancel.clone())
            .push(name)
            .problem(s.error.as_deref())
            .action(answer("Cancel", Focus::RenameCancel).on_press(cancel))
            .action(
                answer("Save name", Focus::RenameSave)
                    .lead()
                    .busy(rename.saving)
                    .on_press_maybe(save),
            );
        return Some(ask);
    }
    s.confirm_clear.then(|| {
        let cancel = message(Session::CancelClear);
        dialog(kit, s.workspace.confirmation(), cancel.clone())
            .cancels_beside()
            .say(s.workspace.clear_detail())
            .action(answer("Cancel", Focus::Cancel).on_press(cancel))
            .action(
                answer("Clear history", Focus::Confirm)
                    .danger()
                    .on_press(message(Session::Clear)),
            )
    })
}
