//! What a source offers, and what to do with a single title.

use super::{lost, title, which, within};
use crate::{
    pages::{
        Parts, ink, known, offered,
        review::{ANOTHER, another, other},
    },
    window::Window,
};
use ferrex_console::{
    clock::count,
    desk::{Message, Subject, Tab},
    origins::{Offer, Only},
    review::NOTHING,
    sources::{catalogue::Action, identity::WHICH, rules::heading},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type, action, bar, choice, empty, field, footer,
    label, loading,
    paint::{Paint, Side},
    panel, prose, scroll, segments, space, surface,
    table::{column as wide, table},
    tone,
    workbench::inspector_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row},
};

const DETAILS: Seam = inspector_seam("sources.title");

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    let catalogue = &desk.console.sources.catalogue;
    let more = catalogue.has_more().then(|| {
        let more = action(kit, "Show more")
            .busy(catalogue.is_waiting())
            .on_press(Message::Catalogue(Action::More));
        footer(kit, [more])
    });
    let main = Column::new()
        .push(filters(desk, kit))
        .push(titles(desk, kit))
        .push(more);
    let chosen = match &desk.subject {
        Some(Subject::Offer(id)) => catalogue.offer(*id),
        _ => None,
    };
    Parts::new(panel(main))
        .inspector(DETAILS, chosen.map(|one| explained(desk, kit, one)))
}

fn filters<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let catalogue = &sources.catalogue;
    let series = catalogue.has_series();
    let act = Message::Catalogue;
    let kinds = [false, true].map(|one| (one, heading(one)));
    let kinds = segments(kit, kinds, &series, move |series| {
        act(Action::Series(series))
    });
    let sections = sources.sections(series).map(|one| {
        let titles = count(one.titles.unsigned_abs());
        (Some(one.key.clone()), format!("{} ({titles})", one.name))
    });
    let sections =
        std::iter::once((None, "All sections".to_owned())).chain(sections);
    let section = catalogue.section().map(str::to_owned);
    let sections = choice(kit, sections, Some(&section), move |section| {
        act(Action::Section(section))
    });
    let states = Only::ALL.map(|one| (Some(one), one.title()));
    let states = std::iter::once((None, "All titles")).chain(states);
    let states = choice(kit, states, Some(&catalogue.only()), move |only| {
        act(Action::Only(only))
    });
    let find = field::text(kit, catalogue.words())
        .icon(Icon::Search)
        .placeholder("Words in a title")
        .id("catalogue:find")
        .width(kit.px(200.0))
        .on_input(move |text| act(Action::Find(text)));
    // They go on in the next line where there is little room.
    let line = Row::new()
        .push(which(desk, kit, Tab::Catalogue))
        .push(kinds.id("catalogue:kind"))
        .push(sections.id("catalogue:section").width(kit.px(180.0)))
        .push(states.id("catalogue:state").width(kit.px(180.0)))
        .push(find)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center)
        .wrap()
        .vertical_spacing(kit.px(space::GAP));
    surface(Paint::none(), line)
        .measured(kit)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Bottom, tone::seam())
        .into()
}

fn titles<'a>(desk: &'a Window, kit: &Kit) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let catalogue = &sources.catalogue;
    let all = catalogue.offers();
    if all.is_empty() {
        if catalogue.is_waiting() {
            return loading(kit, "Looking through the catalogue", "").into();
        }
        if let Some(why) = catalogue.trouble() {
            let title = "The catalogue cannot be shown";
            return lost(kit, title, why, Message::Tab(Tab::Catalogue));
        }
        let (title, words) = sources.nothing(desk.console.clock());
        return empty(kit, Icon::Cloud, title, words).into();
    }
    let columns = [
        wide("title", "Title", 200.0).grows(3),
        wide("language", "Language", 84.0).leaves(1),
        wide("picture", "Picture", 90.0).leaves(2),
        wide("state", "How it stands", 190.0).grows(2),
    ];
    let cells = move |at: usize, kit: &Kit| {
        let one = &all[at];
        let small = |text: String, ink: Ink| {
            label(kit, text).size(Type::Small).ink(ink).fill()
        };
        let (status, mood) = sources.status(one);
        vec![
            small(one.named(), Ink::Text).into(),
            small(one.speaks(), Ink::Soft).into(),
            small(one.picture(), Ink::Soft).into(),
            small(status.into(), ink(mood)).into(),
        ]
    };
    let chosen = all
        .iter()
        .position(|one| desk.is_subject(&Subject::Offer(one.id)));
    table(kit, "catalogue:titles", columns, all.len(), cells)
        .measured()
        .row_height(36.0)
        .selected(chosen)
        .on_select(|at| Message::Look(Subject::Offer(all[at].id)))
        .into()
}

fn explained<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Offer,
) -> Element<'a, Message> {
    let sources = &desk.console.sources;
    let (status, mood) = sources.status(one);
    let (hinders, helps) = sources.hinders(one).unzip();
    let hinders = hinders.map(|words| prose(kit, words, Type::Small, Ink::Dim));
    let helps = helps
        .flatten()
        .and_then(|rule| desk.offer(action(kit, "Open the rules"), rule));
    let turn = sources.catalogue.turn(one).and_then(|(word, turn)| {
        let button = action(kit, word).id("offer:another");
        desk.offer(button, Message::Catalogue(turn))
    });
    let now = Column::new()
        .push(prose(kit, status, Type::Body, ink(mood)))
        .push(hinders)
        .push(helps)
        .push(turn)
        .spacing(kit.px(space::GAP));
    let now = surface(Paint::none(), now)
        .padding(kit.px(space::EDGE))
        .width(Length::Fill);
    let facts = known(kit, one.facts(&sources.sections_of(one)));
    let facts = surface(Paint::none(), facts)
        .padding(kit.pad(space::GAP, space::EDGE))
        .width(Length::Fill)
        .edge(Side::Top, tone::seam());
    let is_asked = sources.catalogue.identity.is_open(one.id);
    let titles = is_asked.then(|| which_title(desk, kit, one));
    let busy = sources.catalogue.is_deciding(one.id);
    let decisions = one.decisions().into_iter().map(|(word, take)| {
        let button = action(kit, word).busy(busy);
        // Nothing comes of that yet while nobody knows which title it is.
        let button = if take == Some(true) && !one.is_doubtful {
            button.lead()
        } else {
            button
        };
        let decide = Action::Decide(one.id, take);
        desk.offer(button, Message::Catalogue(decide))
    });
    let all = Column::new()
        .push(bar(kit, one.named()))
        .push(scroll(
            kit,
            Column::new().push(now).push(titles).push(facts),
        ))
        .push(offered(decisions).map(|all| footer(kit, all)));
    surface(Paint::fill(tone::raised()), all).fill().into()
}

/// The titles that an entry could be, with a search for others.
fn which_title<'a>(
    desk: &'a Window,
    kit: &Kit,
    one: &'a Offer,
) -> Element<'a, Message> {
    let identity = &desk.console.sources.catalogue.identity;
    let search = another(
        kit,
        ANOTHER,
        identity.words(),
        identity.is_searching(),
        |words| Message::Catalogue(Action::Words(words)),
        Message::Catalogue(Action::Search),
    );
    let small = |words: String, ink| prose(kit, words, Type::Small, ink);
    let is_empty = identity.found().is_some_and(<[_]>::is_empty);
    let said = match identity.trouble() {
        Some(why) => Some(small(format!("{why}."), Ink::Attention)),
        None => is_empty
            .then(|| small(format!("{}. {}", NOTHING.0, NOTHING.1), Ink::Soft)),
    };
    let titles = identity.found().unwrap_or_default().iter().map(|found| {
        let is = Message::Catalogue(Action::Is(one.id, found.tmdb));
        let is_now = one.tmdb_id == i64::try_from(found.tmdb).ok();
        other(desk, kit, found).selected(is_now).on_press(is).into()
    });
    let above = Column::new()
        .push(search)
        .push(said)
        .spacing(kit.px(space::GAP));
    Column::new()
        .push(title(kit, WHICH))
        .push(within(kit, above))
        .extend(titles)
        .into()
}
