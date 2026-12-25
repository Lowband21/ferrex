//! Shared native editor and result cards for library search and collection drafts.
use crate::domains::ui::views::components::primitives::hint_tooltip;
use iced::widget::{
    Space, Stack, button, column, container, responsive, row, scrollable,
    text_input, tooltip,
};
use iced::{Alignment, Border, Color, Element, Length, Padding, Size};

fn text<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(value).font(iced::Font::with_name("Inter"))
}

fn result_title<'a>(
    result: &'a crate::domains::search::SearchResponse,
    query: &str,
    size: f32,
    surfaces: SurfaceTokens,
) -> Element<'a, Message> {
    let ranges = result
        .search_match
        .filter(|matched| matched.highlight_title)
        .map(|_| {
            ferrex_player_search::presentation::title_highlights(
                &result.title,
                query,
            )
        })
        .unwrap_or_default();
    if ranges.is_empty() {
        return text(&result.title)
            .size(size)
            .font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..iced::Font::with_name("Inter")
            })
            .shaping(iced::widget::text::Shaping::Advanced)
            .into();
    }
    let mut spans: Vec<iced::widget::text::Span<'a, (), iced::Font>> =
        Vec::new();
    let mut start = 0;
    for range in ranges {
        if range.start > start {
            spans.push(iced::widget::span(&result.title[start..range.start]));
        }
        spans.push(
            iced::widget::span(&result.title[range.clone()])
                .color(surfaces.focus(FOCUS))
                .font(iced::Font {
                    weight: iced::font::Weight::Bold,
                    ..iced::Font::with_name("Inter")
                }),
        );
        start = range.end;
    }
    if start < result.title.len() {
        spans.push(iced::widget::span(&result.title[start..]));
    }
    iced::widget::rich_text(spans)
        .font(iced::Font {
            weight: iced::font::Weight::Semibold,
            ..iced::Font::with_name("Inter")
        })
        .size(size)
        .into()
}
use crate::domains::{
    search::{SearchMessage, SearchResponse, types::SearchMediaTab},
    ui::{
        collection_save::{CollectionSaveMessage, search_media_id},
        messages::UiMessage,
        shell_ui::UiShellMessage,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        },
        widgets::image_for,
        windows::focus::SEARCH_WINDOW_INPUT_ID,
    },
};
use crate::infra::{
    api_types::{ImageSize, Media, Priority},
    design_tokens::SurfaceTokens,
};
use crate::{common::messages::DomainMessage as Message, state::State};
use lucide_icons::Icon;

fn native_result_control<'a>(
    control: impl Into<Element<'a, Message>>,
    event: Option<Message>,
    id: String,
    scale: f32,
) -> Element<'a, Message> {
    if let Some(event) = event {
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            control, event, scale, id,
        )
    } else {
        control.into()
    }
}
fn result_focus_key(result: &SearchResponse) -> String {
    let entity = match result.media_ref.as_ref() {
        Some(Media::Movie(value)) => format!("movie:{}", value.id),
        Some(Media::Series(value)) => format!("series:{}", value.id),
        Some(Media::Season(value)) => format!("season:{}", value.id),
        Some(Media::Episode(value)) => format!("episode:{}", value.id),
        None => "unavailable".into(),
    };
    format!("{}:{entity}", result.group_id)
}

const INK: Color = Color::from_rgb8(10, 17, 23);
const PLANE: Color = Color::from_rgb8(38, 40, 51);
const TEAL: Color = Color::from_rgb8(19, 44, 50);
const WHITE: Color = Color::from_rgb8(242, 242, 235);
const MUTED: Color = Color::from_rgb8(179, 192, 194);
const FOCUS: Color = Color::from_rgb8(133, 198, 200);
const LINE: Color = Color::from_rgb8(56, 80, 90);

fn workspace_button_style(
    state: &State,
    focused: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + Copy + 'static {
    ControlStyle::desktop(&state.domains.ui.state.size_provider).button(
        ControlRole::Secondary,
        ControlState {
            focused,
            ..Default::default()
        },
    )
}
/// Fresh entry and result workspaces retain one native query editor. Context
/// actions keep their existing IDs and routes while the strip owns its measure.
pub(crate) fn query_strip<'a>(
    state: &'a State,
    width: f32,
    leading: Element<'a, Message>,
    actions: Element<'a, Message>,
) -> Element<'a, Message> {
    let scale = state.domains.ui.state.size_provider.scale;
    let surfaces =
        SurfaceTokens::from_sizes(&state.domains.ui.state.size_provider);
    let query = &state.domains.search.state.query;
    let destination = state.domains.ui.state.search_sessions.workspace;
    let draft = &state.domains.ui.state.exploration;
    let editable = !destination.builder() || draft.pending().is_none();
    let compact = width < 670.0 * scale;
    let prompt = if !compact {
        destination.prompt()
    } else if width < 425.0 * scale {
        if destination.builder() {
            "Idea…"
        } else {
            "Search…"
        }
    } else if destination.builder() {
        "Describe a theme…"
    } else {
        "Titles and people…"
    };
    let submit = crate::domains::ui::search_sessions::editor_submit(state);
    let input = text_input(prompt, query)
        .id(SEARCH_WINDOW_INPUT_ID)
        .on_input_maybe(editable.then_some(|value| {
            Message::Search(SearchMessage::UpdateQuery(value))
        }))
        .on_submit_maybe(submit.map(Message::Search))
        .padding([12.0 * scale, 4.0 * scale])
        .size(if compact { 17.0 * scale } else { 20.0 * scale })
        .font(iced::Font::with_name("Inter"))
        .style(move |theme, status| {
            let mut style = text_input::default(theme, status);
            style.background = Color::TRANSPARENT.into();
            style.border.width = 0.0;
            style.value = surfaces.primary(WHITE);
            style.placeholder = surfaces.secondary(MUTED);
            style.selection = surfaces.focus(FOCUS);
            style
        });
    let input = crate::common::editable_input::editable(
        input,
        query,
        iced::widget::Id::from(SEARCH_WINDOW_INPUT_ID),
    );
    container(
        row![leading, input, actions]
            .spacing(if compact { 6.0 * scale } else { 12.0 * scale })
            .align_y(Alignment::Center),
    )
    .padding([
        12.0 * scale,
        if compact { 10.0 * scale } else { 24.0 * scale },
    ])
    .height(74.0 * scale)
    .width(Length::Fill)
    .into()
}

pub(crate) fn view(state: &State, detached: bool) -> Element<'_, Message> {
    responsive(move |bounds| workspace(state, detached, bounds)).into()
}

pub(crate) fn results_scrolled(
    search: &crate::domains::search::SearchState,
    viewport: scrollable::Viewport,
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
    search: &crate::domains::search::SearchState,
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

fn workspace(
    state: &State,
    detached: bool,
    bounds: Size,
) -> Element<'_, Message> {
    let search = &state.domains.search.state;
    let scale = state.domains.ui.state.size_provider.scale;
    let surfaces =
        SurfaceTokens::from_sizes(&state.domains.ui.state.size_provider);
    let pad = (16.0 * scale).min(bounds.width * 0.04);
    let workspace = state.domains.ui.state.search_sessions.workspace;
    let builder = workspace.builder();
    let discovery =
        builder && (search.discovery.is_some() || search.is_discovering);
    let draft = &state.domains.ui.state.exploration;
    let saving =
        builder && draft.journal.as_ref().is_some_and(|j| j.save.is_some());
    let primary = if builder {
        let (glyph, label, action) =
            if draft.pending().is_some() || draft.current.is_some() {
                (
                    Icon::Plus,
                    "New draft",
                    Some(Message::Ui(UiMessage::SearchSession(
                        crate::domains::ui::search_sessions::Message::New,
                    ))),
                )
            } else {
                (
                    Icon::Sparkles,
                    "Build draft · Enter",
                    (!search.query.trim().is_empty() && draft.can_start())
                        .then_some(Message::Search(SearchMessage::Discover)),
                )
            };
        input_action(
            glyph,
            label,
            "collection-build-action",
            action,
            true,
            scale,
            surfaces,
        )
    } else {
        input_action(
            Icon::Search,
            "Search · Enter",
            "search-lookup-action",
            (!search.query.trim().is_empty())
                .then_some(Message::Search(SearchMessage::ExecuteSearch)),
            true,
            scale,
            surfaces,
        )
    };
    let mut field_actions = row![
        primary,
        input_action(
            Icon::History,
            workspace.history_title(true),
            "search-history-action",
            Some(Message::Ui(UiMessage::SearchSession(
                crate::domains::ui::search_sessions::Message::History,
            ))),
            false,
            scale,
            surfaces
        ),
    ]
    .spacing(4.0 * scale)
    .align_y(Alignment::Center);
    if !detached {
        field_actions = field_actions.push(input_action(
            Icon::ExternalLink,
            "Pop out",
            "search-pop-out-action",
            Some(Message::Ui(UiShellMessage::PopOutSearch.into())),
            false,
            scale,
            surfaces,
        ));
    }
    field_actions = field_actions.push(input_action(
        Icon::X,
        "Close · Esc",
        "search-close-action",
        Some(Message::Ui(UiShellMessage::CloseSearch.into())),
        false,
        scale,
        surfaces,
    ));
    let leading = if bounds.width >= 760.0 * scale {
        text(workspace.title())
            .size(15.0 * scale)
            .color(surfaces.secondary(MUTED))
            .into()
    } else {
        Space::new().width(0).into()
    };
    let entry = query_strip(state, bounds.width, leading, field_actions.into());
    let status = if state
        .domains
        .ui
        .state
        .search_sessions
        .detail_request
        .is_some()
    {
        Some("Loading title…".to_owned())
    } else if builder && draft.pending().is_some() {
        None
    } else if builder && search.is_discovering {
        Some("Building draft…".to_owned())
    } else if search.is_searching {
        Some("Searching…".to_owned())
    } else if builder && let Some(proposal) = &search.discovery {
        Some(format!(
            "{} suggested · {} considered{}",
            proposal.choices.len(),
            proposal.coverage.candidate_works,
            if proposal.coverage.complete {
                ""
            } else {
                " · Partial scan"
            }
        ))
    } else if search.total_results > search.loaded_groups {
        Some(format!(
            "Showing {} of {}",
            search.loaded_groups, search.total_results
        ))
    } else if search.total_results > 0
        && search.tab_result_count(search.media_tab).is_none()
    {
        // An older restored page may not have a per-tab count.
        Some(match search.total_results {
            1 => "1 match".to_owned(),
            total => format!("{total} matches"),
        })
    } else {
        None
    };
    let mut tabs = row![].spacing(6.0 * scale).align_y(Alignment::Center);
    let controls = ControlStyle::desktop(&state.domains.ui.state.size_provider);
    for tab in [SearchMediaTab::Movies, SearchMediaTab::Series] {
        let count = if builder {
            Some(draft.alternative_count(tab))
        } else {
            search.tab_result_count(tab)
        };
        let label = count.map_or_else(
            || tab.label().to_owned(),
            |count| format!("{} ({count})", tab.label()),
        );
        let active = search.media_tab == tab;
        tabs = tabs.push(
            container(hint_tooltip(
                button(
                    row![
                        text(label).size(14.0 * scale),
                        crate::common::ui_utils::icon_text_with_size(
                            Icon::Check,
                            14.0 * scale
                        )
                        .color(if active {
                            surfaces.focus(FOCUS)
                        } else {
                            Color::TRANSPARENT
                        })
                    ]
                    .spacing(6. * scale)
                    .align_y(Alignment::Center),
                )
                .padding([6.0 * scale, 12.0 * scale])
                .on_press(Message::Search(SearchMessage::SetMediaTab(tab)))
                .style(controls.button(
                    ControlRole::Quiet,
                    ControlState {
                        selected: active,
                        ..Default::default()
                    },
                )),
                text("Switch media type · Ctrl+Tab").size(13.0 * scale),
                tooltip::Position::Bottom,
                scale,
            ))
            .id(iced::widget::Id::from(format!(
                "search-tab:{}",
                tab.label()
            ))),
        );
    }
    let (heading, alternatives) = if builder {
        (
            row![text("Review picks").size(16.0 * scale).color(WHITE)],
            Some(tabs),
        )
    } else {
        (row![tabs], None)
    };
    let mut summary = row![heading]
        .align_y(Alignment::Center)
        .spacing(12.0 * scale);
    if let Some(status) = status {
        let label = text(status)
            .size(13.0 * scale)
            .color(surfaces.secondary(MUTED));
        summary = if builder && let Some(proposal) = &search.discovery {
            summary.push(hint_tooltip(
                label,
                text(format!(
                    "{} scanned · {} eligible · {} considered",
                    proposal.coverage.scanned_works,
                    proposal.coverage.eligible_works,
                    proposal.coverage.candidate_works,
                ))
                .size(13.0 * scale),
                tooltip::Position::Bottom,
                scale,
            ))
        } else {
            summary.push(label)
        };
    }
    let mut control_content = column![entry];
    if !builder || (search.discovery.is_some() && !saving) {
        control_content = control_content.push(
            container(summary.wrap()).padding([8.0 * scale, 24.0 * scale]),
        );
    }
    let controls =
        container(control_content)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(surfaces.surface(TEAL).into()),
                ..Default::default()
            });

    let inline_discovery = discovery && !state.interface_mode.is_tenfoot();
    let inline_draft = inline_discovery
        && state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .is_some_and(|journal| journal.draft.is_some());
    let inspector = if inline_draft || !builder {
        None
    } else {
        crate::domains::ui::exploration::view::inspector(state, scale)
    };
    let aside_width = if inspector.is_some() && bounds.width >= 1280.0 * scale {
        304.0 * scale + pad
    } else {
        0.0
    };
    let available = (bounds.width - 2.0 * pad - 18.0 - aside_width).max(1.0);
    let sideways = bounds.height < 750.0 * scale && available > 1000.0 * scale;
    // Each media type has its own readable card measure. Short work areas
    // put the artwork beside the copy; taller ones use the vertical reflection.
    let minimum_card = if sideways {
        1000.0
    } else if discovery || search.media_tab == SearchMediaTab::Series {
        600.0
    } else {
        480.0
    } * scale;
    let columns =
        ((available + pad) / (minimum_card + pad)).floor().max(1.0) as usize;
    let card_width = (available - pad * (columns - 1) as f32) / columns as f32;
    let mut body = column![].spacing(pad).padding(Padding {
        right: 18.0,
        ..Padding::ZERO
    });
    if builder
        && let Some(status) =
            crate::domains::ui::exploration::view::status(state, scale)
    {
        body = body.push(status);
    }
    if builder
        && let Some(controls) =
            crate::domains::ui::exploration::view::controls(state, scale)
    {
        body = body.push(controls);
    }
    if inline_discovery {
        if let Some(review) =
            crate::domains::ui::exploration::view::inline_review(state, scale)
        {
            body = body.push(review);
        }
    } else if builder
        && let Some(interpretation) =
            crate::domains::ui::exploration::view::interpretation(state, scale)
    {
        body = body.push(interpretation);
    }
    if let Some(error) = &search.error {
        body = body.push(
            text(error)
                .size(16.0 * scale)
                .color(Color::from_rgb8(239, 174, 162)),
        );
    }
    if builder
        && let Some(eligibility) = search
            .discovery
            .as_ref()
            .and_then(|p| p.eligibility.as_ref())
            .filter(|e| matches!(e.version, 1 | 2))
    {
        let labels = ferrex_player_search::types::describe_discovery_filters(
            &eligibility.filters,
        );
        if !labels.is_empty() {
            body = body.push(
                container(hint_tooltip(
                    text(labels.join(" · ")).size(14.0 * scale).color(FOCUS),
                    text(eligibility.recognized_clauses.join(" · "))
                        .size(13.0 * scale),
                    tooltip::Position::Bottom,
                    scale,
                ))
                .id("search-effective-requirements"),
            );
        }
    }
    if builder && let Some(notice) = search.discovery_explanation_notice() {
        body = body.push(
            row![
                text(notice)
                    .size(14.0 * scale)
                    .color(surfaces.secondary(MUTED)),
                container(
                    button(text("Rebuild draft").size(14.0 * scale))
                        .on_press_maybe(
                            (!search.is_discovering && draft.can_start())
                                .then_some(Message::Search(
                                    SearchMessage::Discover
                                ))
                        )
                        .style(workspace_button_style(state, false))
                )
                .id("search-rerun-discovery"),
            ]
            .spacing(12.0 * scale)
            .align_y(Alignment::Center)
            .wrap(),
        );
    }
    let exploration = &state.domains.ui.state.exploration;
    // A terminal attempt without a published proposal cannot establish that
    // the catalogue has no matches. Reviewed parent results still render normally.
    let stopped_without_results = exploration
        .failed_operation
        .as_ref()
        .is_some_and(|operation| {
            operation.record.status
                == ferrex_core::api::types::lab::ProposalStatus::Failed
                && operation.record.proposal.is_none()
        })
        && exploration.pending().is_none()
        && exploration
            .journal
            .as_ref()
            .is_some_and(|journal| journal.failed_attempt.is_some())
        && exploration
            .displayed()
            .and_then(|operation| operation.record.proposal.as_ref())
            .is_none()
        && search.discovery.is_none()
        && search.results.is_empty();
    if search.visible_result_indices().is_empty()
        && !search.query.trim().is_empty()
        && !search.is_searching
        && !search.is_discovering
        && search.error.is_none()
        && (!builder
            || (search.discovery.is_some()
                && !exploration.loading
                && !exploration.blocked
                && exploration.error.is_none()
                && !stopped_without_results))
    {
        let (label, alternate) = empty_results(search, builder);
        let mut empty = column![text(label).size(18.0 * scale).color(MUTED)]
            .spacing(12.0 * scale);
        if let Some((tab, action)) = alternate {
            empty = empty.push(
                container(
                    button(text(action).size(16.0 * scale))
                        .padding([9.0 * scale, 14.0 * scale])
                        .on_press(Message::Search(SearchMessage::SetMediaTab(
                            tab,
                        )))
                        .style(workspace_button_style(state, false)),
                )
                .id("search-empty-switch"),
            );
        }
        body = body.push(
            container(empty)
                .padding(12.0 * scale)
                .id("search-empty-results"),
        );
    }
    // Keep every returned episode attached to its series while retaining the
    // original flat indexes used by keyboard focus and scroll restoration.
    let mut groups = Vec::new();
    let mut start = 0;
    while start < search.results.len() {
        let mut end = start + 1;
        while !discovery
            && end < search.results.len()
            && search.results[end].is_episode_match
            && search.results[end].group_id == search.results[start].group_id
        {
            end += 1;
        }
        if search.visible_result(&search.results[start]) {
            groups.push((start, end));
        }
        start = end;
    }
    for section in groups.chunk_by(|a, b| {
        search.results[a.0].search_match.map(|m| m.section)
            == search.results[b.0].search_match.map(|m| m.section)
    }) {
        if !discovery
            && let Some(matched) = search.results[section[0].0].search_match
        {
            body = body.push(
                text(matched.section.label())
                    .size(16.0 * scale)
                    .color(surfaces.secondary(MUTED)),
            );
        }
        for chunk in section.chunks(columns) {
            let mut cards = row![].spacing(pad);
            for &(index, end) in chunk {
                let result = &search.results[index];
                let card = result_card(
                    state,
                    result,
                    index,
                    end,
                    None,
                    discovery,
                    sideways,
                    card_width,
                    bounds.height,
                    scale,
                    surfaces,
                );
                cards = cards.push(
                    container(card)
                        .width(card_width)
                        .id(super::search_input_scope::result_id(index)),
                );
            }
            body = body.push(cards);
        }
    }
    if builder
        && let Some(considered) =
            crate::domains::ui::exploration::view::considered(state, scale)
    {
        body = body.push(considered);
        if let Some(tabs) = alternatives
            && draft.displayed_considered_page().is_some()
        {
            body = body.push(tabs.wrap());
        }
        let exploration = &state.domains.ui.state.exploration;
        let alternatives: Vec<_> = exploration
            .displayed_considered_results()
            .iter()
            .filter(|(id, _)| {
                !exploration.displayed_considered_excludes(*id)
                    && SearchMediaTab::for_id(*id) == search.media_tab
            })
            .collect();
        for chunk in alternatives.chunks(columns) {
            let mut cards = row![].spacing(pad);
            for &&(id, ref result) in chunk {
                cards = cards.push(
                    container(result_card(
                        state,
                        result,
                        0,
                        1,
                        Some(id),
                        true,
                        sideways,
                        card_width,
                        bounds.height,
                        scale,
                        surfaces,
                    ))
                    .width(card_width)
                    .id(iced::widget::Id::from(format!(
                        "considered-candidate:{id}"
                    ))),
                );
            }
            body = body.push(cards);
        }
        if let Some(navigation) =
            crate::domains::ui::exploration::view::considered_navigation(
                state, scale,
            )
        {
            body = body.push(navigation);
        }
    }
    if search.next_cursor.is_some() {
        body = body.push(
            button(
                text(if search.is_searching {
                    "Loading…"
                } else if search.error.is_some() {
                    "Retry more titles"
                } else {
                    "Load more titles"
                })
                .size(16.0 * scale),
            )
            .on_press_maybe(
                (!search.is_searching)
                    .then_some(Message::Search(SearchMessage::LoadMore)),
            )
            .style(workspace_button_style(state, false)),
        );
    }
    if builder && let Some(proposal) = &search.discovery {
        for notice in &proposal.notices {
            body = body.push(text(notice).size(14.0 * scale).color(MUTED));
        }
    }
    let results = scrollable(body)
        .id(crate::domains::ui::search_surface::viewport::results_id(
            state, detached,
        ))
        .on_scroll(move |viewport| results_scrolled(search, viewport))
        .width(Length::Fill)
        .height(Length::Fill);
    let main: Element<'_, Message> = match inspector {
        Some(inspector) if aside_width > 0.0 => row![
            results,
            container(inspector)
                .width(304.0 * scale)
                .height(Length::Fill)
        ]
        .spacing(pad)
        .height(Length::Fill)
        .into(),
        Some(inspector) => column![
            container(inspector)
                .height((bounds.height * 0.42).min(360.0 * scale)),
            results
        ]
        .spacing(pad)
        .height(Length::Fill)
        .into(),
        None => results.into(),
    };
    let mut workspace =
        column![controls, container(main).padding(pad).height(Length::Fill)];
    if builder
        && let Some(shelf) =
            crate::domains::ui::exploration::view::shelf(state, scale)
    {
        workspace = workspace.push(shelf);
    }
    let shared_background = !detached
        && !state.interface_mode.is_tenfoot()
        && search.presentation
            == crate::domains::search::types::SearchPresentation::Page
        && matches!(
            state.domains.ui.state.view,
            crate::domains::ui::types::ViewState::Search(_)
        );
    container(workspace.width(Length::Fill).height(Length::Fill))
        .id("search-desktop-panel")
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: if shared_background {
                None
            } else {
                Some(surfaces.background(INK).into())
            },
            text_color: Some(surfaces.primary(WHITE)),
            ..Default::default()
        })
        .into()
}

fn input_action(
    icon: Icon,
    label: &'static str,
    id: &'static str,
    message: Option<Message>,
    primary: bool,
    scale: f32,
    surfaces: SurfaceTokens,
) -> Element<'static, Message> {
    container(hint_tooltip(
        button(
            container(crate::common::ui_utils::icon_text_with_size(
                icon,
                18.0 * scale,
            ))
            .center_x(32.0 * scale)
            .center_y(32.0 * scale),
        )
        .padding(0)
        .on_press_maybe(message)
        .style(move |_, status| {
            let hot = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            let disabled = matches!(status, button::Status::Disabled);
            button::Style {
                background: match status {
                    button::Status::Pressed => {
                        Some(surfaces.focus(FOCUS).scale_alpha(0.22).into())
                    }
                    button::Status::Hovered => {
                        Some(surfaces.surface(PLANE).into())
                    }
                    _ => None,
                },
                text_color: if disabled {
                    surfaces.secondary(MUTED).scale_alpha(0.45)
                } else if primary {
                    Color::from_rgb8(183, 122, 83)
                } else {
                    surfaces.primary(WHITE)
                },
                border: Border {
                    radius: surfaces.control_radius(6.0 * scale).into(),
                    width: if hot { scale } else { 0.0 },
                    color: surfaces.focus(FOCUS),
                },
                ..Default::default()
            }
        }),
        text(label).size(13.0 * scale),
        tooltip::Position::Bottom,
        scale,
    ))
    .id(id)
    .into()
}

fn episode_card<'a>(
    state: &'a State,
    result: &'a SearchResponse,
    index: usize,
    scale: f32,
    surfaces: SurfaceTokens,
) -> Element<'a, Message> {
    let selected = state.domains.search.state.selected_index == Some(index);
    let number = match result.media_ref.as_ref() {
        Some(Media::Episode(episode)) => format!(
            "S{:02} E{:02}",
            episode.details.season_number, episode.details.episode_number,
        ),
        _ => result.subtitle.clone().unwrap_or_default(),
    };
    let mut copy = column![
        text(number).size(12.0 * scale).color(surfaces.focus(FOCUS)),
        result_title(
            result,
            &state.domains.search.state.query,
            17.0 * scale,
            surfaces
        ),
        text(metadata(result))
            .size(12.0 * scale)
            .color(surfaces.secondary(MUTED)),
    ]
    .spacing(3.0 * scale)
    .width(Length::Fill);
    if let Some(label) = result.visible_match_evidence() {
        copy = copy.push(
            text(label)
                .size(12.0 * scale)
                .color(surfaces.secondary(MUTED)),
        );
    }
    let details_event = result
        .media_ref
        .clone()
        .map(|media| Message::Search(SearchMessage::SelectResult(media)));
    let details = container(hint_tooltip(
        native_result_control(
            button(crate::common::ui_utils::icon_text_with_size(
                Icon::ChevronRight,
                18.0 * scale,
            ))
            .padding([12.0 * scale, 7.0 * scale])
            .on_press_maybe(details_event.clone())
            .style(workspace_button_style(state, false)),
            details_event,
            format!("search-episode-details:{}", result_focus_key(result)),
            scale,
        ),
        text("Episode details").size(13.0 * scale),
        tooltip::Position::Left,
        scale,
    ))
    .id(iced::widget::Id::from(format!(
        "search-episode-details:{index}"
    )));
    // The still is another sharp production artwork draw. It has no derived
    // image or private cache, and missing/revoked stills keep the same geometry.
    let line = row![
        art(state, result, 112.0 * scale, 63.0 * scale, true),
        copy,
        details,
    ]
    .spacing(10.0 * scale)
    .align_y(Alignment::Center);
    container(line)
        .padding(8.0 * scale)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(
                if selected {
                    surfaces.surface(TEAL).scale_alpha(0.82)
                } else {
                    surfaces.background(INK).scale_alpha(0.46)
                }
                .into(),
            ),
            border: Border {
                color: if selected {
                    surfaces.focus(FOCUS)
                } else {
                    surfaces.border(LINE).scale_alpha(0.5)
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: 3.0.into(),
            },
            text_color: Some(surfaces.primary(WHITE)),
            ..Default::default()
        })
        .into()
}

fn card_scroll<'a>(
    content: impl Into<Element<'a, Message>>,
    key: String,
    scale: f32,
) -> iced::widget::Scrollable<'a, Message> {
    scrollable(container(content).padding(Padding {
        right: 10.0 * scale,
        ..Padding::ZERO
    }))
    .id(iced::widget::Id::from(key.clone()))
    .on_scroll(move |viewport| {
        Message::Search(SearchMessage::CardScrolled(
            key.clone(),
            viewport.absolute_offset().y,
        ))
    })
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(5.0 * scale)
            .scroller_width(5.0 * scale),
    ))
    .width(Length::Fill)
}

pub(crate) fn result_card<'a>(
    state: &'a State,
    result: &'a SearchResponse,
    index: usize,
    end: usize,
    considered_id: Option<ferrex_model::MediaID>,
    discovery: bool,
    sideways: bool,
    width: f32,
    height: f32,
    scale: f32,
    surfaces: SurfaceTokens,
) -> Element<'a, Message> {
    if result.is_episode_match {
        return episode_card(state, result, index, scale, surfaces);
    }
    let selected = considered_id.is_none()
        && state.domains.search.state.selected_index == Some(index);
    let has_episodes = end > index + 1;
    let episode_count = result
        .subtitle
        .as_deref()
        .filter(|s| s.contains("matching episode"));
    let has_episode_section = has_episodes || episode_count.is_some();
    let reviewed =
        discovery && crate::domains::ui::exploration::view::is_showing(state);
    // A historical result without an active operation has no revision to
    // bind a popup to. Keep the original inline catalog disclosure for it.
    let typed_why = reviewed && !state.interface_mode.is_tenfoot();
    let can_explain = !typed_why
        && discovery
        && state.domains.search.state.discovery.is_some();
    let expanded = can_explain
        && state.domains.search.state.explanation_id.as_ref()
            == Some(&result.group_id);
    let hydrated = result.media_ref.is_some();
    let poster_width = 76.0 * scale;
    let poster_height = 114.0 * scale;
    let mut heading = column![result_title(
        result,
        &state.domains.search.state.query,
        23.0 * scale,
        surfaces
    )]
    .spacing(6.0 * scale)
    .width(Length::Fill);
    let facts = metadata(result);
    if !facts.is_empty() {
        heading = heading.push(
            text(facts)
                .size(14.0 * scale)
                .color(surfaces.secondary(MUTED)),
        );
    }
    let genres = genres(result);
    if !genres.is_empty() {
        heading = heading.push(
            text(genres)
                .size(14.0 * scale)
                .color(surfaces.secondary(MUTED)),
        );
    }
    let heading: Element<'a, Message> = if sideways && hydrated {
        row![
            art(state, result, 64.0 * scale, 96.0 * scale, false),
            heading
        ]
        .spacing(12.0 * scale)
        .align_y(Alignment::Center)
        .into()
    } else {
        container(row![
            Space::new().height(if hydrated { 84.0 * scale } else { 0.0 }),
            heading
        ])
        .padding(Padding {
            left: if hydrated {
                poster_width + 14.0 * scale
            } else {
                0.0
            },
            ..Padding::ZERO
        })
        .into()
    };
    let mut copy = column![heading].spacing(12.0 * scale);
    // On desktop the decision belongs alongside the title, before a potentially
    // long synopsis. Keep the full title and its controls reachable together
    // in the reading scroller at large text sizes.
    use crate::domains::ui::exploration::{self, view as builder_view};
    let mut decision = if let Some(id) = considered_id {
        Some(
            column![
                builder_view::considered_confidence(state, id, scale),
                builder_view::considered_actions(state, id, scale),
            ]
            .spacing(8.0 * scale)
            .into(),
        )
    } else if reviewed {
        exploration::row_id(state, result)
            .map(|id| builder_view::card_actions(state, id, scale))
    } else {
        None
    };
    if typed_why && let Some(controls) = decision.take() {
        copy = copy.push(controls);
    }
    if !expanded && let Some(credits) = credits(result) {
        copy = copy.push(text(credits).size(14.0 * scale).color(MUTED));
    }
    if !discovery && let Some(matched) = result.visible_match_evidence() {
        copy = copy.push(text(matched).size(14.0 * scale).color(FOCUS));
    }
    if !expanded
        && let Some(Media::Movie(movie)) = result.media_ref.as_ref()
        && let Some(overview) = movie
            .details
            .overview
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    {
        let measure =
            if sideways { width * 0.55 } else { width } - 42.0 * scale;
        let limit =
            ((measure / (7.5 * scale)) * 4.0).clamp(180.0, 360.0) as usize;
        copy = copy.push(
            text(synopsis_preview(overview, limit))
                .size(15.0 * scale)
                .color(surfaces.primary(WHITE)),
        );
    }
    let details_event = result
        .media_ref
        .clone()
        .map(|media| Message::Search(SearchMessage::SelectResult(media)));
    let identity = result_focus_key(result);
    let mut actions = row![native_result_control(
        button(
            text(if hydrated {
                "Details"
            } else {
                "Details unavailable"
            })
            .size(14.0 * scale)
        )
        .padding([7.0 * scale, 12.0 * scale])
        .on_press_maybe(details_event.clone())
        .style(workspace_button_style(state, false)),
        details_event,
        format!("search-details:{identity}"),
        scale
    )]
    .spacing(8.0 * scale);
    if let Some(media) = result
        .media_ref
        .as_ref()
        .and_then(search_media_id)
        .filter(|_| {
            state.is_authenticated
                && !(reviewed
                    && state
                        .domains
                        .ui
                        .state
                        .exploration
                        .journal
                        .as_ref()
                        .is_some_and(|j| j.save.is_some()))
        })
    {
        let event =
            Message::Ui(CollectionSaveMessage::OpenFromSearch(media).into());
        actions = actions.push(
            container(native_result_control(
                button(
                    text(if discovery {
                        "Save title separately"
                    } else {
                        "Save to collection"
                    })
                    .size(14.0 * scale),
                )
                .padding([7.0 * scale, 12.0 * scale])
                .on_press(event.clone())
                .style(workspace_button_style(
                    state,
                    selected && state.domains.search.state.save_focused,
                )),
                Some(event),
                format!("search-save-action:{identity}"),
                scale,
            ))
            .id(iced::widget::Id::from(format!(
                "search-save:{}",
                media.as_uuid()
            ))),
        );
    }
    if can_explain {
        let event = Message::Search(SearchMessage::ToggleExplanation(
            result.group_id.clone(),
        ));
        actions = actions.push(
            container(native_result_control(
                button(
                    text(if expanded {
                        "Hide evidence"
                    } else {
                        "Why this?"
                    })
                    .size(14.0 * scale),
                )
                .padding([7.0 * scale, 12.0 * scale])
                .on_press(event.clone())
                .style(workspace_button_style(state, false)),
                Some(event),
                format!("search-why-action:{identity}"),
                scale,
            ))
            .id(iced::widget::Id::from(format!(
                "search-why:{}",
                result.group_id
            ))),
        );
    }
    let actions = actions.wrap();
    // Explicit evidence replaces the synopsis in this bounded reading surface,
    // so opening Why reveals evidence instead of appending it below the fold.
    if discovery && expanded {
        let discovery_id = considered_id.or_else(|| {
            result
                .media_ref
                .as_ref()
                .and_then(crate::domains::ui::collection_save::search_media_id)
        });
        let details = discovery_id.and_then(|id| {
            state
                .domains
                .search
                .state
                .discovery
                .as_ref()?
                .candidates
                .iter()
                .find(|evidence| evidence.metadata.media_id == id)?
                .details
                .as_ref()
        });
        let considered = considered_id.and_then(|id| {
            state
                .domains
                .ui
                .state
                .exploration
                .displayed_considered_card(id)
        });
        let deterministic = details
            .is_some_and(|details| details.deterministic_match)
            || considered.is_some_and(|item| item.deterministic_match);
        let rationale = considered_id
            .is_none()
            .then(|| state.domains.search.state.selection_rationale(result))
            .flatten();
        let mut reason = column![
            row![
                text("Selection reason").size(14.0 * scale),
                text(if deterministic {
                    "Catalog match"
                } else {
                    "Model interpretation"
                })
                .size(12.0 * scale)
                .color(MUTED),
            ]
            .spacing(8.0 * scale)
            .align_y(Alignment::Center),
        ]
        .spacing(5.0 * scale);
        if let Some(rationale) = rationale {
            reason =
                reason.push(container(text(rationale).size(15.0 * scale)).id(
                    iced::widget::Id::from(format!(
                        "search-selection-rationale:{}",
                        result.group_id
                    )),
                ));
            if result.discovery_selection_rationale.as_ref().is_some_and(|annotation| annotation.basis.contains(&ferrex_core::api::types::semantic_discovery::DiscoveryRationaleBasis::ModelKnowledge)) {
                reason = reason.push(text("Includes model knowledge").size(12.0 * scale).color(MUTED));
            }
            if let Some(caveat) =
                state.domains.search.state.selection_caveat(result)
            {
                reason = reason.push(
                    container(text(caveat).size(14.0 * scale).color(MUTED)).id(
                        iced::widget::Id::from(format!(
                            "search-selection-caveat:{}",
                            result.group_id
                        )),
                    ),
                );
            }
        } else {
            reason = reason.push(
                container(text(if considered_id.is_some() {
                    "This considered alternative has no final selection reason."
                } else {
                    "No selection reason is available for this result."
                }).size(14.0 * scale).color(MUTED))
                    .id(iced::widget::Id::from(format!("search-rationale-unavailable:{}", result.group_id))),
            );
        }
        copy = copy.push(reason).push(
            container(text("Catalog support").size(14.0 * scale).color(MUTED))
                .id(iced::widget::Id::from(format!(
                    "search-catalog-support:{}",
                    result.group_id
                ))),
        );
        if deterministic {
            copy = copy.push(
                text("Matches catalog conditions")
                    .size(14.0 * scale)
                    .color(FOCUS),
            );
            let facts = details
                .map(|details| details.matched_filter_facts.as_slice())
                .filter(|facts| !facts.is_empty())
                .or_else(|| {
                    considered.map(|item| item.matched_filter_facts.as_slice())
                })
                .unwrap_or_default();
            for fact in facts {
                copy = copy.push(text(fact).size(14.0 * scale).color(MUTED));
            }
        } else if considered
            .is_some_and(|item| item.estimated_match_probability.is_some())
        {
            copy = copy.push(text("Estimated fit is a model estimate of relevance to this request. It is not an observed success rate.").size(13.0 * scale).color(MUTED));
        }
        if let Some(details) = details {
            for criterion in &details.pending_criteria {
                copy = copy.push(
                    text(format!("Still to evaluate: {criterion}"))
                        .size(13.0 * scale)
                        .color(MUTED),
                );
            }
            for missing in &details.missing_information {
                copy = copy.push(
                    text(format!("Evidence unavailable: {missing}"))
                        .size(13.0 * scale)
                        .color(MUTED),
                );
            }
        }
        if !result.discovery_facts.is_empty() {
            copy = copy.push(
                container(
                    text(result.discovery_facts.join(" · "))
                        .size(14.0 * scale)
                        .color(MUTED),
                )
                .id(iced::widget::Id::from(format!(
                    "search-catalog-facts:{}",
                    result.group_id
                ))),
            );
        }
        if let Some(interpretation) = &result.discovery_interpretation
            && !interpretation.trim().is_empty()
            && state.domains.search.state.supports_discovery_explanations()
        {
            copy = copy.push(
                container(text(interpretation).size(16.0 * scale)).id(
                    iced::widget::Id::from(format!(
                        "search-explanation:{}",
                        result.group_id
                    )),
                ),
            );
        } else {
            copy = copy.push(
                container(
                    text(catalog_fallback(result))
                        .size(15.0 * scale)
                        .color(MUTED),
                )
                .id(iced::widget::Id::from(format!(
                    "search-catalog-fallback:{}",
                    result.group_id
                ))),
            );
        }
    }
    let art_width = if sideways { width * 0.45 } else { width };
    let art_limit = if typed_why { 210.0 } else { 270.0 };
    let art_height = (width * 0.41)
        .min((height * 0.34).clamp(130.0 * scale, art_limit * scale));
    // Every group shares one height for this layout and user scale. Content
    // can scroll inside its reading surface instead of stretching the grid.
    let tall_card = discovery
        || state.domains.search.state.media_tab == SearchMediaTab::Series;
    let reading_height = if typed_why {
        342.0
    } else if tall_card {
        420.0
    } else {
        288.0
    } * scale;
    let card_height = if sideways {
        (if tall_card { 450.0 } else { 350.0 }) * scale
    } else {
        art_height + reading_height
    };
    let mut reading_content = column![
        container(
            card_scroll(
                copy,
                format!("search-reading:{}", result.group_id),
                scale
            )
            .height(Length::Fill)
        )
        // Allocate the copy after the intrinsic action rows. Reserving a fixed
        // copy budget squeezed Keep/Refine into empty strips when facts wrapped.
        .height(Length::Fill)
        .max_height(if has_episode_section {
            172.0 * scale
        } else {
            f32::INFINITY
        }),
        actions,
    ]
    .spacing(10.0 * scale)
    .height(Length::Fill);
    if let Some(controls) = decision {
        // Keep the remote's action row fixed while its reading pane scrolls.
        reading_content = reading_content.push(controls);
    }
    if has_episode_section {
        let loaded = end - index - 1;
        let count = episode_count
            .map(|s| {
                s.split_once(" · ").map_or(s, |(_, count)| count).to_owned()
            })
            .unwrap_or_else(|| {
                format!(
                    "{loaded} matching episode{}",
                    if loaded == 1 { "" } else { "s" }
                )
            });
        let mut episodes = column![].spacing(6.0 * scale);
        for episode_index in index + 1..end {
            episodes = episodes.push(
                container(episode_card(
                    state,
                    &state.domains.search.state.results[episode_index],
                    episode_index,
                    scale,
                    surfaces,
                ))
                .id(super::search_input_scope::result_id(episode_index)),
            );
        }
        reading_content = reading_content.push(
            text(count)
                .size(12.0 * scale)
                .color(surfaces.secondary(MUTED)),
        );
        if has_episodes {
            reading_content = reading_content.push(
                card_scroll(
                    episodes,
                    format!("search-episodes:{}", result.group_id),
                    scale,
                )
                .height(Length::Fill),
            );
        }
    }
    let reading = container(reading_content)
        .padding(16.0 * scale)
        .height(if sideways || !hydrated {
            card_height
        } else {
            reading_height
        })
        .width(Length::Fill);
    let content: Element<'a, Message> = if !hydrated {
        reading.into()
    } else {
        let layout: Element<'a, Message> = if sideways {
            row![Space::new().width(art_width).height(card_height), reading]
                .into()
        } else {
            column![
                Space::new().width(Length::Fill).height(art_height),
                reading
            ]
            .into()
        };
        let material = reflected_artwork(
            state,
            result,
            if sideways { art_width } else { art_height },
            sideways,
            scale,
        );
        let stack = Stack::new().push(layout).push_under(material);
        if sideways {
            stack.into()
        } else {
            // The interactive poster is a separate sharp draw over the seam.
            stack
                .push(
                    container(art(
                        state,
                        result,
                        poster_width,
                        poster_height,
                        false,
                    ))
                    .padding(Padding {
                        top: art_height - 30.0 * scale,
                        left: 16.0 * scale,
                        ..Padding::ZERO
                    }),
                )
                .into()
        }
    };
    // A container border is drawn behind its children. Keep keyboard focus in
    // a separate foreground layer so neither sharp art nor reflection covers it.
    let content: Element<'a, Message> = if selected {
        Stack::new()
            .push(content)
            .push(
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        border: Border {
                            color: surfaces.focus(FOCUS),
                            width: 2.0,
                            radius: surfaces.card_radius(5.0).into(),
                        },
                        ..Default::default()
                    }),
            )
            .into()
    } else {
        content
    };
    let content = if typed_why {
        let media_id = considered_id
            .or_else(|| crate::domains::ui::exploration::row_id(state, result))
            .or_else(|| result.media_ref.as_ref().and_then(search_media_id));
        if let Some(media_id) = media_id {
            crate::domains::ui::exploration::view::why::card(
                state, media_id, content, scale,
            )
        } else {
            content
        }
    } else {
        content
    };
    // Shader messages do not capture pointer presses themselves. Keep a card
    // interaction from also opening a poster beneath the Search surface.
    iced::widget::opaque(container(content).width(Length::Fill).style(
        move |_| container::Style {
            background: Some(surfaces.surface(PLANE).into()),
            border: Border {
                color: surfaces.focus(FOCUS),
                width: 0.0,
                radius: surfaces.card_radius(5.0).into(),
            },
            text_color: Some(surfaces.primary(WHITE)),
            ..Default::default()
        },
    ))
}

/// Catalog context is useful even when a stored result has no supplied rationale.
/// Report available catalog data without assessing the model's recommendation.
fn catalog_fallback(result: &SearchResponse) -> String {
    let mut details = Vec::new();
    if let Some(year) = result.year {
        details.push(format!("Release year: {year}"));
    }
    let catalog_genres = genres(result);
    if !catalog_genres.is_empty() {
        details.push(format!(
            "Catalog genres: {}",
            synopsis_preview(&catalog_genres, 160)
        ));
    }
    let (runtime, summary) = match result.media_ref.as_ref() {
        Some(Media::Movie(movie)) => {
            (movie.details.runtime, movie.details.overview.as_deref())
        }
        Some(Media::Series(series)) => {
            (None, series.details.overview.as_deref())
        }
        _ => (None, None),
    };
    if let Some(minutes) = runtime.filter(|minutes| *minutes > 0) {
        details.push(format!("Runtime: {minutes} minutes"));
    }
    if let Some(summary) = summary.filter(|summary| !summary.trim().is_empty())
    {
        details.push(format!(
            "Catalog summary: {}",
            synopsis_preview(summary, 360)
        ));
    }
    if !details.is_empty() {
        format!("Catalog details. {}", details.join("; "))
    } else if !result.discovery_facts.is_empty() {
        "Catalog facts are shown above.".into()
    } else {
        "No usable catalog details are available.".into()
    }
}

fn synopsis_preview(overview: &str, limit: usize) -> String {
    let text = overview.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    let preview = text.chars().take(limit).collect::<String>();
    let preview = preview
        .rsplit_once(char::is_whitespace)
        .map_or(preview.as_str(), |(body, _)| body);
    format!("{}…", preview.trim_end())
}

fn metadata(result: &SearchResponse) -> String {
    let mut parts = Vec::new();
    let mut rating = None;
    let mut score = None;
    if !result.is_episode_match {
        if let Some(media) = &result.media_ref {
            parts.push(
                match media {
                    Media::Movie(_) => "Movie",
                    Media::Series(_) => "Series",
                    Media::Season(_) => "Season",
                    Media::Episode(_) => "Episode",
                }
                .to_string(),
            );
        }
    }
    if let Some(Media::Episode(episode)) = result.media_ref.as_ref()
        && let Some(date) = episode
            .details
            .air_date
            .as_deref()
            .filter(|s| !s.is_empty())
    {
        parts.push(date.to_owned());
    } else if let Some(year) = result.year {
        parts.push(year.to_string());
    }
    let duration = |minutes: u32| {
        if minutes >= 60 {
            format!("{}h {}m", minutes / 60, minutes % 60)
        } else {
            format!("{minutes}m")
        }
    };
    match &result.media_ref {
        Some(Media::Movie(movie)) => {
            if let Some(runtime) = movie.details.runtime.filter(|v| *v > 0) {
                parts.push(duration(runtime));
            }
            rating = movie.details.content_rating.as_deref();
            score = movie.details.vote_average;
        }
        Some(Media::Series(series)) => {
            let total = series.details.number_of_seasons;
            if let Some(available) =
                series.details.available_seasons.filter(|n| *n > 0)
            {
                parts.push(if total.is_some_and(|n| n > available) {
                    format!("{available} of {} seasons", total.unwrap())
                } else {
                    format!(
                        "{available} season{}",
                        if available == 1 { "" } else { "s" }
                    )
                });
            } else if let Some(total) = total.filter(|n| *n > 0) {
                parts.push(format!(
                    "{total} season{}",
                    if total == 1 { "" } else { "s" }
                ));
            }
            rating = series.details.content_rating.as_deref();
            score = series.details.vote_average;
        }
        Some(Media::Episode(episode)) => {
            if let Some(runtime) = episode.details.runtime.filter(|v| *v > 0) {
                parts.push(duration(runtime));
            }
            score = episode.details.vote_average;
        }
        Some(Media::Season(season)) => {
            if season.details.episode_count > 0 {
                parts
                    .push(format!("{} episodes", season.details.episode_count));
            }
        }
        None => {}
    }
    if let Some(rating) = rating.filter(|v| !v.trim().is_empty()) {
        parts.push(rating.to_owned());
    }
    if let Some(score) = score.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("★ {score:.1}/10"));
    }
    parts.join(" · ")
}

fn genres(result: &SearchResponse) -> String {
    let genres = match &result.media_ref {
        Some(Media::Movie(movie)) => &movie.details.genres,
        Some(Media::Series(series)) => &series.details.genres,
        _ => return String::new(),
    };
    genres
        .iter()
        .map(|genre| genre.name.as_str())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn credits(result: &SearchResponse) -> Option<String> {
    let cast = match &result.media_ref {
        Some(Media::Movie(movie)) => &movie.details.cast,
        Some(Media::Series(series)) => &series.details.cast,
        _ => return None,
    };
    let names = cast
        .iter()
        .take(3)
        .map(|person| person.name.as_str())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    (!names.is_empty()).then_some(names)
}

fn art<'a>(
    state: &'a State,
    result: &'a SearchResponse,
    width: f32,
    height: f32,
    backdrop: bool,
) -> Element<'a, Message> {
    let Some(media) = &result.media_ref else {
        return container(text("Artwork unavailable").size(14).color(MUTED))
            .width(width)
            .height(height)
            .center_x(width)
            .center_y(height)
            .into();
    };
    let (id, iid, size) = match media {
        Media::Movie(m) => (
            m.id.to_uuid(),
            if backdrop {
                m.details.primary_backdrop_iid
            } else {
                m.details.primary_poster_iid
            },
            if backdrop {
                backdrop_size()
            } else {
                ImageSize::poster()
            },
        ),
        Media::Series(m) => (
            m.id.to_uuid(),
            if backdrop {
                m.details.primary_backdrop_iid
            } else {
                m.details.primary_poster_iid
            },
            if backdrop {
                backdrop_size()
            } else {
                ImageSize::poster()
            },
        ),
        Media::Season(m) => (
            m.id.to_uuid(),
            m.details.primary_poster_iid,
            ImageSize::poster(),
        ),
        Media::Episode(m) => (
            m.id.to_uuid(),
            m.details.primary_still_iid,
            ImageSize::thumbnail(),
        ),
    };
    let identity = format!(
        "search:{}:{}",
        result.group_id,
        if backdrop { "backdrop" } else { "poster" }
    );
    let instance =
        crate::infra::shader_widgets::poster::PosterInstanceKey::standalone(id)
            .with_item_identity(Some(identity.clone()));
    let mut poster = image_for(id)
        .iid(iid)
        .skip_request(iid.is_none())
        .request_size(size)
        .display_size(width, height)
        .radius(4.0)
        .placeholder(Icon::Film)
        .theme_color(PLANE)
        .priority(Priority::Visible)
        .tight_bounds()
        .no_animation()
        .hover_scale_enabled(false)
        .context_menu(!backdrop)
        .item_identity(identity);
    if !backdrop {
        if let Some(menu) =
            state.domains.ui.state.poster_menu_states.get(&instance)
        {
            poster = poster.face(menu.face_from_angle()).rotation_y(menu.angle);
        }
    }
    let image = poster.artwork(!backdrop && !state.interface_mode.is_tenfoot());
    image.map(Message::Ui)
}

fn reflected_artwork<'a>(
    state: &State,
    result: &SearchResponse,
    extent: f32,
    sideways: bool,
    scale: f32,
) -> Element<'a, Message> {
    use crate::infra::shader_widgets::poster::artwork::{
        ReflectedArtwork, ReflectionAxis,
    };
    use std::hash::{Hash, Hasher};
    let source = match result.media_ref.as_ref() {
        Some(Media::Movie(m)) => {
            (m.details.primary_backdrop_iid, backdrop_size())
        }
        Some(Media::Series(m)) => {
            (m.details.primary_backdrop_iid, backdrop_size())
        }
        Some(Media::Season(m)) => {
            (m.details.primary_poster_iid, ImageSize::poster())
        }
        Some(Media::Episode(m)) => {
            (m.details.primary_still_iid, ImageSize::thumbnail())
        }
        None => (None, backdrop_size()),
    };
    let handle = source.0.and_then(|iid| {
        let request = ferrex_model::ImageRequest::new(iid, source.1)
            .with_priority(Priority::Visible);
        // Consume/touch the same authorized entry used by production posters.
        // No second image, derivative, independent residency, or decoration fetch.
        if let Some((handle, _, _)) =
            state.image_service.take_loaded_entry(&request)
        {
            Some(handle)
        } else {
            state.image_service.request_image(request);
            None
        }
    });
    // A title may have a poster but no landscape artwork. Reuse only the
    // authorized poster that the card has already loaded. Never queue another
    // request or construct an external URL to fill this space.
    let handle = handle.or_else(|| {
        let poster = match result.media_ref.as_ref()? {
            Media::Movie(movie) => movie.details.primary_poster_iid?,
            Media::Series(series) => series.details.primary_poster_iid?,
            _ => return None,
        };
        let request =
            ferrex_model::ImageRequest::new(poster, ImageSize::poster())
                .with_priority(Priority::Visible);
        state
            .image_service
            .take_loaded_entry(&request)
            .map(|(handle, _, _)| handle)
    });
    if let Some(handle) = handle {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        ("search-artwork", &result.group_id).hash(&mut hash);
        let shader: Element<'a, UiMessage> =
            iced::widget::shader(ReflectedArtwork {
                handle,
                id: hash.finish(),
                axis: if sideways {
                    ReflectionAxis::Beside
                } else {
                    ReflectionAxis::Below
                },
                extent,
                blur_radius: 24.0 * scale,
                fallback: PLANE,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        shader.map(Message::Ui)
    } else {
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(PLANE.into()),
                ..Default::default()
            })
            .into()
    }
}

fn backdrop_size() -> ImageSize {
    ImageSize::Backdrop(ferrex_model::BackdropSize::W1280)
}

#[cfg(test)]
mod tenfoot_input_tests {
    use super::*;
    use crate::domains::ui::shell_ui::remote_scope;
    use ferrex_core::player_prelude::{MediaID, MovieID};
    use iced::{
        Event,
        keyboard::{
            self, Key,
            key::{Code, Named, Physical},
        },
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
            let content = iced::widget::column![
                native_result_control(
                    button("Save").on_press(save.clone()),
                    Some(save),
                    "focused-test-save".into(),
                    1.0
                ),
                native_result_control(
                    button("Keep").on_press(keep_event.clone()),
                    Some(keep_event),
                    "focused-test-keep".into(),
                    1.0
                ),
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
