//! The filters above a library.

use crate::{
    domains::ui::{library_ui::LibraryUiMessage, messages::UiMessage},
    state::State,
};
use ferrex_core::{
    api::types::filters::PARENTAL_RATINGS,
    player_prelude::{UiDecade, UiGenre, UiResolution, UiWatchStatus},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, choice, footer, label,
    paint::{Edges, Paint},
    scroll, space, surface, toggle, tone,
};
use iced::{
    Element, Length,
    widget::{Column, Row, container},
};

/// The band with the filters, for whoever looks for a control in it.
pub(super) const FILTERS: &str = "browse-filter-panel";

/// The band with the filters. It reaches across the library, so that it takes
/// as little of its height as it can.
pub fn library_filter_panel(state: &State) -> Element<'_, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let kit = &sizes.kit();
    let ui = &state.domains.ui.state;
    let send = |message: LibraryUiMessage| UiMessage::from(message);

    let genres = match state.tab_manager.active_tab() {
        crate::domains::ui::tabs::TabState::Library(tab) => {
            UiGenre::for_library_type(tab.library_type)
        }
        _ => UiGenre::all(),
    };
    let genres = genres.iter().map(|genre| {
        let on = ui.selected_genres.contains(genre);
        let turn = send(LibraryUiMessage::ToggleFilterGenre(*genre));
        toggle(kit, genre.to_string(), on, turn)
            .id(format!("browse-genre-{genre}"))
            .into()
    });
    let ratings = PARENTAL_RATINGS.iter().copied();
    let ratings = ratings.chain(["OTHER", "UNRATED"]).map(|rating| {
        let on = ui.selected_content_ratings.iter().any(|one| one == rating);
        let turn = send(LibraryUiMessage::ToggleFilterContentRating(rating));
        let word = match rating {
            "OTHER" => "Other",
            "UNRATED" => "Not rated",
            rating => rating,
        };
        toggle(kit, word, on, turn)
            .id(format!("browse-rating-{rating}"))
            .into()
    });

    let any = std::iter::once((None, "Any"));
    let decades = UiDecade::all().iter().map(|one| (Some(*one), one.label()));
    let decade = choice(
        kit,
        any.chain(decades),
        Some(&ui.selected_decade),
        move |decade| {
            send(match decade {
                Some(decade) => LibraryUiMessage::SetFilterDecade(decade),
                None => LibraryUiMessage::ClearFilterDecade,
            })
        },
    )
    .id("browse-decade")
    .width(Length::Fill);
    let sharp = UiResolution::all().iter().map(|one| (*one, one.label()));
    let sharp = choice(kit, sharp, Some(&ui.selected_resolution), move |one| {
        send(LibraryUiMessage::SetFilterResolution(one))
    })
    .id("browse-resolution")
    .width(Length::Fill);
    let seen = UiWatchStatus::all().iter().map(|one| (*one, one.label()));
    let seen = choice(kit, seen, Some(&ui.selected_watch_status), move |one| {
        send(LibraryUiMessage::SetFilterWatchStatus(one))
    })
    .id("browse-watched")
    .width(Length::Fill);

    let genres = group(kit, "Genre", words(kit, genres));
    let ratings = group(kit, "Parental rating", words(kit, ratings));
    let rest = Column::new()
        .push(group(kit, "Decade", decade))
        .push(group(kit, "Resolution", sharp))
        .push(group(kit, "Watched", seen))
        .spacing(kit.px(space::GAP));
    // Side by side where the words still have room for a few in a row.
    let wide = state.window_size.width >= kit.px(1000.0);
    let body: Element<'_, UiMessage> = if wide {
        Row::new()
            .push(container(genres).width(Length::FillPortion(3)))
            .push(container(ratings).width(Length::FillPortion(2)))
            .push(container(rest).width(kit.px(260.0)))
            .spacing(kit.px(28.0))
            .into()
    } else {
        Column::new()
            .push(genres)
            .push(ratings)
            .push(rest)
            .spacing(kit.px(space::EDGE))
            .into()
    };
    let body = surface(Paint::none(), body)
        .padding(kit.pad(16.0, space::EDGE))
        .width(Length::Fill);

    let close = action(kit, "Close")
        .only_icon(Icon::X)
        .id("browse-filter-close")
        .on_press(send(LibraryUiMessage::ToggleFilterPanel));
    let steps = [
        action(kit, "Clear")
            .id("browse-filter-clear")
            .on_press(send(LibraryUiMessage::ClearFilters)),
        action(kit, "Apply")
            .lead()
            .id("browse-filter-apply")
            .on_press(send(LibraryUiMessage::ApplyFilters)),
    ];
    let panel = super::components::primitives::PinnedPanel::new(
        scroll(kit, body)
            .id("browse-filter-body")
            .height(Length::Shrink),
        footer(kit, steps),
    )
    .header(bar(kit, "Filters").action(close));
    let frame =
        Paint::fill(tone::raised()).edges(Edges::all(tone::seam_strong()));
    // Some of the library stays in view below it.
    let most =
        (state.window_size.height - super::header::actual_height(state)) * 0.8;
    container(surface(frame, panel).padding(1.0).width(Length::Fill))
        .id(FILTERS)
        .max_height(most.max(1.0))
        .into()
}

/// What some of the filters are about, above them.
fn group<'a>(
    kit: &Kit,
    name: &'static str,
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    Column::new()
        .push(label(kit, name).size(Type::Small).ink(Ink::Dim))
        .push(content)
        .spacing(kit.px(space::SMALL))
        .into()
}

fn words<'a>(
    kit: &Kit,
    words: impl IntoIterator<Item = Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let gap = kit.px(space::SMALL);
    Row::with_children(words)
        .spacing(gap)
        .wrap()
        .vertical_spacing(gap)
        .into()
}
