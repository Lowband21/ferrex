//! Native search cards and retained result positions, with couch composition.
use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::{
        search::{SearchMessage, types::SearchMediaTab},
        ui::{
            exploration,
            views::{components::search_workspace, tenfoot::discovery},
        },
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use iced::{
    Element, Length, Size,
    widget::{column, container, responsive, row, scrollable},
};

pub(super) fn view(state: &State) -> Element<'_, DomainMessage> {
    responsive(move |bounds| content(state, bounds)).into()
}

fn content(state: &State, bounds: Size) -> Element<'_, DomainMessage> {
    let search = &state.domains.search.state;
    let sizes = &state.domains.ui.state.size_provider;
    let short =
        sizes.viewport(bounds.width, bounds.height).design_height < 360.0;
    // The couch controls already have their own reading sizes. Keep result
    // cards on the same explicit user scale rather than adding a second boost.
    let scale = sizes.scale;
    let surfaces = SurfaceTokens::from_sizes(sizes);
    let spacing = sizes.scale(20.0);
    let builder = state.domains.ui.state.search_sessions.workspace.builder();
    let discovering =
        builder && (search.discovery.is_some() || search.is_discovering);
    let mut tabs = row![].spacing(sizes.scale(12.0));
    for tab in [SearchMediaTab::Movies, SearchMediaTab::Series] {
        let count = if builder {
            Some(state.domains.ui.state.exploration.alternative_count(tab))
        } else {
            search.tab_result_count(tab)
        };
        let label = count.map_or_else(
            || tab.label().to_owned(),
            |count| format!("{} · {count}", tab.label()),
        );
        tabs = tabs.push(controls::action(
            state,
            iced::widget::Id::from(format!("search-tab:{}", tab.label())),
            label,
            Some(DomainMessage::Search(SearchMessage::SetMediaTab(tab))),
            search.media_tab == tab,
        ));
    }
    // Tabs share the work scroll instead of consuming its remaining height.
    // This one tree also retains card/evidence state across viewport changes.
    let mut body = column![].spacing(spacing);
    let alternatives = if builder {
        Some(tabs)
    } else {
        body = body.push(tabs);
        None
    };
    if builder && let Some(guidance) = discovery::guidance(state, scale) {
        body = body.push(guidance);
    }
    if let Some(error) = &search.error {
        body = body.push(controls::label(state, error, 24.0, true));
    }
    if search.is_searching {
        body = body.push(controls::label(state, "Searching…", 24.0, true));
    }
    if builder
        && let Some(eligibility) = search
            .discovery
            .as_ref()
            .and_then(|proposal| proposal.eligibility.as_ref())
            .filter(|eligibility| matches!(eligibility.version, 1 | 2))
    {
        let labels = ferrex_player_search::types::describe_discovery_filters(
            &eligibility.filters,
        );
        if !labels.is_empty() {
            body = body.push(
                container(controls::label(
                    state,
                    labels.join(" · "),
                    22.0,
                    true,
                ))
                .id("search-effective-requirements"),
            );
        }
    }
    if builder && let Some(notice) = search.discovery_explanation_notice() {
        body = body.push(
            row![
                controls::label(state, notice, 22.0, true),
                controls::action(
                    state,
                    "search-rerun-discovery",
                    "Rebuild draft",
                    discovery::start_action(state),
                    false
                ),
            ]
            .spacing(spacing)
            .wrap(),
        );
    }
    let mut groups = Vec::new();
    let mut index = 0;
    while index < search.results.len() {
        let mut end = index + 1;
        while !discovering
            && end < search.results.len()
            && search.results[end].is_episode_match
            && search.results[end].group_id == search.results[index].group_id
        {
            end += 1;
        }
        if search.visible_result(&search.results[index]) {
            groups.push((index, end));
        }
        index = end;
    }
    let columns = ((bounds.width + spacing) / (sizes.scale(600.0) + spacing))
        .floor()
        .max(1.0) as usize;
    let width = ((bounds.width - spacing * (columns - 1) as f32)
        / columns as f32)
        .max(1.0);
    for section in groups.chunk_by(|a, b| {
        search.results[a.0].search_match.map(|m| m.section)
            == search.results[b.0].search_match.map(|m| m.section)
    }) {
        if !discovering
            && let Some(matched) = search.results[section[0].0].search_match
        {
            body = body.push(controls::label(
                state,
                matched.section.label(),
                24.0,
                true,
            ));
        }
        for chunk in section.chunks(columns) {
            let mut cards = row![].spacing(spacing);
            for &(index, end) in chunk {
                let card = search_workspace::result_card(
                    state,
                    &search.results[index],
                    index,
                    end,
                    None,
                    discovering,
                    false,
                    width,
                    bounds.height,
                    scale,
                    surfaces,
                );
                cards = cards.push(container(card).width(width).id(
                    iced::widget::Id::from(format!("search-result:{index}")),
                ));
            }
            body = body.push(cards);
        }
    }
    let e = &state.domains.ui.state.exploration;
    if groups.is_empty()
        && !search.query.trim().is_empty()
        && !search.is_searching
        && !search.is_discovering
        && search.error.is_none()
        && (!builder
            || (search.discovery.is_some()
                && !e.loading
                && !e.blocked
                && e.error.is_none()
                && e.capabilities_error.is_none()
                && e.pending().is_none()
                && e.quarantined.is_none()
                && e.failed_operation.is_none()
                && e.journal
                    .as_ref()
                    .is_none_or(|journal| journal.failed_attempt.is_none())))
    {
        let (label, alternate) =
            search_workspace::empty_results(search, builder);
        body = body.push(controls::label(state, label, 26.0, true));
        if let Some((tab, action)) = alternate {
            body = body.push(controls::action(
                state,
                "search-empty-switch",
                action,
                Some(DomainMessage::Search(SearchMessage::SetMediaTab(tab))),
                false,
            ));
        }
    }
    if builder
        && let Some(heading) = exploration::view::considered(state, scale)
    {
        body = body.push(heading);
        if let Some(tabs) = alternatives
            && e.displayed_considered_page().is_some()
        {
            body = body.push(tabs.wrap());
        }
        for (id, result) in
            e.displayed_considered_results().iter().filter(|(id, _)| {
                !e.displayed_considered_excludes(*id)
                    && SearchMediaTab::for_id(*id) == search.media_tab
            })
        {
            body = body.push(
                container(search_workspace::result_card(
                    state,
                    result,
                    0,
                    1,
                    Some(*id),
                    true,
                    false,
                    bounds.width,
                    bounds.height,
                    scale,
                    surfaces,
                ))
                .id(iced::widget::Id::from(format!(
                    "considered-candidate:{id}"
                ))),
            );
        }
        if let Some(navigation) =
            exploration::view::considered_navigation(state, scale)
        {
            body = body.push(navigation);
        }
    }
    if search.next_cursor.is_some() {
        body = body.push(controls::action(
            state,
            "tenfoot-search-more",
            if search.is_searching {
                "Loading…"
            } else if search.error.is_some() {
                "Retry more titles"
            } else {
                "Load more titles"
            },
            (!search.is_searching)
                .then_some(DomainMessage::Search(SearchMessage::LoadMore)),
            false,
        ));
    }
    if builder && let Some(proposal) = &search.discovery {
        for notice in &proposal.notices {
            body = body.push(controls::label(state, notice, 22.0, true));
        }
    }
    let results = scrollable(
        container(body).padding(iced::Padding::ZERO.right(sizes.scale(12.0))),
    )
    .id(crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID)
    .on_scroll(move |viewport| {
        search_workspace::results_scrolled(search, viewport)
    })
    .height(Length::Fill);
    let mut content = column![results]
        .spacing(sizes.scale(if short { 8.0 } else { 16.0 }))
        .height(Length::Fill);
    let shelf = if !builder {
        None
    } else if short {
        exploration::view::shelf_bounded(state, scale, bounds.height * 0.4)
    } else {
        discovery::shelf(state, scale)
    };
    if let Some(shelf) = shelf {
        content = content.push(shelf);
    }
    // Retain actual result/card offsets and IME without legacy action-key
    // interception; the shared remote wrapper and native controls own input.
    crate::domains::ui::views::components::search_dropdown::scroll_only_scope(
        state,
        content.into(),
    )
}
