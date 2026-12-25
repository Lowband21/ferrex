//! How posters and lists look and move.

use super::{changed, measured};
use crate::{
    domains::{
        settings::sections::display::{DisplayMessage, DisplayState},
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    state::State,
};
use ferrex_model::PosterSize;
use ferrex_player_kit::{
    Ink, Kit, choice,
    paint::{Edges, Paint},
    setting, slider, space, statement, surface, switch, tone,
};
use iced::{
    Alignment, Element, Length, Padding,
    widget::{Column, Row, Space, responsive},
};

pub(in super::super) fn posters<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let now = &state.domains.settings.display;
    let usual = DisplayState::default();
    let send = |message| UiMessage::from(SettingsUiMessage::Display(message));

    let still = switch(kit, now.reduce_poster_motion, move |on| {
        send(DisplayMessage::SetReducePosterMotion(on))
    })
    .id("display-reduce-poster-motion");
    let still = setting(kit, "Reduce poster motion", still)
        .help("Posters appear and turn at once, without fading or flipping.");
    let undo = (now.reduce_poster_motion != usual.reduce_poster_motion)
        .then_some(DisplayMessage::SetReducePosterMotion(false));
    let still = changed(still, undo.map(send));

    // The slider and what it does, in one look.
    let slide = slider(kit, 0.0..=80.0, now.grid_poster_gap, move |amount| {
        send(DisplayMessage::SetGridPosterGap(amount))
    })
    .rest(usual.grid_poster_gap)
    .id("display-poster-gap");
    let amount = format!("{:.0} px", now.grid_poster_gap);
    let between = Column::new()
        .push(shelf(kit, now.grid_poster_gap))
        .push(measured(kit, slide, amount))
        .spacing(kit.px(space::TINY));
    let between = setting(kit, "Space between posters", between)
        .help("In libraries and wherever posters fill a page.");
    let undo = (now.grid_poster_gap != usual.grid_poster_gap)
        .then_some(DisplayMessage::SetGridPosterGap(usual.grid_poster_gap));
    let between = changed(between, undo.map(send));

    let in_lists = quality(
        kit,
        "Posters in lists",
        "Better ones need more memory and take longer to appear.",
        now.library_poster_quality,
        usual.library_poster_quality,
        DisplayMessage::SetLibraryPosterQuality,
    );
    let alone = quality(
        kit,
        "Posters on a film's page",
        "There is only one, so it can be large.",
        now.detail_poster_quality,
        usual.detail_poster_quality,
        DisplayMessage::SetDetailPosterQuality,
    );

    let least = DisplayMessage::SetScrollbarScrollerMinLength;
    let length = now.scrollbar_scroller_min_length_px;
    let slide =
        slider(kit, 2.0..=120.0, length, move |amount| send(least(amount)))
            .rest(usual.scrollbar_scroller_min_length_px)
            .id("display-scroll-bar");
    let amount = format!("{length:.0} px");
    let bar = Row::new()
        .push(scroll_bar(kit, length))
        .push(measured(kit, slide, amount))
        .spacing(kit.px(space::EDGE))
        .align_y(Alignment::Center);
    let bar = setting(kit, "Shortest scroll bar", bar)
        .help("In a long list, a longer one is easier to take hold of.");
    let undo = (length != usual.scrollbar_scroller_min_length_px)
        .then(|| least(usual.scrollbar_scroller_min_length_px));
    let bar = changed(bar, undo.map(send));

    let rows = Column::new()
        .push(
            statement(kit, "Posters and lists")
                .note("Changes count at once, on this device", Ink::Dim),
        )
        .push(between)
        .push(in_lists)
        .push(alone)
        .push(still)
        .push(bar);
    super::super::scrolls(state, kit, rows)
}

fn quality<'a>(
    kit: &Kit,
    name: &'static str,
    help: &'static str,
    now: PosterSize,
    usual: PosterSize,
    choose: fn(PosterSize) -> DisplayMessage,
) -> Element<'a, UiMessage> {
    let choose =
        move |size| UiMessage::from(SettingsUiMessage::Display(choose(size)));
    let sizes = PosterSize::ALL.map(|size| {
        let name = size.to_string();
        let wide = name.strip_suffix("px");
        let name = wide.map(|wide| format!("{wide} pixels wide"));
        (size, name.unwrap_or_else(|| "As large as there is".into()))
    });
    let list = choice(kit, sizes, Some(&now), choose)
        .id(format!("settings-dropdown:{name}"));
    let row = setting(kit, name, list).help(help);
    changed(row, (now != usual).then(|| choose(usual))).into()
}

/// Some posters with the space between them, half as large as life. They run
/// out of the strip on the right, as in a list that goes on.
fn shelf<'a>(kit: &Kit, gap: f32) -> Element<'a, UiMessage> {
    let (wide, high) = (kit.px(44.0), kit.px(66.0));
    let gap = kit.px(gap / 2.0);
    let posters = responsive(move |room| {
        let count = (room.width / (wide + gap)).ceil() as usize;
        let posters = (0..count).map(|at| {
            let end = at as f32 * (wide + gap) + wide;
            let mut edges = Edges::all(tone::SEAM_STRONG);
            if end > room.width {
                edges.right = None;
            }
            surface(Paint::fill(tone::RAISED).edges(edges), Space::new())
                .width(wide)
                .height(high)
                .into()
        });
        Row::with_children(posters).spacing(gap).into()
    });
    surface(Paint::fill(tone::CANVAS), posters)
        .width(Length::Fill)
        .height(kit.px(82.0))
        .padding(Padding::new(kit.px(space::SMALL)).right(0.0))
        .clip()
        .into()
}

/// A scroll bar as short as it can get.
fn scroll_bar<'a>(kit: &Kit, length: f32) -> Element<'a, UiMessage> {
    let bar = surface(Paint::fill(kit.ink(Ink::Dim)), Space::new())
        .width(kit.px(6.0))
        .height(length);
    surface(Paint::fill(tone::CANVAS), bar)
        .width(kit.px(10.0))
        .height(kit.px(12.0) + 120.0)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}
