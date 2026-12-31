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
    CollectionKind, CollectionMaterializationState, CollectionPresentationMode,
    CollectionSummary,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, empty, failed, icon, label, paint::Paint,
    picture, press, scroll, space, statement, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Id, Row, Space, Stack, column, container, responsive},
};

/// How the cards lie beside each other. The page draws the same places while
/// it still loads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cards {
    pub columns: usize,
    pub size: Size,
    pub cover: Size,
    /// Caption and inset poster margin.
    pub inset: f32,
    pub gap: f32,
}

impl Cards {
    fn visible(
        self,
        count: usize,
        position: f32,
        viewport: f32,
    ) -> std::ops::Range<usize> {
        let stride = self.size.height + self.gap;
        let rows = count.div_ceil(self.columns);
        let visible = (viewport / stride).ceil().max(1.) as usize;
        let first = ((position / stride).floor() as usize)
            .min(rows.saturating_sub(visible));
        first.saturating_sub(1) * self.columns
            ..((first + visible + 2) * self.columns).min(count)
    }

    pub fn new(kit: &Kit, room: f32) -> Self {
        let gap = kit.px(space::GAP);
        let columns = ((room + gap) / (kit.px(330.0) + gap)).floor().max(1.0);
        let width = ((room + gap) / columns - gap).floor().max(0.0);
        let cover = Size::new(width, (width * 0.46).round().min(kit.px(240.0)));
        Self {
            columns: columns as usize,
            size: Size::new(width, cover.height + kit.px(92.0)),
            cover,
            inset: kit.px(space::GAP),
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
    column![head(state, kit, load, all.len()), below,]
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
    // Keep the first cover in view when large text would otherwise
    // push all three actions onto separate lines. Icon hints retain the
    // current draft action and the same keyboard targets.
    let compact = state.window_size.width < kit.px(480.);
    let refresh = action(kit, "Refresh")
        .bare()
        .busy(load.is_loading())
        .id("collection-refresh")
        .on_press(CollectionsMessage::Refresh.into());
    let new = action(kit, "New blank list")
        .bare()
        .id("collection-new")
        .on_press(CollectionsMessage::ToggleCreateForm.into());
    let build = action(kit, words)
        .lead()
        .id("collection-builder")
        .on_press(UiMessage::SearchSession(builder));
    let ways = Row::new()
        .push(
            action(kit, "Playlists").bare().on_press(
                CollectionsMessage::Ordered(
                    collections::ordered::Action::Playlists,
                )
                .into(),
            ),
        )
        .push(if compact {
            refresh.only_icon(Icon::RefreshCw)
        } else {
            refresh.icon(Icon::RefreshCw)
        })
        .push(if compact {
            new.only_icon(Icon::Plus)
        } else {
            new.icon(Icon::Plus)
        })
        .push(if state.window_size.width < kit.px(330.) {
            build.only_icon(Icon::Sparkles)
        } else {
            build
        })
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
    let cards =
        responsive(move |room| {
            let cards = Cards::new(&own, room.width);
            // Keep every keyboard stop. Only materialize faces and request their
            // images for the viewport and its neighbouring rows.
            let scroll =
                state.domains.ui.state.scroll_manager.get_tab_scroll(
                    &crate::domains::ui::tabs::TabId::Collections,
                );
            let position = scroll.map_or(0., |s| s.position);
            let visible =
                cards.visible(all.len(), position, state.window_size.height);
            Row::with_children(all.iter().enumerate().map(|(i, one)| {
                card(state, &own, cards, one, visible.contains(&i))
            }))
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
    in_view: bool,
) -> Element<'a, UiMessage> {
    let id = summary.identity.id;
    let corner = picture::corner(cards.cover);
    let contents: Element<'a, UiMessage> = if in_view {
        face(state, kit, cards, summary)
    } else {
        Space::new().into()
    };
    // The keyboard returns to the same card. A narrow outer ring remains
    // visible around the full-bleed artwork for hover and keyboard focus.
    press(kit, contents, move |status| {
        let edge = if status.hovered || status.pressed {
            ferrex_player_kit::word::lead()
        } else {
            tone::seam()
        };
        Paint::fill(edge).round(corner + 1.)
    })
    .padding(1.)
    .width(cards.size.width)
    .height(cards.size.height)
    .align_y(Alignment::Start)
    .named(summary.title.as_str())
    .id(Id::from(format!("collection-directory:{id}")))
    .on_press(UiShellMessage::ViewCollection(id).into())
    .into()
}

fn face<'a>(
    state: &'a State,
    kit: &Kit,
    cards: Cards,
    summary: &'a CollectionSummary,
) -> Element<'a, UiMessage> {
    let id = summary.identity.id;
    let corner = picture::corner(cards.cover);
    let cover = artwork::landscape::Cover::collection(state, summary, false);
    let background = if let Some(wide) = &cover.wide {
        wide.reflected(id, cards.cover.height, corner)
    } else if let Some(poster) = &cover.poster {
        poster.backdrop(id, 1., kit.scale(), corner)
    } else {
        empty_cover(kit, cards.cover, corner)
    };
    // A lone portrait is the main picture. Give it the full height of the
    // cover without cropping off the top and bottom or showing it twice.
    let inset_poster = cover
        .poster
        .as_ref()
        .filter(|_| cover.wide.is_some() && cards.size.width >= kit.px(270.));
    let inset = Size::new(kit.px(66.), kit.px(99.));
    let left =
        cards.inset + inset_poster.map_or(0., |_| inset.width + cards.inset);
    // Legacy counts cover the video grid. Use only an authorized order
    // at the same revision to label a playlist with its actual size.
    let order = collections::collections_tab(state)
        .and_then(|tab| tab.workspaces.get(&id))
        .map(|w| &w.ordered)
        .filter(|e| e.authority.as_ref().is_some_and(|a| a.is_current(state)))
        .and_then(|e| e.base.as_ref())
        .filter(|page| page.revision == summary.version.revision);
    let playlist = summary.presentation == CollectionPresentationMode::Playlist;
    let kind = if let Some(page) = order {
        let name = if playlist {
            "Playlist"
        } else {
            kept(summary.kind)
        };
        let entries = if page.total == 1 { "entry" } else { "entries" };
        format!("{} {entries} · {name}", page.total)
    } else if playlist {
        "Playlist".to_owned()
    } else {
        let count = title_count(summary.item_count.into());
        format!("{count} · {}", kept(summary.kind))
    };
    let note = remark(summary).or_else(|| {
        summary
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| (s, Ink::Dim))
    });
    let words = Column::new()
        .push(
            label(kit, summary.title.as_str())
                .size(Type::Heading)
                .strong()
                .lines(if note.is_some() { 1 } else { 2 })
                .fill(),
        )
        .push(label(kit, kind).size(Type::Small).ink(Ink::Soft).fill())
        .push(note.map(|(words, ink)| {
            label(kit, words).size(Type::Small).ink(ink).fill()
        }))
        .spacing(kit.px(2.))
        .padding(Padding::ZERO.top(cards.inset).left(left).right(cards.inset))
        .width(Length::Fill);
    let content = column![Space::new().height(cards.cover.height), words]
        .width(cards.size.width)
        .height(cards.size.height);
    let mut contents = Stack::new().push(content).push_under(background);
    if let Some(poster) = inset_poster {
        contents = contents.push(
            container(poster.image(inset)).padding(
                Padding::ZERO
                    .top(cards.cover.height - kit.px(29.))
                    .left(cards.inset),
            ),
        );
    } else if let Some(poster) =
        cover.poster.as_ref().filter(|_| cover.wide.is_none())
    {
        let height = (cards.cover.height * 0.88).round();
        let size = Size::new((height * 2. / 3.).round(), height);
        contents = contents.push(
            container(poster.image(size))
                .center_x(cards.cover.width)
                .center_y(cards.cover.height),
        );
    }
    contents.clip(true).into()
}

/// A quiet library motif for a new, empty or unavailable collection.
fn empty_cover<'a>(
    kit: &Kit,
    cover: Size,
    corner: f32,
) -> Element<'a, UiMessage> {
    let mark = container(icon(kit, Icon::Layers).size(42.).ink(Ink::Soft))
        .center_x(cover.width)
        .center_y(cover.height);
    container(mark)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Gradient(
                iced::gradient::Linear::new(iced::Radians(2.6))
                    .add_stop(0., tone::selected())
                    .add_stop(0.72, tone::panel())
                    .into(),
            )),
            border: iced::border::rounded(corner),
            ..Default::default()
        })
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
fn remark(summary: &CollectionSummary) -> Option<(&str, Ink)> {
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
                assert!(cards.columns == 1 || width >= kit.px(330.0));
            }
        }
    }
    #[tokio::test]
    async fn a_short_directory_keeps_its_actions_and_the_first_cover_reachable()
    {
        use crate::{
            domains::ui::{
                shell_ui::Scope, tabs::TabId, types::ViewState, views::header,
            },
            infra::design_tokens::{ScalingContext, SizeProvider},
            testing::stage::Stage,
        };
        let (mut state, id, _) =
            collections::hydration::tests::fixture(1).await;
        state.tab_manager.set_active_tab(TabId::Collections);
        state.domains.ui.state.view = ViewState::Library;
        state.domains.ui.state.scope = Scope::Collections;
        state.window_size = Size::new(400., 360.);
        for scale in [1., 1.5] {
            state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            let mut stage =
                Stage::new(400., 360. - header::actual_height(&state));
            for target in
                ["collection-refresh", "collection-new", "collection-builder"]
            {
                let rect =
                    stage.find(view(&state), Id::from(target)).expect(target);
                assert!(
                    rect.width > 25. && rect.height > 25.,
                    "{target} at {scale} was {rect:?}"
                );
            }
            let card = stage
                .find(
                    view(&state),
                    Id::from(format!("collection-directory:{id}")),
                )
                .expect("first cover");
            assert!(
                card.height > 48.,
                "at {scale} first visible cover was {card:?}"
            );
            let _ = stage.point(view(&state), card.center_x(), card.y + 25.);
            let mut events = stage.press(view(&state));
            events.extend(stage.release(view(&state)));
            assert!(events.iter().any(|e| matches!(e, UiMessage::Shell(UiShellMessage::ViewCollection(selected)) if *selected==id)));
        }
    }

    #[tokio::test]
    async fn scrolling_the_directory_requests_the_last_cover_only_when_near_it()
    {
        use crate::{
            domains::ui::{
                shell_ui::Scope, tabs::TabId, types::ViewState,
                update::update_ui,
            },
            testing::stage::Stage,
        };
        use ferrex_core::api::types::collections::{
            CollectionId, CollectionIdentity,
        };
        use uuid::Uuid;
        let (mut state, _, _) = collections::hydration::tests::fixture(1).await;
        state.tab_manager.set_active_tab(TabId::Collections);
        state.domains.ui.state.view = ViewState::Library;
        state.domains.ui.state.scope = Scope::Collections;
        state.window_size = Size::new(1010., 690.);
        let tab = collections::collections_tab_mut(&mut state);
        let template = tab.summaries[0].clone();
        tab.summaries = (1..=150)
            .map(|i| {
                let mut card = template.clone();
                card.identity = CollectionIdentity::for_id(CollectionId(
                    Uuid::from_u128(1000 + i),
                ));
                card.title = format!("List {i}");
                card.artwork.presentation = None;
                card.artwork.poster_iid = None;
                card.artwork.thumbnail_iid = None;
                card.artwork.backdrop_iid = Some(Uuid::from_u128(i));
                card
            })
            .collect();
        let requests = |state: &State| {
            std::iter::from_fn(|| state.image_service.get_next_request())
                .map(|request| request.iid.as_u128())
                .collect::<Vec<_>>()
        };
        let mut stage =
            Stage::new(state.window_size.width, state.window_size.height);
        let _ = stage.point(view(&state), 430., 420.);
        let first = requests(&state);
        assert!(
            first.contains(&1) && !first.contains(&150) && first.len() < 30
        );
        for message in stage.wheel(view(&state), 100_000.) {
            drop(update_ui(&mut state, message));
        }
        assert!(stage.find(view(&state), "List 150").is_some());
        let last = requests(&state);
        assert!(last.contains(&150) && last.len() < 30, "{last:?}");
    }

    #[test]
    fn a_large_directory_requests_only_nearby_covers_even_after_shrinking() {
        let layout = Cards {
            columns: 3,
            size: Size::new(400., 270.),
            cover: Size::new(400., 178.),
            inset: 12.,
            gap: 10.,
        };
        assert_eq!(layout.visible(10_000, 0., 840.), 0..15);
        assert_eq!(layout.visible(10_000, 14_000., 840.), 147..165);
        assert_eq!(layout.visible(6, 14_000., 840.), 0..6);
        assert_eq!(layout.visible(0, 0., 840.), 0..0);
    }
}
