use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{
    common::ui_utils::icon_text_with_size,
    domains::{
        console,
        ui::{
            messages::UiMessage,
            settings_ui::SettingsUiMessage,
            shell_ui::{Destination, UiShellMessage},
            theme,
            types::ViewState,
        },
    },
    infra::theme::{accent, accent::focus_on_slate},
    state::State,
};

use ferrex_player_kit::{tone, word};
use iced::{
    Element, Length,
    widget::{Space, Stack, button, container, row, text, tooltip},
};

use lucide_icons::Icon;

pub(crate) const ROW_HEIGHT: f32 = 64.0;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_header<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let browse = super::browse_controls::active(state);
    let content = if browse {
        super::browse_controls::view(state)
    } else {
        view_header_content(state)
    };
    let sizes = &state.domains.ui.state.size_provider;
    // The desktop navigation track runs to each window edge. Honor the
    // optional study-only inset on contextual headers without shifting the
    // Home/Back targets every time the window is resized.
    let inset = match state.domains.ui.state.view {
        ViewState::Library
        | ViewState::Channels
        | ViewState::Search(_)
        | ViewState::CollectionDetail { .. } => 0.,
        _ => {
            sizes
                .design
                .as_ref()
                .filter(|d| d.platform == ferrex_design::Platform::Desktop)
                .and_then(|d| d.dimension("preview.header.contentInset"))
                .unwrap_or_default()
                * sizes.scale
        }
    };
    container(content)
        .style(|_| container::Style {
            background: Some(tone::track().into()),
            ..Default::default()
        })
        .padding([0., inset])
        .height(if browse {
            Length::Shrink
        } else {
            Length::Fixed(actual_height(state))
        })
        .align_y(iced::alignment::Vertical::Center)
        .width(Length::Fill)
        .into()
}

fn view_header_content(state: &State) -> Element<'_, UiMessage> {
    use ViewState::*;
    if crate::domains::ui::catalog::desktop::contextual(state) {
        let height = actual_height(state);
        return row_baseline(
            iced::widget::responsive(move |bounds| {
                context_header(state, bounds.width, height)
            })
            .height(height),
        );
    }
    match &state.domains.ui.state.view {
        Library | Channels | Search(_) | CollectionDetail { .. } => {
            desktop_primary_header(state)
        }
        MovieDetail { .. }
        | SeriesDetail { .. }
        | SeasonDetail { .. }
        | EpisodeDetail { .. }
        | UserSettings => {
            let height = actual_height(state);
            row_baseline(
                iced::widget::responsive(move |bounds| {
                    context_header(state, bounds.width, height)
                })
                .height(height),
            )
        }
        _ => Space::new().height(0).into(),
    }
}

/// Keep the same tools and keyboard identities as the library. The origin
/// label yields space to the tools when the source title is unusually long.
fn context_header(
    state: &State,
    available: f32,
    height: f32,
) -> Element<'_, UiMessage> {
    use crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id;
    use ferrex_core::player_prelude::MediaID;

    let view = &state.domains.ui.state.view;
    let sizes = &state.domains.ui.state.size_provider;
    let detail = !matches!(view, ViewState::UserSettings);
    let play_on = match *view {
        ViewState::MovieDetail { movie_id } => Some(MediaID::Movie(movie_id)),
        ViewState::EpisodeDetail { episode_id } => {
            Some(MediaID::Episode(episode_id))
        }
        _ => None,
    };
    let mut tools: Vec<(Icon, &'static str, UiMessage)> = Vec::new();
    if detail {
        tools.push((
            Icon::Search,
            "Search",
            UiShellMessage::OpenSearchOverlay.into(),
        ));
    }
    tools.push((
        fullscreen_icon(state),
        "Fullscreen",
        UiShellMessage::ToggleFullscreen.into(),
    ));
    // The settings have an entry of their own for it.
    if detail && console::may_open(state) {
        tools.push((
            Icon::SquareActivity,
            "Server console",
            SettingsUiMessage::OpenConsole(None).into(),
        ));
    }
    tools.push((
        Icon::Sofa,
        mode_label(state),
        UiShellMessage::ToggleInterfaceMode.into(),
    ));
    tools.push((
        Icon::Cast,
        "Playback devices",
        UiShellMessage::OpenRemoteController.into(),
    ));
    tools.push((
        Icon::User,
        "Account",
        SettingsUiMessage::ShowSettings.into(),
    ));

    let connections = matches!(
        state.domains.ui.state.view,
        ViewState::CollectionDetail { .. }
    );
    let cells = (tools.len()
        + 2
        + usize::from(play_on.is_some())
        + usize::from(connections)) as f32;
    let scale = sizes.scale.min(available / (32. * cells)).max(0.1);
    let cell = (if available < 820. * scale { 40. } else { 64. } * scale)
        .min(available / cells);
    let extra = (available - cells * cell).max(0.);
    let play_label = play_on.is_some() && extra >= 220. * scale;
    let play_width = if play_label { 100. * scale } else { cell };
    let back_width = (cell + extra - (play_width - cell)).min(320. * scale);
    let back: UiMessage = UiShellMessage::NavigateBack.into();
    let mut content = row![header_icon(
        Icon::House,
        "Home",
        Some(UiShellMessage::NavigateHome.into()),
        false,
        scale,
        cell
    )]
    .align_y(iced::Alignment::Center);
    let remaining = if back_width >= 140. * scale {
        let label = crate::domains::ui::catalog::desktop::back_label(state)
            .unwrap_or_else(|| {
                crate::domains::ui::shell_ui::navigation::back_label(state)
            });
        let font = sizes.font.body.min(16. * scale);
        let label = picker_elide(&label, back_width - 48. * scale, font);
        let used =
            (picker_text_width(&label, font) + 48. * scale).min(back_width);
        let back_button = button(
            container(
                row![
                    icon_text_with_size(Icon::ArrowLeft, 18. * scale),
                    text(label)
                        .size(font)
                        .shaping(text::Shaping::Advanced)
                        .wrapping(text::Wrapping::None)
                ]
                .spacing(8. * scale)
                .align_y(iced::Alignment::Center),
            )
            .center_y(Length::Fill),
        )
        .on_press(back.clone())
        .padding([0., 10. * scale])
        .height(height)
        .style(cell_style(false, false));
        content = content.push(keyboard_action_with_id(
            back_button,
            back,
            scale,
            "global-Back",
        ));
        extra - (play_width - cell) - (used - cell)
    } else {
        content = content.push(header_icon(
            Icon::ArrowLeft,
            "Back",
            Some(back),
            false,
            scale,
            cell,
        ));
        extra - (play_width - cell)
    };
    if !detail && remaining > 260. * scale {
        content = content.push(
            container(
                text("Settings")
                    .size(sizes.font.subtitle)
                    .color(word::text()),
            )
            .center_x(Length::Fill),
        );
    } else {
        content = content.push(Space::new().width(Length::Fill));
    }
    if connections {
        content = content.push(connection_button(
            scale,
            cell,
            height,
            remaining > 110. * scale,
        ));
    }
    if let Some(item) = play_on {
        let message: UiMessage = UiShellMessage::PlayOn(item).into();
        let label: Element<'_, UiMessage> = if play_label {
            text("Play on…").size(14. * scale).into()
        } else {
            icon_text_with_size(Icon::MonitorPlay, 22. * scale).into()
        };
        let control = button(
            container(label)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .on_press(message.clone())
        .style(cell_style(false, false))
        .width(play_width)
        .height(height)
        .padding(0);
        content = content.push(hint_tooltip(
            cell_frame(
                keyboard_action_with_id(
                    control,
                    message,
                    scale,
                    "remote-play-on",
                ),
                false,
                false,
            ),
            "Play on another device",
            tooltip::Position::Bottom,
            scale,
        ));
    }
    for (icon, label, message) in tools {
        content = content.push(header_icon(
            icon,
            label,
            Some(message),
            false,
            scale,
            cell,
        ));
    }
    content.width(Length::Fill).height(height).into()
}

fn connection_button<'a>(
    scale: f32,
    cell: f32,
    height: f32,
    label: bool,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id;
    let press: UiMessage =
        crate::domains::ui::connections::Message::Start.into();
    if !label {
        return header_icon(
            Icon::Waypoints,
            "Connections",
            Some(press),
            false,
            scale,
            cell,
        );
    }
    let button = button(
        container(
            row![
                icon_text_with_size(Icon::Waypoints, 18. * scale)
                    .color(focus_on_slate(accent())),
                text("Connections").size(14. * scale)
            ]
            .align_y(iced::Alignment::Center)
            .spacing(7. * scale),
        )
        .center_y(Length::Fill),
    )
    .height(height)
    .padding([0., 10. * scale])
    .style(cell_style(false, false))
    .on_press(press.clone());
    keyboard_action_with_id(button, press, scale, "global-Connections")
}

pub(crate) fn view_tenfoot_sidebar(state: &State) -> Element<'_, UiMessage> {
    use crate::domains::ui::shell_ui::tenfoot::{
        HeaderTarget, Message, header_slots, page_back,
    };
    let width = super::tenfoot::sidebar_width(state);
    let height = super::tenfoot::sidebar_item_height(state);
    let active = crate::domains::ui::shell_ui::destinations::active(state);
    let search_overlay = state.domains.search.state.presentation.is_overlay();
    let mut controls = iced::widget::column![].spacing(height * 0.07);
    let back = page_back(state);
    if back.is_none() {
        // Back's place; the destinations keep theirs on every page.
        controls = controls.push(Space::new().height(height));
    }
    let shortcut = &state.domains.ui.state.tenfoot_shell.back_to_top;
    let icon_size = (height * 0.45).min(width * 0.45);
    for target in header_slots(state) {
        if target == HeaderTarget::BackToTop && shortcut.opacity == 0.0 {
            controls = controls.push(Space::new().height(height));
            continue;
        }
        let icon = match target {
            HeaderTarget::Back => Icon::ArrowLeft,
            HeaderTarget::Connections => Icon::Waypoints,
            HeaderTarget::Home => Icon::House,
            HeaderTarget::Browse => Icon::LibraryBig,
            HeaderTarget::Collections => Icon::Layers,
            HeaderTarget::Channels => Icon::MonitorPlay,
            HeaderTarget::BackToTop => Icon::ArrowUpToLine,
            HeaderTarget::Search => Icon::Search,
            HeaderTarget::NowPlaying => Icon::Cast,
            HeaderTarget::Account => Icon::User,
            HeaderTarget::WatchRecovery => Icon::RotateCcw,
            HeaderTarget::Notifications => Icon::TriangleAlert,
        };
        let mut glyph = icon_text_with_size(icon, icon_size);
        if target == HeaderTarget::BackToTop {
            glyph = glyph.color(word::text().scale_alpha(shortcut.opacity));
            if !shortcut.available() {
                // No button, tooltip or remote stop during fade-out.
                controls = controls.push(
                    container(glyph).center_x(Length::Fill).center_y(height),
                );
                continue;
            }
        }
        let selected = if (search_overlay
            || matches!(state.domains.ui.state.view, ViewState::Search(_)))
            && state.domains.ui.state.search_sessions.workspace.builder()
        {
            target == HeaderTarget::Collections
        } else if search_overlay {
            target == HeaderTarget::Search
        } else {
            match target {
                HeaderTarget::Home => active == Some(Destination::Home),
                HeaderTarget::Browse => matches!(
                    active,
                    Some(Destination::Browse(_) | Destination::BrowseAll)
                ),
                HeaderTarget::Collections => {
                    active == Some(Destination::Collections)
                }
                HeaderTarget::Channels => active == Some(Destination::Channels),
                HeaderTarget::Search => matches!(
                    super::tenfoot::route(state),
                    Some(super::tenfoot::Route::Search)
                ),
                HeaderTarget::Account => matches!(
                    super::tenfoot::route(state),
                    Some(super::tenfoot::Route::Settings)
                ),
                _ => false,
            }
        };
        let focused =
            state.domains.ui.state.tenfoot_shell.header_focus == Some(target);
        let content: Element<'_, UiMessage> =
            if target == HeaderTarget::Notifications {
                let count = super::super::feedback_ui::alerts::count(state);
                let number = text(count.to_string()).size(icon_size * 0.68);
                row![glyph, number]
                    .spacing(2)
                    .align_y(iced::Alignment::Center)
                    .into()
            } else {
                glyph.into()
            };
        let button = button(
            container(content)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .on_press_maybe(
            (!search_overlay).then(|| Message::ActivateHeader(target).into()),
        )
        .width(Length::Fill)
        .height(height)
        .padding([0.0, width * 0.055])
        .clip(true)
        .style(move |theme, status| {
            // The bar is ground enough for a cell that nothing marks.
            let rests = !selected
                && !focused
                && !matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
            let cell = cell_style(selected, focused)(theme, status);
            button::Style {
                background: cell.background.filter(|_| !rests),
                ..cell
            }
        });
        controls = controls.push(
            container(hint_tooltip(
                segment_frame(button, selected, focused, false),
                text(match (&back, target) {
                    (Some(back), HeaderTarget::Back) => back.clone(),
                    _ => target.label().into(),
                }),
                tooltip::Position::Right,
                state.domains.ui.state.size_provider.scale,
            ))
            .id(iced::widget::Id::from(format!("tenfoot-header:{target:?}"))),
        );
    }
    container(controls.width(Length::Fill))
        .width(width)
        .height(Length::Fill)
        .padding([height * 0.14, width * 0.045])
        .style(|_| container::Style {
            background: Some(ferrex_player_kit::tone::panel().into()),
            ..Default::default()
        })
        .into()
}

fn primary_destinations(
    state: &State,
) -> [(&'static str, Option<Destination>); 4] {
    [
        ("Home", Some(Destination::Home)),
        (
            "Browse",
            crate::domains::ui::shell_ui::destinations::browse_destination(
                state,
            ),
        ),
        ("Collections", Some(Destination::Collections)),
        ("Channels", Some(Destination::Channels)),
    ]
}

fn destination_selected(
    active: Option<Destination>,
    label: &str,
    destination: Option<Destination>,
) -> bool {
    (destination.is_some() && active == destination)
        || (label == "Browse"
            && matches!(
                active,
                Some(Destination::Browse(_) | Destination::BrowseAll)
            ))
}

fn primary_scan_indicator(
    state: &State,
    cell: Option<f32>,
) -> Option<Element<'_, UiMessage>> {
    let count = state.domains.library.state.active_scans.len();
    (count != 0).then(|| {
        let badge = if let Some(width) = cell {
            container(icon_text_with_size(Icon::FileScan, 16.)).center_x(width)
        } else {
            container(
                row![
                    icon_text_with_size(Icon::FileScan, 16.0),
                    text(format!(" {count}"))
                        .size(state.domains.ui.state.size_provider.font.caption)
                        .color(word::text()),
                ]
                .spacing(6)
                .align_y(iced::Alignment::Center),
            )
            .padding([0, 12])
        };
        hint_tooltip(
            badge.style(theme::Container::HeaderAccent.style()),
            text(format!("{count} scans in progress")),
            tooltip::Position::Bottom,
            state.domains.ui.state.size_provider.scale,
        )
        .into()
    })
}

pub(super) fn cell_style(
    selected: bool,
    focused: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(iced::Background::Color(
            if status == button::Status::Pressed {
                tone::pressed()
            } else if selected || focused {
                tone::selected()
            } else if status == button::Status::Hovered {
                tone::hover()
            } else {
                tone::track()
            },
        )),
        text_color: if status == button::Status::Disabled {
            word::soft()
        } else {
            word::text()
        },
        border: iced::Border::default(),
        ..Default::default()
    }
}

/// One of two ways to show the same titles. It has no ground, because the line
/// below already marks the choice.
pub(super) fn layout_style(
    selected: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let answers = match status {
            button::Status::Hovered => Some(tone::hover()),
            button::Status::Pressed => Some(tone::pressed()),
            _ => None,
        };
        button::Style {
            background: answers.filter(|_| !selected).map(Into::into),
            text_color: if selected || answers.is_some() {
                word::text()
            } else {
                word::soft()
            },
            border: iced::Border::default(),
            ..Default::default()
        }
    }
}

pub(super) fn cell_frame<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    selected: bool,
    focused: bool,
) -> Element<'a, UiMessage> {
    segment_frame(content, selected, focused, true)
}

/// The same for a cell that may go without the line after it.
pub(super) fn segment_frame<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    selected: bool,
    focused: bool,
    end_divider: bool,
) -> Element<'a, UiMessage> {
    let divider = row![
        Space::new().width(Length::Fill),
        container(Space::new())
            .width(1)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(tone::seam_strong().into()),
                ..Default::default()
            })
    ]
    .height(Length::Fill);
    let mut stack = Stack::new().push(content);
    if end_divider {
        stack = stack.push(divider);
    }
    if selected {
        stack = stack.push(iced::widget::column![
            Space::new().height(Length::Fill),
            container(Space::new())
                .height(2)
                .width(Length::Fill)
                .style(|_| container::Style {
                    background: Some(focus_on_slate(accent()).into()),
                    ..Default::default()
                })
        ]);
    }
    if focused {
        stack = stack.push(
            container(
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(|_| container::Style {
                        border: iced::Border {
                            color: focus_on_slate(accent()),
                            width: 2.0,
                            radius: 0.0.into(),
                        },
                        ..Default::default()
                    }),
            )
            .padding(4)
            .width(Length::Fill)
            .height(Length::Fill),
        );
    }
    stack.into()
}
pub(super) fn header_icon<'a>(
    icon: Icon,
    label: &'static str,
    message: Option<UiMessage>,
    selected: bool,
    scale: f32,
    width: f32,
) -> Element<'a, UiMessage> {
    let control = button(
        container(icon_text_with_size(icon, (22.0 * scale).min(width * 0.75)))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .on_press_maybe(message.clone())
    .style(cell_style(selected, false))
    .padding(0)
    .width(width)
    .height(ROW_HEIGHT * scale);
    let control: Element<'a, UiMessage> = if let Some(message) = message {
        let id = match &message {
            UiMessage::Shell(UiShellMessage::OpenRemoteController) => {
                "remote-open".into()
            }
            _ if label == "Save as collection" => {
                "browse-save-as-collection".into()
            }
            _ => format!("global-{label}"),
        };
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            control, message, scale, id,
        )
        .into()
    } else {
        control.into()
    };
    hint_tooltip(
        cell_frame(control, selected, false),
        label,
        tooltip::Position::Bottom,
        scale,
    )
    .into()
}
fn desktop_primary_header<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let content = iced::widget::responsive(move |bounds| {
        let scale = state.domains.ui.state.size_provider.scale;
        let connections =
            matches!(
                state.domains.ui.state.view,
                ViewState::CollectionDetail { .. }
            ) && !state.domains.search.state.presentation.is_overlay();

        // A full row at the minimum window size can lose Account or Cast,
        // especially when Back and Connections are both present. Keep the
        // full target height and share the width between the actual icons.
        let buttons = primary_destinations(state).len()
            + 5
            + usize::from(primary_back(state))
            + usize::from(connections);
        let scan =
            usize::from(!state.domains.library.state.active_scans.is_empty());
        let compact_cell = 40. * scale;
        let tight = bounds.width < compact_cell * (buttons + 2 * scan) as f32;
        let cell = (bounds.width / (buttons + scan) as f32)
            .floor()
            .max(1.)
            .min(compact_cell);
        let (navigation, tools) = if tight {
            primary_cells(state, cell, true)
        } else {
            desktop_primary_parts(state, bounds.width < 820. * scale)
        };
        let mut header = row![navigation, Space::new().width(Length::Fill)];
        if connections {
            header = header.push(connection_button(
                scale,
                cell,
                actual_height(state),
                bounds.width > 950. * scale,
            ));
        }
        header.push(tools).width(Length::Fill).into()
    })
    .height(actual_height(state));
    row_baseline(content)
}

/// The row owns its lower edge, including the flexible space between tools.
fn row_baseline<'a>(
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    Stack::new()
        .push(content)
        .push(iced::widget::column![
            Space::new().height(Length::Fill),
            container(Space::new())
                .width(Length::Fill)
                .height(1)
                .style(|_| container::Style {
                    background: Some(tone::seam_strong().into()),
                    ..Default::default()
                })
        ])
        .into()
}
pub(super) fn desktop_primary_parts<'a>(
    state: &'a State,
    compact: bool,
) -> (Element<'a, UiMessage>, Element<'a, UiMessage>) {
    let scale = state.domains.ui.state.size_provider.scale;
    let width = if compact { 40.0 } else { 64.0 } * scale;
    primary_cells(state, width, false)
}

fn primary_back(state: &State) -> bool {
    // The editor toolbar already has Back, including while reviewing picks.
    // A detached window owns only its Close button.
    use crate::domains::{
        search::types::SearchPresentation, ui::search_sessions::Route,
    };
    let editor_back = match state.domains.ui.state.view {
        ViewState::Search(Route::Entry(_) | Route::History) => true,
        ViewState::Search(Route::Results(_)) => {
            state.domains.search.state.presentation == SearchPresentation::Page
        }
        _ => false,
    };
    state.domains.ui.state.navigation.depth() > 1 && !editor_back
}

fn primary_cells(
    state: &State,
    width: f32,
    compact_scan: bool,
) -> (Element<'_, UiMessage>, Element<'_, UiMessage>) {
    let scale = state.domains.ui.state.size_provider.scale;
    let editor = matches!(state.domains.ui.state.view, ViewState::Search(_))
        || state.domains.search.state.presentation.is_overlay();
    let builder = state.domains.ui.state.search_sessions.workspace.builder();
    let active = if editor {
        builder.then_some(Destination::Collections)
    } else {
        crate::domains::ui::shell_ui::destinations::active(state)
    };
    let mut navigation = row![];
    if primary_back(state) {
        navigation = navigation.push(header_icon(
            Icon::ArrowLeft,
            "Back",
            Some(UiShellMessage::NavigateBack.into()),
            false,
            scale,
            width,
        ));
    }
    for (label, destination) in primary_destinations(state) {
        let icon = match label {
            "Home" => Icon::House,
            "Browse" => Icon::LibraryBig,
            "Collections" => Icon::Layers,
            _ => Icon::MonitorPlay,
        };
        navigation = navigation.push(header_icon(
            icon,
            label,
            destination.map(|d| UiShellMessage::SelectDestination(d).into()),
            destination_selected(active, label, destination),
            scale,
            width,
        ));
    }
    let mut tools = row![
        header_icon(
            Icon::Search,
            "Search",
            Some(UiShellMessage::OpenSearchOverlay.into()),
            editor && !builder,
            scale,
            width
        ),
        header_icon(
            fullscreen_icon(state),
            "Fullscreen",
            Some(UiShellMessage::ToggleFullscreen.into()),
            false,
            scale,
            width
        ),
        header_icon(
            Icon::Sofa,
            mode_label(state),
            Some(UiShellMessage::ToggleInterfaceMode.into()),
            false,
            scale,
            width
        ),
        header_icon(
            Icon::Cast,
            "Playback devices",
            Some(UiShellMessage::OpenRemoteController.into()),
            false,
            scale,
            width
        ),
    ];
    if let Some(scans) =
        primary_scan_indicator(state, compact_scan.then_some(width))
    {
        tools = tools.push(scans);
    }
    tools = tools.push(header_icon(
        Icon::User,
        "Account",
        Some(SettingsUiMessage::ShowSettings.into()),
        false,
        scale,
        width,
    ));
    (navigation.into(), tools.into())
}
fn mode_label(state: &State) -> &'static str {
    if crate::domains::ui::shell_ui::tenfoot::editor_active(state) {
        "Return to couch view"
    } else {
        "TV mode"
    }
}

fn fullscreen_icon(state: &State) -> Icon {
    if state.is_fullscreen
        || state.domains.ui.state.is_fullscreen
        || state.domains.player.state.is_fullscreen
    {
        Icon::Minimize
    } else {
        Icon::Maximize
    }
}

/// Single-row shell. Ten-foot navigation occupies a sidebar instead.
pub(crate) fn detail_height(state: &State) -> f32 {
    if state.interface_mode.is_tenfoot() {
        0.
    } else {
        ROW_HEIGHT * state.domains.ui.state.size_provider.scale
    }
}

/// Match the header wrapper, including the measured one- or two-row Browse
/// controls.
pub fn actual_height(state: &State) -> f32 {
    let view = &state.domains.ui.state.view;
    if !view.has_header() || state.interface_mode.is_tenfoot() {
        return 0.;
    }
    let height = detail_height(state);
    if super::browse_controls::active(state) {
        super::library_surface::retained(state)
            .browse_controls
            .height
            .max(height)
    } else {
        height
    }
}

pub(super) fn picker_text_width(label: &str, size: f32) -> f32 {
    crate::common::ui_utils::label_width(
        label,
        size,
        iced::Font::with_name("Inter"),
    )
}

pub(super) fn picker_elide(label: &str, width: f32, size: f32) -> String {
    crate::common::ui_utils::elide_label(
        label,
        width,
        size,
        iced::Font::with_name("Inter"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domains::ui::{collections::hydration, shell_ui::navigation},
        infra::design_tokens::{ScalingContext, SizeProvider},
        testing::stage::Stage,
    };
    use iced::widget::Id;

    #[tokio::test]
    async fn channels_and_collection_details_keep_the_last_tools_at_minimum_width()
     {
        let (mut state, id, _) = hydration::tests::fixture(1).await;
        state.window_size = iced::Size::new(400., 360.);
        drop(navigation::bind(&mut state));
        state.domains.ui.state.view = ViewState::Channels;
        for detail in [false, true] {
            if detail {
                drop(navigation::open(
                    &mut state,
                    ViewState::CollectionDetail { collection_id: id },
                    None,
                ));
                assert!(primary_back(&state));
            }
            let mut stage = Stage::new(400., 360.);
            for scale in [1., 1.5] {
                state.domains.ui.state.size_provider = SizeProvider::new(
                    ScalingContext::new().with_user_scale(scale),
                );
                for name in [
                    "global-Back",
                    "global-Connections",
                    "remote-open",
                    "global-Account",
                ] {
                    if !detail
                        && matches!(name, "global-Back" | "global-Connections")
                    {
                        continue;
                    }
                    let rect = stage
                        .find(view_header(&state), Id::from(name))
                        .expect(name);
                    assert!(
                        rect.width >= 32. && rect.x + rect.width <= 400.01,
                        "{name} at {scale} was {rect:?}"
                    );
                    if name == "global-Account" {
                        let _ = stage.point(
                            view_header(&state),
                            rect.center_x(),
                            rect.center_y(),
                        );
                        let mut events = stage.press(view_header(&state));
                        events.extend(stage.release(view_header(&state)));
                        assert!(events.iter().any(|m| matches!(
                            m,
                            UiMessage::Settings(
                                SettingsUiMessage::ShowSettings
                            )
                        )));
                    }
                }
            }
        }
    }
}
