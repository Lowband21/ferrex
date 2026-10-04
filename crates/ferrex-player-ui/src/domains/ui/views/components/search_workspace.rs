//! Desktop Search/Discover uses the available window, without changing retrieval.
use iced::widget::{
    Stack, button, column, container, image, responsive, row, scrollable,
    text_input, tooltip,
};
use iced::{Alignment, Border, Color, Element, Length, Padding, Size};

fn text<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(value).font(iced::Font::with_name("Inter"))
}
use crate::domains::{
    search::{SearchMessage, SearchResponse},
    ui::{
        collection_save::{CollectionSaveMessage, search_media_id},
        messages::UiMessage,
        shell_ui::UiShellMessage,
        theme::Button as ButtonStyle,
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

const INK: Color = Color::from_rgb8(10, 17, 23);
const PLANE: Color = Color::from_rgb8(38, 40, 51);
const TEAL: Color = Color::from_rgb8(19, 44, 50);
const WHITE: Color = Color::from_rgb8(242, 242, 235);
const MUTED: Color = Color::from_rgb8(179, 192, 194);
const FOCUS: Color = Color::from_rgb8(133, 198, 200);
const LINE: Color = Color::from_rgb8(56, 80, 90);

// The approved copper/teal control hierarchy is local to this workspace.
// Explicit design-bundle surface overrides still participate in native previews.
fn workspace_button_style(
    surfaces: SurfaceTokens,
    variant: ButtonStyle,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + Copy {
    let primary = matches!(variant, ButtonStyle::Primary);
    move |_, status| {
        let hot =
            matches!(status, button::Status::Hovered | button::Status::Pressed);
        let disabled = matches!(status, button::Status::Disabled);
        let copper = Color::from_rgb8(183, 122, 83);
        button::Style {
            background: Some(
                if primary {
                    copper
                } else {
                    surfaces.surface(PLANE)
                }
                .into(),
            ),
            text_color: if disabled {
                surfaces.secondary(MUTED)
            } else if primary {
                INK
            } else {
                surfaces.primary(WHITE)
            },
            border: Border {
                radius: surfaces.control_radius(6.0).into(),
                width: if hot { 2.0 } else { 1.0 },
                color: if hot {
                    surfaces.focus(FOCUS)
                } else if primary {
                    copper
                } else {
                    surfaces.border(LINE)
                },
            },
            ..button::Style::default()
        }
    }
}
fn workspace_input_style(
    surfaces: SurfaceTokens,
) -> impl Fn(&iced::Theme, text_input::Status) -> text_input::Style + Copy {
    move |theme, status| {
        let mut style = text_input::default(theme, status);
        style.background = surfaces.background(INK).into();
        style.value = surfaces.primary(WHITE);
        style.placeholder = surfaces.secondary(MUTED);
        style.selection = surfaces.focus(FOCUS);
        style.border.color =
            if matches!(status, text_input::Status::Focused { .. }) {
                surfaces.focus(FOCUS)
            } else {
                surfaces.border(LINE)
            };
        style.border.radius = surfaces.control_radius(6.0).into();
        style
    }
}

pub(super) fn view(state: &State, detached: bool) -> Element<'_, Message> {
    responsive(move |bounds| workspace(state, detached, bounds)).into()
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
    let discovery = search.discovery.is_some() || search.is_discovering;
    let input = text_input("Search titles, people, or ideas…", &search.query)
        .id(iced::widget::Id::new(SEARCH_WINDOW_INPUT_ID))
        .on_input(|value| {
            Message::Ui(UiShellMessage::UpdateSearchQuery(value).into())
        })
        .on_submit(Message::Ui(UiShellMessage::ExecuteSearch.into()))
        .padding(Padding {
            top: 12.0 * scale,
            right: 88.0 * scale,
            bottom: 12.0 * scale,
            left: 12.0 * scale,
        })
        .size(17.0 * scale)
        .font(iced::Font::with_name("Inter"))
        .style(workspace_input_style(surfaces));
    let field_actions = row![
        input_action(
            Icon::Search,
            "Search · Enter",
            "search-lookup-action",
            (!search.query.trim().is_empty())
                .then_some(Message::Ui(UiShellMessage::ExecuteSearch.into())),
            false,
            scale,
            surfaces,
        ),
        input_action(
            if search.is_discovering {
                Icon::Square
            } else {
                Icon::Sparkles
            },
            if search.is_discovering {
                "Cancel discovery"
            } else {
                "Discover · Ctrl+Enter"
            },
            "search-discover-action",
            (search.is_discovering || !search.query.trim().is_empty())
                .then_some(Message::Search(if search.is_discovering {
                    SearchMessage::CancelDiscovery
                } else {
                    SearchMessage::Discover
                })),
            true,
            scale,
            surfaces,
        ),
    ]
    .spacing(4.0 * scale)
    .align_y(Alignment::Center);
    // The text input reserves the action gutter, so long queries cannot pass
    // underneath either button. Stacking retains its native focus/IME behavior.
    let field = Stack::new().push(input).push(
        container(field_actions)
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Center)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                right: 8.0 * scale,
                ..Padding::ZERO
            }),
    );
    let mut entry = row![field].spacing(4.0 * scale).align_y(Alignment::Center);
    if !detached {
        entry = entry.push(input_action(
            Icon::ExternalLink,
            "Pop out",
            "search-pop-out-action",
            Some(Message::Ui(UiShellMessage::PopOutSearch.into())),
            false,
            scale,
            surfaces,
        ));
    }
    entry = entry.push(input_action(
        Icon::X,
        "Close · Esc",
        "search-close-action",
        Some(Message::Ui(UiShellMessage::CloseSearch.into())),
        false,
        scale,
        surfaces,
    ));
    let status = if search.is_discovering {
        Some("Finding suggestions…".to_owned())
    } else if search.is_searching {
        Some("Searching…".to_owned())
    } else if let Some(proposal) = &search.discovery {
        Some(format!(
            "{} suggestions{}",
            proposal.choices.len(),
            if proposal.coverage.complete {
                ""
            } else {
                " · Partial library"
            }
        ))
    } else if search.total_results > 0 {
        Some(format!(
            "{} of {} matching titles",
            search.loaded_groups, search.total_results
        ))
    } else {
        None
    };
    let mut control_content = column![entry].spacing(8.0 * scale);
    if let Some(status) = status {
        control_content = control_content.push(
            text(status)
                .size(13.0 * scale)
                .color(surfaces.secondary(MUTED)),
        );
    }
    let controls = container(control_content)
        .padding(pad)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(surfaces.surface(TEAL).into()),
            ..Default::default()
        });

    let available = (bounds.width - 2.0 * pad - 18.0).max(1.0);
    let sideways = discovery
        && bounds.height < 750.0 * scale
        && available > 1000.0 * scale;
    // Minimum readable card measure, not a viewport/device lookup table.
    // Preserve the approved broad media hierarchy: three cards at 1440p,
    // four at 4K, and artwork beside copy in a wide, short work area.
    let minimum_card = if sideways { 1000.0 } else { 800.0 } * scale;
    let columns = if discovery {
        ((available + pad) / (minimum_card + pad)).floor().max(1.0) as usize
    } else {
        1
    };
    let card_width = (available - pad * (columns - 1) as f32) / columns as f32;
    let mut body = column![]
        .spacing(if discovery { pad } else { 6.0 * scale })
        .padding(Padding {
            right: 18.0,
            ..Padding::ZERO
        });
    if let Some(error) = &search.error {
        body = body.push(
            text(error)
                .size(16.0 * scale)
                .color(Color::from_rgb8(239, 174, 162)),
        );
    }
    if search.results.is_empty()
        && !search.query.trim().is_empty()
        && !search.is_searching
        && !search.is_discovering
        && search.error.is_none()
    {
        body = body.push(
            container(text("No matches").size(18.0 * scale).color(MUTED))
                .padding(12.0 * scale),
        );
    }
    for (chunk_index, chunk) in search.results.chunks(columns).enumerate() {
        let mut cards = row![].spacing(pad);
        for (offset, result) in chunk.iter().enumerate() {
            let index = chunk_index * columns + offset;
            let card = result_card(
                state,
                result,
                index,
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
    if search.next_cursor.is_some() {
        body = body.push(
            button(
                text(if search.is_searching {
                    "Loading…"
                } else {
                    "Load more titles"
                })
                .size(16.0 * scale),
            )
            .on_press_maybe(
                (!search.is_searching)
                    .then_some(Message::Search(SearchMessage::LoadMore)),
            )
            .style(workspace_button_style(surfaces, ButtonStyle::Secondary)),
        );
    }
    if let Some(proposal) = &search.discovery {
        for notice in &proposal.notices {
            body = body.push(text(notice).size(14.0 * scale).color(MUTED));
        }
    }
    let results = scrollable(body)
        .id(crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID)
        .on_scroll(|viewport| {
            Message::Search(SearchMessage::ResultsScrolled(
                viewport.absolute_offset().y,
            ))
        })
        .width(Length::Fill)
        .height(Length::Fill);
    container(
        column![
            controls,
            container(results).padding(pad).height(Length::Fill)
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .id("search-desktop-panel")
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(surfaces.background(INK).into()),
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
    container(tooltip(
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
                background: hot.then_some(surfaces.surface(PLANE).into()),
                text_color: if disabled {
                    surfaces.secondary(MUTED).scale_alpha(0.45)
                } else if primary {
                    Color::from_rgb8(183, 122, 83)
                } else {
                    surfaces.primary(WHITE)
                },
                border: Border {
                    radius: 4.0.into(),
                    width: if hot { 1.0 } else { 0.0 },
                    color: surfaces.focus(FOCUS),
                },
                ..Default::default()
            }
        }),
        text(label).size(13.0 * scale),
        tooltip::Position::Bottom,
    ))
    .id(id)
    .into()
}

fn lookup_card<'a>(
    state: &'a State,
    result: &'a SearchResponse,
    index: usize,
    width: f32,
    scale: f32,
    surfaces: SurfaceTokens,
) -> Element<'a, Message> {
    let selected = state.domains.search.state.selected_index == Some(index);
    let metadata = [
        result.subtitle.clone(),
        result.year.map(|year| year.to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let mut copy = column![
        text(&result.title).size(18.0 * scale),
        text(metadata)
            .size(13.0 * scale)
            .color(surfaces.secondary(MUTED)),
    ]
    .spacing(4.0 * scale)
    .width(Length::Fill);
    if !matches!(
        result.match_field,
        ferrex_core::query::types::SearchField::Title
    ) && !result.match_label.is_empty()
    {
        // Show a useful cast/crew/genre match without ranking implementation labels.
        let label = result
            .match_label
            .split_once(" · ")
            .map_or(result.match_label.as_str(), |(_, label)| label);
        copy = copy.push(
            text(label)
                .size(13.0 * scale)
                .color(surfaces.secondary(MUTED)),
        );
    }
    let mut line = row![].spacing(12.0 * scale).align_y(Alignment::Center);
    if width > 640.0 * scale && !result.is_episode_match {
        line = line.push(art(state, result, 40.0 * scale, 60.0 * scale, false));
    }
    line = line.push(copy);
    let details =
        button(text("Details").size(13.0 * scale))
            .padding([6.0 * scale, 8.0 * scale])
            .on_press_maybe(result.media_ref.clone().map(|media| {
                Message::Search(SearchMessage::SelectResult(media))
            }))
            .style(workspace_button_style(surfaces, ButtonStyle::Secondary));
    let mut actions = row![details]
        .spacing(6.0 * scale)
        .align_y(Alignment::Center);
    if let Some(media) = result
        .media_ref
        .as_ref()
        .and_then(search_media_id)
        .filter(|_| state.is_authenticated)
    {
        actions = actions.push(
            container(
                button(text("Save").size(13.0 * scale))
                    .padding([6.0 * scale, 8.0 * scale])
                    .on_press(Message::Ui(
                        CollectionSaveMessage::OpenFromSearch(media).into(),
                    ))
                    .style(workspace_button_style(
                        surfaces,
                        if selected && state.domains.search.state.save_focused {
                            ButtonStyle::Primary
                        } else {
                            ButtonStyle::Secondary
                        },
                    )),
            )
            .id(iced::widget::Id::from(format!(
                "search-save:{}",
                media.as_uuid()
            ))),
        );
    }
    line = line.push(actions);
    container(line)
        .padding(Padding {
            top: 8.0 * scale,
            right: 12.0 * scale,
            bottom: 8.0 * scale,
            left: if result.is_episode_match {
                28.0 * scale
            } else {
                12.0 * scale
            },
        })
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(surfaces.surface(PLANE).into()),
            border: Border {
                color: if selected {
                    surfaces.focus(FOCUS)
                } else {
                    surfaces.border(LINE)
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: surfaces.card_radius(5.0).into(),
            },
            text_color: Some(surfaces.primary(WHITE)),
            ..Default::default()
        })
        .into()
}

fn result_card<'a>(
    state: &'a State,
    result: &'a SearchResponse,
    index: usize,
    discovery: bool,
    sideways: bool,
    width: f32,
    height: f32,
    scale: f32,
    surfaces: SurfaceTokens,
) -> Element<'a, Message> {
    if !discovery {
        return lookup_card(state, result, index, width, scale, surfaces);
    }
    let selected = state.domains.search.state.selected_index == Some(index);
    let heading: Element<'a, Message> = if result.media_ref.is_some() {
        row![
            art(state, result, 80.0 * scale, 120.0 * scale, false),
            text(&result.title).size(24.0 * scale)
        ]
        .spacing(14.0 * scale)
        .align_y(Alignment::Center)
        .into()
    } else {
        text(&result.title).size(20.0 * scale).into()
    };
    let mut copy = column![heading].spacing(9.0 * scale);
    if let Some(subtitle) = &result.subtitle {
        copy = copy.push(text(subtitle).size(15.0 * scale).color(MUTED));
    }
    let metadata = [
        result.year.map(|y| y.to_string()),
        Some(result.match_label.clone()),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    copy = copy.push(text(metadata).size(14.0 * scale).color(MUTED));
    if let Some(overview) = result.media_ref.as_ref().and_then(overview) {
        copy = copy.push(text(overview).size(17.0 * scale));
    }
    if !result.discovery_facts.is_empty() {
        copy = copy.push(
            text(result.discovery_facts.join(" · "))
                .size(14.0 * scale)
                .color(MUTED),
        );
    }
    if let Some(interpretation) = &result.discovery_interpretation {
        copy = copy
            .push(text("Why this fits").size(14.0 * scale).color(FOCUS))
            .push(text(interpretation).size(17.0 * scale));
    }
    let mut actions = row![
        button(
            text(if result.media_ref.is_some() {
                "Details"
            } else {
                "Details unavailable"
            })
            .size(15.0 * scale)
        )
        .on_press_maybe(result.media_ref.clone().map(|media| {
            Message::Search(SearchMessage::SelectResult(media))
        }))
        .style(workspace_button_style(surfaces, ButtonStyle::Secondary))
    ]
    .spacing(8.0 * scale);
    if let Some(media) = result
        .media_ref
        .as_ref()
        .and_then(search_media_id)
        .filter(|_| state.is_authenticated)
    {
        actions = actions.push(
            container(
                button(text("Save").size(15.0 * scale))
                    .on_press(Message::Ui(
                        CollectionSaveMessage::OpenFromSearch(media).into(),
                    ))
                    .style(workspace_button_style(
                        surfaces,
                        if selected && state.domains.search.state.save_focused {
                            ButtonStyle::Primary
                        } else {
                            ButtonStyle::Secondary
                        },
                    )),
            )
            .id(iced::widget::Id::from(format!(
                "search-save:{}",
                media.as_uuid()
            ))),
        );
    }
    copy = copy.push(actions.wrap());
    let reading = container(copy.max_width(680.0 * scale))
        .padding(16.0 * scale)
        .width(Length::Fill);
    let content: Element<'a, Message> = if result.media_ref.is_none() {
        reading.into()
    } else {
        let art_width = if sideways { width * 0.42 } else { width };
        let art_height = if sideways {
            (art_width * 0.64).min((height - 200.0 * scale).max(160.0 * scale))
        } else {
            (width * 0.42).min((height * 0.35).max(90.0 * scale))
        };
        let reading: Element<'a, Message> = if let Some(handle) =
            reflection(result, art_width / art_height, sideways)
        {
            Stack::new()
                .push(reading)
                .push_under(
                    image(handle)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .content_fit(iced::ContentFit::Fill),
                )
                .into()
        } else {
            reading.into()
        };
        if sideways {
            row![art(state, result, art_width, art_height, true), reading]
                .into()
        } else {
            column![art(state, result, art_width, art_height, true), reading]
                .into()
        }
    };
    container(content)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(surfaces.surface(PLANE).into()),
            border: Border {
                color: if selected {
                    surfaces.focus(FOCUS)
                } else {
                    surfaces.border(LINE)
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: surfaces.card_radius(5.0).into(),
            },
            text_color: Some(surfaces.primary(WHITE)),
            ..Default::default()
        })
        .into()
}

fn overview(media: &Media) -> Option<&str> {
    match media {
        Media::Movie(m) => m.details.overview.as_deref(),
        Media::Series(m) => m.details.overview.as_deref(),
        Media::Season(m) => m.details.overview.as_deref(),
        Media::Episode(m) => m.details.overview.as_deref(),
    }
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
    let image: Element<'_, UiMessage> = poster.into();
    image.map(Message::Ui)
}

fn reflection(
    result: &SearchResponse,
    aspect: f32,
    sideways: bool,
) -> Option<iced::widget::image::Handle> {
    let (iid, size) = match result.media_ref.as_ref()? {
        Media::Movie(m) => (m.details.primary_backdrop_iid, backdrop_size()),
        Media::Series(m) => (m.details.primary_backdrop_iid, backdrop_size()),
        Media::Season(m) => (m.details.primary_poster_iid, ImageSize::poster()),
        Media::Episode(m) => {
            (m.details.primary_still_iid, ImageSize::thumbnail())
        }
    };
    crate::infra::service_registry::get_image_service()?.reflection(
        &ferrex_model::ImageRequest::new(iid?, size),
        aspect,
        sideways,
    )
}

fn backdrop_size() -> ImageSize {
    ImageSize::Backdrop(ferrex_model::BackdropSize::W1280)
}
