//! The page with all collections: what can be done on top, and a card for
//! each of them below.
use super::{is_materialization_stale, title_count};
use crate::{
    domains::ui::{
        artwork,
        collections::{self, CollectionsMessage},
        interaction_ui::InteractionMessage,
        messages::UiMessage,
        shell_ui::UiShellMessage,
        tabs::CollectionsLoadState as Load,
        views::placeholders,
    },
    state::State,
};
use ferrex_core::api::types::collections::{
    CollectionKind, CollectionMaterializationState, CollectionSummary,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, attention, empty, failed, label,
    paint::{Edges, Paint},
    press, scroll, space, statement, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Id, Row, column, container, responsive, row},
};

/// How the cards lie beside each other. The page draws the same places while
/// it still loads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cards {
    pub columns: usize,
    pub size: Size,
    pub cover: Size,
    /// How far from the edges of its card the cover lies. Its round corners
    /// need some of the card around them.
    pub inset: f32,
    pub gap: f32,
}

impl Cards {
    pub fn new(kit: &Kit, room: f32) -> Self {
        let gap = kit.px(space::GAP);
        let columns = ((room + gap) / (kit.px(420.0) + gap)).floor().max(1.0);
        let width = ((room + gap) / columns - gap).floor().max(0.0);
        // A narrow card needs more of its width for the words.
        let cover = if width < kit.px(340.0) { 72.0 } else { 96.0 };
        let cover = Size::new(kit.px(cover), kit.px(cover * 1.5));
        // The lines of the card lie around all of it.
        let inset = kit.px(space::SMALL) + 1.0;
        Self {
            columns: columns as usize,
            size: Size::new(width, cover.height + 2.0 * inset),
            cover,
            inset,
            gap,
        }
    }
}

pub(super) fn view(state: &State) -> Element<'_, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let tab = collections::collections_tab(state);
    let load = tab.map_or(&Load::NotLoaded, |tab| &tab.load_state);
    let all = tab.map(|tab| tab.summaries.as_slice()).unwrap_or_default();
    let again = || {
        action(kit, "Try again")
            .id("collection-retry")
            .on_press(CollectionsMessage::Retry.into())
    };
    let problem = match load {
        Load::Error(why) if !all.is_empty() => {
            let words = "The collections did not load again";
            let problem = attention(kit, words, why.as_str());
            let problem = problem.action(again().bare());
            let gap = Padding::ZERO.bottom(kit.px(space::GAP));
            Some(container(problem).padding(gap))
        }
        _ => None,
    };
    let below: Element<'_, UiMessage> = match (tab, load) {
        (Some(tab), _) if !all.is_empty() => {
            list(state, kit, all, tab.scrollable_id.clone())
        }
        (_, Load::NotLoaded | Load::Loading) => {
            placeholders::page_view(state, placeholders::Page::Collections)
        }
        (_, Load::Error(why)) => {
            failed(kit, "The collections did not load", why.as_str())
                .action(again())
                .into()
        }
        (_, Load::Loaded | Load::Empty) => empty(
            kit,
            Icon::Library,
            "No collections yet",
            "Build one from an idea, start with an empty list, or save a \
             title from its own page.",
        )
        .into(),
    };
    // The list keeps its place when a problem comes or goes.
    column![
        head(state, kit, load, all.len()),
        Column::new().push(problem),
        below,
    ]
    .height(Length::Fill)
    .into()
}

/// How many there are, and the ways to another one.
fn head<'a>(
    state: &'a State,
    kit: &Kit,
    load: &Load,
    count: usize,
) -> Element<'a, UiMessage> {
    let note = match (count, load) {
        (0, Load::NotLoaded | Load::Loading) => "Loading…".to_owned(),
        (0, _) => String::new(),
        (1, _) => "1 collection".to_owned(),
        _ => format!("{count} collections"),
    };
    let (words, builder) =
        state.domains.ui.state.search_sessions.builder_entry(state);
    let ways = Row::new()
        .push(
            action(kit, "Refresh")
                .bare()
                .icon(Icon::RefreshCw)
                .busy(load.is_loading())
                .id("collection-refresh")
                .on_press(CollectionsMessage::Refresh.into()),
        )
        .push(
            action(kit, "New blank list")
                .bare()
                .icon(Icon::Plus)
                .id("collection-new")
                .on_press(CollectionsMessage::ToggleCreateForm.into()),
        )
        .push(
            action(kit, words)
                .lead()
                .id("collection-builder")
                .on_press(UiMessage::SearchSession(builder)),
        )
        .spacing(kit.px(space::SMALL))
        .wrap();
    statement(kit, "Collections")
        .note(note, Ink::Dim)
        .trail(ways)
        .wide()
        .into()
}

fn list<'a>(
    state: &'a State,
    kit: &Kit,
    all: &'a [CollectionSummary],
    id: Id,
) -> Element<'a, UiMessage> {
    let own = *kit;
    let cards = responsive(move |room| {
        let cards = Cards::new(&own, room.width);
        Row::with_children(all.iter().map(|one| card(state, &own, cards, one)))
            .spacing(cards.gap)
            .wrap()
            .into()
    })
    .height(Length::Shrink);
    let edge = kit.px(space::EDGE);
    let edges = Padding {
        top: 0.0,
        right: edge,
        bottom: edge,
        left: edge,
    };
    scroll(kit, container(cards).padding(edges))
        .id(id)
        .on_scroll(|to| InteractionMessage::TabGridScrolled(to).into())
        .into()
}

/// One collection: its cover, its name, and what keeps it up to date.
fn card<'a>(
    state: &'a State,
    kit: &Kit,
    cards: Cards,
    summary: &'a CollectionSummary,
) -> Element<'a, UiMessage> {
    let narrow = cards.cover.width < kit.px(96.0);
    let (beside, between) = if narrow {
        (space::SMALL, 2.0)
    } else {
        (space::GAP, space::TINY)
    };
    let art = &summary.artwork;
    let cover = artwork::collection_cover(
        state,
        summary,
        art.poster_iid.or(art.backdrop_iid),
        cards.cover.width,
        cards.cover.height,
    );
    let count = title_count(summary.item_count.into());
    let kind = format!("{count} · {}", kept(summary.kind));
    let remark = remark(summary);
    let told = summary.description.as_deref().map(str::trim);
    let told = told.filter(|words| !words.is_empty());
    // The card has room for both on a line each, or for one of them alone.
    let told = told.filter(|_| !(narrow && remark.is_some()));
    let lines = if narrow || remark.is_some() { 1 } else { 2 };
    let small = |words| label(kit, words).size(Type::Small).fill();
    let words = Column::new()
        .push(
            label(kit, summary.title.as_str())
                .size(Type::Heading)
                .strong()
                .lines(2)
                .fill(),
        )
        .push(label(kit, kind).size(Type::Small).ink(Ink::Soft).fill())
        .push(told.map(|words| small(words).ink(Ink::Dim).lines(lines)))
        .push(remark.map(|(words, ink)| small(words).ink(ink)))
        .spacing(kit.px(between))
        .padding(Padding::ZERO.left(kit.px(beside)))
        .width(Length::Fill);
    let id = summary.identity.id;
    // The keyboard comes back to this card from the page of the collection.
    press(kit, row![cover, words], |status| {
        let fill = if status.pressed {
            tone::pressed()
        } else if status.hovered {
            tone::hover()
        } else {
            tone::panel()
        };
        Paint::fill(fill).edges(Edges::all(tone::seam()))
    })
    .padding(cards.inset)
    .width(cards.size.width)
    .height(cards.size.height)
    .align_y(Alignment::Start)
    .named(summary.title.as_str())
    .id(Id::from(format!("collection-directory:{id}")))
    .on_press(UiShellMessage::ViewCollection(id).into())
    .into()
}

/// Who chooses its titles.
fn kept(kind: CollectionKind) -> &'static str {
    match kind {
        CollectionKind::Manual => "Hand-picked",
        CollectionKind::DynamicRule => "Updates itself",
        CollectionKind::TmdbList => "From a TMDB list",
        CollectionKind::TmdbCollection => "TMDB collection",
        CollectionKind::System => "Kept by Ferrex",
    }
}

/// What to know about it before opening it.
fn remark(summary: &CollectionSummary) -> Option<(&'static str, Ink)> {
    if matches!(
        summary.materialization.state,
        CollectionMaterializationState::Failed
    ) {
        Some(("The last update failed", Ink::Attention))
    } else {
        is_materialization_stale(summary)
            .then_some(("Due for an update", Ink::Dim))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cards_fill_the_width_and_no_more() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let kit = Kit::new(scale);
            for room in (60..3800).step_by(7).map(|room| room as f32) {
                let cards = Cards::new(&kit, room);
                let (count, width) = (cards.columns as f32, cards.size.width);
                let taken = count * (width + cards.gap) - cards.gap;
                assert!(taken <= room, "{taken} of {room} at {scale}");
                assert!(room - taken < count, "{taken} of {room} at {scale}");
                assert!(cards.columns == 1 || width >= kit.px(420.0));
            }
        }
    }
}
