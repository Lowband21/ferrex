//! Media-led review and viewing surfaces. The manual/filter editor and the
//! explicit upcoming-change review keep their existing behavior during migration.
#[path = "finite_tenfoot.rs"]
mod finite_tenfoot;
mod review_navigation;
use super::{
    ChannelDefinition, ChannelEntry, ChannelPreview, ChannelSession,
    ChannelSessionStatus, ChannelsMessage, MediaID, State, UiMessage,
    authoring, duration, selected_session, text_probe, upcoming_editable,
};
use crate::{
    domains::ui::{
        theme,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        },
        widgets::image_for::image_for,
    },
    infra::design_tokens::surfaces::SurfaceTokens,
};
use ferrex_model::{ImageSize, SeriesID};
pub use finite_tenfoot::{
    FiniteAction, finite_tenfoot_actions, finite_tenfoot_focus_ids,
    finite_tenfoot_preferred_focus, finite_tenfoot_view,
};
use iced::{
    Alignment, Border, Color, Element, Font, Length, Size, Theme,
    widget::{
        button, column, container, pick_list, responsive, row, scrollable, text,
    },
};
pub(crate) use review_navigation::review_tab;

use iced_aw::menu::{Item, Menu, MenuBar};
use rkyv::option::ArchivedOption;

#[derive(Clone, Copy)]
struct Palette {
    background: Color,
    rail: Color,
    surface: Color,
    line: Color,
    text: Color,
    muted: Color,
    accent: Color,
    radius: f32,
}
impl Palette {
    fn new(state: &State) -> Self {
        let t =
            SurfaceTokens::from_sizes(&state.domains.ui.state.size_provider);
        Self {
            background: t.background(Color::from_rgb8(17, 28, 37)),
            rail: t.surface(Color::from_rgb8(24, 40, 49)),
            surface: t.surface(Color::from_rgb8(32, 53, 64)),
            line: t.border(Color::from_rgb8(65, 88, 99)),
            text: t.primary(Color::from_rgb8(243, 246, 246)),
            muted: t.secondary(Color::from_rgb8(184, 201, 206)),
            accent: theme::design_accent(),
            radius: t.control_radius(
                state.domains.ui.state.size_provider.scale(4.0),
            ),
        }
    }
    fn panel(self, background: Color) -> container::Style {
        container::Style {
            background: Some(background.into()),
            text_color: Some(self.text),
            ..Default::default()
        }
    }
}

fn label<'a>(
    state: &State,
    value: impl iced::widget::text::IntoFragment<'a>,
    size: f32,
) -> iced::widget::Text<'a> {
    // This scoped proportional face does not change the poster atlas or claim a
    // font-family token conversion. Dimensions still follow the user's scale.
    text(value)
        .font(Font::DEFAULT)
        .size(state.domains.ui.state.size_provider.scale_font(size))
}

fn action<'a>(
    state: &State,
    p: Palette,
    title: &'static str,
    message: ChannelsMessage,
    enabled: bool,
    primary: bool,
) -> iced::widget::Button<'a, UiMessage> {
    button(label(state, title, 14.0))
        .padding([7, 11])
        .on_press_maybe(enabled.then(|| message.into()))
        .style(move |_: &Theme, status| {
            let disabled = status == button::Status::Disabled;
            let mut fill = if primary { p.accent } else { p.surface };
            if status == button::Status::Hovered
                || status == button::Status::Pressed
            {
                fill = Color {
                    r: (fill.r + 0.06).min(1.0),
                    g: (fill.g + 0.06).min(1.0),
                    b: (fill.b + 0.06).min(1.0),
                    ..fill
                };
            }
            if disabled {
                fill = p.rail;
            }
            button::Style {
                background: Some(fill.into()),
                text_color: if disabled {
                    Color { a: 0.42, ..p.muted }
                } else if primary {
                    Color::BLACK
                } else {
                    p.text
                },
                border: Border {
                    color: if disabled { p.rail } else { p.line },
                    width: 1.0,
                    radius: p.radius.into(),
                },
                ..Default::default()
            }
        })
}

fn status(
    definition: &ChannelDefinition,
    session: Option<&ChannelSession>,
) -> &'static str {
    if definition.archived {
        return "Archived";
    }
    if definition.preview.entries.is_empty() {
        return "Empty";
    }
    match session.map(|v| v.status) {
        Some(ChannelSessionStatus::Playing) => "Playing",
        Some(ChannelSessionStatus::Paused)
            if session.is_some_and(|v| v.has_started) =>
        {
            "Paused"
        }
        Some(ChannelSessionStatus::Exhausted) => "Finished",
        Some(ChannelSessionStatus::NeedsAttention) => "Needs attention",
        _ => "Ready",
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ChannelChoice<'a> {
    id: uuid::Uuid,
    title: &'a str,
}

impl std::fmt::Display for ChannelChoice<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.title)
    }
}

struct FiniteControl {
    title: &'static str,
    message: ChannelsMessage,
    enabled: bool,
    primary: bool,
    contextual: bool,
}

impl FiniteControl {
    fn new(
        title: &'static str,
        message: ChannelsMessage,
        enabled: bool,
        contextual: bool,
    ) -> Self {
        Self {
            title,
            message,
            enabled,
            primary: contextual,
            contextual,
        }
    }
}

const REVIEW_ACTIONS: &str = "finite-review-actions-open";

fn review_scene(state: &State) -> Option<String> {
    let s = &state.domains.ui.state.channels;
    if state.interface_mode.is_tenfoot()
        || !matches!(state.domains.ui.state.view, super::ViewState::Channels)
        || !s.personal_finite
        || state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.artwork.editor.is_some()
        || !crate::domains::ui::views::library_surface::catalogue_bootstrap::poster_ready(state)
        || !s.available
        || s.upcoming.is_some()
        || s.draft.is_none()
    {
        return None;
    }
    let preview = s
        .save_attempt
        .as_ref()
        .map(|a| &a.preview)
        .or(s.preview.as_ref())?;
    Some(format!(
        "finite-review:{}:{}:{}:{:?}",
        s.epoch,
        s.draft_generation,
        preview.preview_id,
        s.save_attempt.as_ref().map(|a| (a.id, a.phase))
    ))
}

pub(crate) fn finite_review_tab_active(state: &State) -> bool {
    review_scene(state).is_some()
}

pub(super) fn update_review_menu(
    state: &mut State,
    message: super::FiniteReviewMenuMessage,
) -> crate::common::messages::DomainUpdateResult {
    use super::FiniteReviewMenuMessage as M;
    use crate::common::{input_focus, messages::DomainUpdateResult};
    let (M::Toggle(scene) | M::Close(scene) | M::Pick(scene, _)) = &message;
    if review_scene(state).as_ref() != Some(scene) {
        return DomainUpdateResult::task(iced::Task::none());
    }
    let open = state.domains.ui.state.channels.finite_review_menu.as_ref()
        == Some(scene);
    match message {
        M::Toggle(scene) if !open => {
            state.domains.ui.state.channels.finite_review_menu = Some(scene);
            DomainUpdateResult::task(iced::Task::none())
        }
        M::Close(_) if !open => DomainUpdateResult::task(iced::Task::none()),
        M::Toggle(_) | M::Close(_) => {
            state.domains.ui.state.channels.finite_review_menu = None;
            DomainUpdateResult::task(input_focus::main(REVIEW_ACTIONS))
        }
        M::Pick(_, action) if open => {
            let s = &state.domains.ui.state.channels;
            let phase = s.save_attempt.as_ref().map(|a| a.phase);
            let editable = !s.busy
                && s.commands.pending.is_none()
                && s.save_attempt.is_none()
                && s.preview_request.is_none()
                && s.archive_request.is_none();
            let enabled = match action.as_ref() {
                ChannelsMessage::EditDraft
                | ChannelsMessage::Preview
                | ChannelsMessage::Cancel => phase.is_none() && editable,
                ChannelsMessage::ReviewSaved => {
                    phase == Some(authoring::Phase::ReadbackRequired) && !s.busy
                }
                _ => false,
            };
            if !enabled {
                return DomainUpdateResult::task(iced::Task::none());
            }
            state.domains.ui.state.channels.finite_review_menu = None;
            // The original reducer still owns every action and write gate.
            super::update(state, *action)
        }
        M::Pick(..) => DomainUpdateResult::task(iced::Task::none()),
    }
}

fn finite_control<'a>(
    state: &'a State,
    p: Palette,
    control: &FiniteControl,
) -> Element<'a, UiMessage> {
    finite_control_message(state, p, control, control.message.clone().into())
}
fn finite_control_message<'a>(
    state: &'a State,
    p: Palette,
    control: &FiniteControl,
    message: UiMessage,
) -> Element<'a, UiMessage> {
    let button = action(
        state,
        p,
        control.title,
        control.message.clone(),
        control.enabled,
        control.primary,
    )
    .on_press_maybe(control.enabled.then_some(message.clone()));
    let button = if control.contextual {
        button.style(
            ControlStyle::new(&state.domains.ui.state.size_provider)
                .contextual()
                .button(ControlRole::Primary, ControlState::default()),
        )
    } else {
        button
    };
    if control.enabled
        && let Some(scene) = review_scene(state)
    {
        use crate::domains::ui::widgets::keyboard_action::{
            keyboard_action_with_id, keyboard_action_with_id_and_focus_ring,
        };
        let scale = state.domains.ui.state.size_provider.scale;
        let id = format!("{scene}:{}", control.title);
        if control.primary {
            let linear = p.accent.into_linear();
            let luminance =
                0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
            let color = if luminance > 0.179 {
                Color::BLACK
            } else {
                Color::WHITE
            };
            keyboard_action_with_id_and_focus_ring(
                button, message, scale, id, color,
            )
        } else {
            keyboard_action_with_id(button, message, scale, id)
        }
    } else {
        button.into()
    }
}

fn finite_actions_menu<'a>(
    state: &'a State,
    p: Palette,
    controls: &[FiniteControl],
    identity: String,
    width: f32,
) -> Element<'a, UiMessage> {
    if review_scene(state).is_none() {
        return finite_pointer_actions_menu(
            state, p, controls, identity, width,
        );
    }
    let sizes = &state.domains.ui.state.size_provider;
    let message: UiMessage = ChannelsMessage::FiniteReviewMenu(
        super::FiniteReviewMenuMessage::Toggle(identity),
    )
    .into();
    let trigger = button(
        row![
            label(state, "Actions", 14.0),
            crate::common::ui_utils::icon_text_with_size(
                lucide_icons::Icon::ChevronDown,
                sizes.icon.sm
            ),
        ]
        .spacing(sizes.scale(4.0))
        .align_y(Alignment::Center),
    )
    .padding([7, 11])
    .on_press(message.clone())
    .style(theme::Button::HeaderMenuSecondary.style());
    crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
        trigger,
        message,
        sizes.scale,
        REVIEW_ACTIONS,
    )
}

fn finite_pointer_actions_menu<'a>(
    state: &'a State,
    p: Palette,
    controls: &[FiniteControl],
    identity: String,
    width: f32,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let trigger = button(
        row![
            label(state, "Actions", 14.0),
            crate::common::ui_utils::icon_text_with_size(
                lucide_icons::Icon::ChevronDown,
                sizes.icon.sm,
            ),
        ]
        .spacing(sizes.scale(4.0))
        .align_y(Alignment::Center),
    )
    .padding([7, 11])
    .style(theme::Button::HeaderMenuSecondary.style());
    // Menu items share the roomy controls' native buttons and enablement gates,
    // including visible disabled states.
    let items = controls
        .iter()
        .filter(|control| !control.primary)
        .map(|control| {
            Item::new(
                container(finite_control(state, p, control))
                    .width(Length::Fill),
            )
        })
        .collect();
    let menu = MenuBar::new(vec![Item::with_menu(
        trigger,
        Menu::new(items).max_width(width).spacing(0.0).offset(0.0),
    )])
    .spacing(0.0)
    .height(Length::Shrink)
    .close_on_item_click(true)
    .close_on_background_click(true);
    crate::domains::ui::widgets::pick_list_scope::dismiss_native_menu_on_escape(
        identity, menu,
    )
}

/// Keep unsupported authoring stages in the existing editor. Review always
/// prefers the immutable in-flight snapshot over a mutable draft or preview.
pub(super) fn view(state: &State) -> Option<Element<'_, UiMessage>> {
    let s = &state.domains.ui.state.channels;
    if !s.available || s.upcoming.is_some() {
        return None;
    }
    let preview = s
        .save_attempt
        .as_ref()
        .map(|a| &a.preview)
        .or(s.preview.as_ref());
    let definition = s.definitions.iter().find(|d| Some(d.id) == s.selected);
    let reviewing = s.draft.is_some() && preview.is_some();
    if !reviewing && (s.draft.is_some() || definition.is_none()) {
        return None;
    }
    Some(
        responsive(move |bounds| surface(state, preview, definition, bounds))
            .into(),
    )
}

fn surface<'a>(
    state: &'a State,
    preview: Option<&'a ChannelPreview>,
    definition: Option<&'a ChannelDefinition>,
    bounds: Size,
) -> Element<'a, UiMessage> {
    let s = &state.domains.ui.state.channels;
    let reviewing = s.draft.is_some() && preview.is_some();
    let p = Palette::new(state);
    let sizes = &state.domains.ui.state.size_provider;
    let (compact, short) = super::viewport_modes(state, bounds);
    let editable = !s.busy
        && s.commands.pending.is_none()
        && s.save_attempt.is_none()
        && s.preview_request.is_none()
        && s.archive_request.is_none();
    let mut rail = column![label(state, "CHANNELS", 12.0).color(p.muted)]
        .spacing(sizes.scale(6.0));
    for d in &s.definitions {
        let session = s.mode.sessions.iter().find(|v| v.channel_id == d.id);
        let selected = !reviewing && s.selected == Some(d.id);
        let probe = text_probe::enabled(s.text_probe_fixture);
        rail = rail.push(
            button(
                column![
                    text_probe::label(
                        probe,
                        d.id,
                        "title",
                        label(state, &d.preview.request.title, 15.0)
                    ),
                    text_probe::label(
                        probe,
                        d.id,
                        "status",
                        label(state, status(d, session), 12.0).color(p.muted)
                    ),
                ]
                .spacing(4),
            )
            .width(Length::Fill)
            .padding(10)
            .on_press_maybe(
                editable.then(|| ChannelsMessage::Select(d.id).into()),
            )
            .style(move |_: &Theme, button_status| button::Style {
                background: Some(
                    if selected || button_status == button::Status::Hovered {
                        p.surface
                    } else {
                        p.rail
                    }
                    .into(),
                ),
                text_color: if button_status == button::Status::Disabled {
                    Color { a: 0.55, ..p.text }
                } else {
                    p.text
                },
                border: Border {
                    color: if selected { p.accent } else { p.rail },
                    width: 1.0,
                    radius: p.radius.into(),
                },
                ..Default::default()
            }),
        );
    }
    let library = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|l| l.enabled);
    if let Some(library) = library {
        rail = rail.push(
            action(
                state,
                p,
                "New channel",
                ChannelsMessage::New(library.id),
                editable,
                false,
            )
            .width(Length::Fill),
        );
    }
    // Keep both navigation trees in place during reflow, including the rail's
    // scroll state. Compact navigation shares the same selected ID/messages.
    let rail = container(scrollable(rail).height(Length::Fill))
        .padding(if compact { 0.0 } else { sizes.scale(12.0) })
        .width(if compact { 0.0 } else { sizes.scale(200.0) })
        .height(Length::Fill)
        .clip(true)
        .style(move |_| p.panel(p.rail));
    let choices: Vec<_> = s
        .definitions
        .iter()
        .map(|d| ChannelChoice {
            id: d.id,
            title: &d.preview.request.title,
        })
        .collect();
    let selected = choices
        .iter()
        .find(|choice| !reviewing && Some(choice.id) == s.selected)
        .cloned();
    let placeholder = if reviewing {
        "Review program"
    } else {
        "Channels"
    };
    let selector: Element<'_, UiMessage> = if editable {
        crate::domains::ui::widgets::pick_list_scope::dismiss_on_escape(
            if compact {
                "finite-channel-selector"
            } else {
                "finite-channel-selector-hidden"
            },
            pick_list(choices, selected, |choice| {
                ChannelsMessage::Select(choice.id).into()
            })
            .placeholder(placeholder)
            .text_size(sizes.scale_font(15.0))
            .padding(10)
            .width(Length::Fill),
        )
    } else {
        button(label(
            state,
            selected.as_ref().map_or(placeholder, |choice| choice.title),
            15.0,
        ))
        .padding(10)
        .width(Length::Fill)
        .style(theme::Button::Disabled.style())
        .into()
    };
    let mut navigation = row![selector].spacing(sizes.scale(8.0));
    if let Some(library) = library {
        navigation = navigation.push(action(
            state,
            p,
            "New channel",
            ChannelsMessage::New(library.id),
            editable,
            false,
        ));
    }
    let selector = container(navigation)
        .padding(if compact { sizes.scale(12.0) } else { 0.0 })
        .height(if compact {
            Length::Shrink
        } else {
            Length::Fixed(0.0)
        })
        .width(Length::Fill)
        .clip(true);
    let (title, subtitle) = if reviewing {
        let preview = preview.unwrap();
        (
            &preview.request.title,
            format!(
                "Review program · {} entries · Resumable · Stops at end",
                preview.entries.len()
            ),
        )
    } else {
        let d = definition.unwrap();
        (
            &d.preview.request.title,
            format!(
                "{} · Resumable · Stops at end",
                status(d, selected_session(s))
            ),
        )
    };
    let header = row![
        column![
            label(state, title, 25.0),
            label(state, subtitle, 13.0).color(p.muted)
        ]
        .spacing(5)
        .width(Length::Fill),
        action(
            state,
            p,
            "Refresh",
            ChannelsMessage::Refresh,
            !s.busy
                && s.preview_request.is_none()
                && s.archive_request.is_none()
                && s.save_attempt.as_ref().is_none_or(|a| matches!(
                    a.phase,
                    authoring::Phase::Unknown
                        | authoring::Phase::ReadbackRequired
                )),
            false
        )
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    let mut content = column![].spacing(sizes.scale(8.0));
    if let Some(d) = definition.filter(|_| !reviewing) {
        use crate::domains::ui::artwork::{self, Entity, Variant};
        content = content.push(
            row![
                artwork::entity_image(
                    state,
                    Entity::Channel(d.id),
                    Variant::Poster,
                    None,
                    sizes.scale(80.0),
                    sizes.scale(120.0)
                ),
                artwork::entry(
                    state,
                    Entity::Channel(d.id),
                    &d.preview.request.title,
                    editable
                )
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    for attempt in &s.unresolved_saves {
        content = content.push(
            row![
                label(
                    state,
                    format!(
                        "Save not confirmed · {}",
                        attempt.preview.request.title
                    ),
                    14.0
                )
                .width(Length::Fill),
                action(
                    state,
                    p,
                    "Retry save",
                    ChannelsMessage::RetryRetainedSave(attempt.id),
                    editable,
                    false
                )
            ]
            .spacing(8),
        );
    }
    // An in-flight Save has its own fixed recovery region. Keep diagnostic
    // transport wording in State instead of repeating it above the program.
    let unhandled_error = s.error.as_ref().filter(|_| s.save_attempt.is_none());
    for notice in [
        s.preview_notice.as_ref(),
        s.runtime_notice.as_ref(),
        unhandled_error,
    ]
    .into_iter()
    .flatten()
    {
        content = content.push(label(state, notice, 13.0).color(p.muted));
    }
    if s.upcoming_applied {
        content = content.push(
            label(state, "Upcoming changes applied to this session.", 13.0)
                .color(p.muted),
        );
    }
    if s.commands.pending.is_some() && !s.busy {
        content = content.push(
            row![
                action(
                    state,
                    p,
                    "Retry",
                    ChannelsMessage::RetryCommand,
                    true,
                    true
                ),
                action(
                    state,
                    p,
                    "Reload channels",
                    ChannelsMessage::Recover,
                    true,
                    false
                )
            ]
            .spacing(8),
        );
    }
    let footer: Element<'_, UiMessage>;
    let mut popup = None;
    let mut popup_scene = None;
    if reviewing {
        let preview = preview.unwrap();
        for warning in &preview.warnings {
            content = content.push(label(state, warning, 13.0).color(p.muted));
        }
        for (index, entry) in preview.entries.iter().enumerate() {
            content =
                content.push(entry_row(state, p, entry, index, false, None));
        }
        let phase = s.save_attempt.as_ref().map(|a| a.phase);
        let (heading, explanation, save_label) = match phase {
            Some(authoring::Phase::Pending) => (
                "Saving…",
                "The reviewed program is held while this save completes.",
                "Save channel",
            ),
            Some(authoring::Phase::Unknown) => (
                "Save not confirmed",
                "Your program is retained. Retry uses the same save request.",
                "Retry save",
            ),
            Some(authoring::Phase::Verifying) => (
                "Checking saved channel…",
                "Waiting for the saved program to be verified.",
                "Save channel",
            ),
            Some(authoring::Phase::ReadbackRequired) => (
                "Saved channel needs verification",
                "Verify checks the saved result without saving again.",
                "Verify saved channel",
            ),
            None => (
                "Ready to save",
                "Playback starts only when you choose Start channel.",
                "Save channel",
            ),
        };
        let save_enabled = !s.busy
            && s.commands.pending.is_none()
            && phase.is_none_or(|phase| {
                matches!(
                    phase,
                    authoring::Phase::Unknown
                        | authoring::Phase::ReadbackRequired
                )
            });
        let mut controls = vec![FiniteControl {
            title: save_label,
            message: ChannelsMessage::Save,
            enabled: save_enabled,
            primary: true,
            contextual: false,
        }];
        if phase.is_none() {
            controls.extend([
                FiniteControl::new(
                    "Edit program",
                    ChannelsMessage::EditDraft,
                    editable,
                    false,
                ),
                FiniteControl::new(
                    "Refresh preview",
                    ChannelsMessage::Preview,
                    editable,
                    false,
                ),
                FiniteControl::new(
                    "Cancel",
                    ChannelsMessage::Cancel,
                    editable,
                    false,
                ),
            ]);
        } else if phase == Some(authoring::Phase::ReadbackRequired) {
            controls.push(FiniteControl::new(
                "Review current channel",
                ChannelsMessage::ReviewSaved,
                !s.busy,
                false,
            ));
        }
        let copy = column![
            label(state, heading, 16.0),
            label(state, explanation, 13.0).color(p.muted),
        ]
        .spacing(6);
        let editing = s.draft.as_ref().is_some_and(|d| d.editing.is_some());
        let lineup_copy = || {
            label(state, "Resume keeps your current lineup. Exit playback before starting the saved revision.", 13.0).color(p.muted)
        };
        if short && let Some(scene) = review_scene(state) {
            if s.finite_review_menu.as_ref() == Some(&scene) {
                let entries =
                    controls.iter().filter(|control| !control.primary).fold(
                        column![].spacing(sizes.scale(2.0)),
                        |entries, control| {
                            let message = ChannelsMessage::FiniteReviewMenu(
                                super::FiniteReviewMenuMessage::Pick(
                                    scene.clone(),
                                    Box::new(control.message.clone()),
                                ),
                            )
                            .into();
                            entries.push(
                                container(finite_control_message(
                                    state, p, control, message,
                                ))
                                .width(Length::Fill),
                            )
                        },
                    );
                popup = Some(
                    container(
                        scrollable(entries).id("finite-review-menu-scroll"),
                    )
                    .padding(sizes.scale(4.0))
                    .width(bounds.width.min(sizes.scale(240.0)))
                    .max_height((bounds.height - sizes.scale(16.0)).max(1.0))
                    .style(theme::Container::HeaderAccent.style())
                    .into(),
                );
                popup_scene = Some(scene);
            }
        }
        if short {
            // Explanations belong to the scroll body. The same immutable Save
            // and secondary messages/gates remain in one compact action row.
            content = content.push(copy);
            if editing {
                content = content.push(lineup_copy());
            }
            let concise = if phase == Some(authoring::Phase::ReadbackRequired) {
                "Needs verification"
            } else if phase == Some(authoring::Phase::Verifying) {
                "Checking save…"
            } else {
                heading
            };
            let mut bar = row![
                finite_control(state, p, &controls[0]),
                label(state, concise, 16.0).width(Length::Fill),
            ]
            .spacing(sizes.scale(8.0))
            .align_y(Alignment::Center);
            if controls.len() > 1 {
                bar = bar.push(finite_actions_menu(
                    state,
                    p,
                    &controls,
                    review_scene(state).unwrap_or_default(),
                    bounds.width.min(sizes.scale(240.0)),
                ));
            }
            footer = bar.width(Length::Fill).into();
        } else {
            let controls =
                controls.iter().fold(row![].spacing(8), |row, control| {
                    row.push(finite_control(state, p, control))
                });
            let mut full = copy.push(controls.wrap());
            if editing {
                full = full.push(lineup_copy());
            }
            footer = full.into();
        }
    } else {
        let d = definition.unwrap();
        let session = selected_session(s);
        let entries = session
            .map(|s| s.lineup.entries.as_slice())
            .unwrap_or(&d.preview.entries);
        let cursor = session.filter(|v| v.has_started).map(|v| v.cursor);
        if let Some(session) =
            session.filter(|v| v.lineup.definition_revision != d.revision)
        {
            content = content.push(
                label(
                    state,
                    format!(
                        "Viewing revision {} · Saved revision {}",
                        session.lineup.definition_revision, d.revision
                    ),
                    13.0,
                )
                .color(p.muted),
            );
        }
        for (index, entry) in entries.iter().enumerate() {
            let position =
                session.filter(|s| s.cursor == index).map(|s| s.position_ms);
            content = content.push(entry_row(
                state,
                p,
                entry,
                index,
                cursor == Some(index),
                position,
            ));
        }
        if entries.is_empty() {
            content = content.push(label(state, "No playable entries", 16.0));
        }
        let idle =
            !s.busy && s.commands.pending.is_none() && s.save_attempt.is_none();
        // One inventory owns message, order, enablement and contextual role in
        // both the roomy controls and the short-height Actions menu.
        let mut controls = Vec::new();
        if !d.archived && !d.preview.entries.is_empty() {
            let (title, message) = if s.mode.mode.active_channel_id.is_some()
                && s.mode.mode.active_channel_id != s.selected
            {
                ("Switch channel", ChannelsMessage::Switch)
            } else if session.is_some_and(|v| {
                v.status != ChannelSessionStatus::Exhausted && v.has_started
            }) {
                ("Resume channel", ChannelsMessage::Resume)
            } else {
                ("Start channel", ChannelsMessage::Start)
            };
            controls.push(FiniteControl::new(title, message, idle, true));
            if s.mode.mode.active_channel_id == s.selected {
                controls.push(FiniteControl::new(
                    "Next item",
                    ChannelsMessage::Next,
                    idle && session.is_some_and(|v| {
                        v.ticket.is_some()
                            && v.status != ChannelSessionStatus::Exhausted
                    }),
                    false,
                ));
                controls.push(FiniteControl::new(
                    "Exit channels",
                    ChannelsMessage::Exit,
                    idle,
                    false,
                ));
            }
            if session
                .is_some_and(|v| v.lineup.definition_revision != d.revision)
                && authoring::can_install_definition(s, d)
            {
                controls.push(FiniteControl::new(
                    "Start updated lineup",
                    ChannelsMessage::Start,
                    idle,
                    false,
                ));
            }
        }
        controls.push(FiniteControl::new(
            "Edit program",
            ChannelsMessage::Edit,
            editable,
            false,
        ));
        controls.push(FiniteControl::new(
            if d.archived { "Unarchive" } else { "Archive" },
            ChannelsMessage::Archive,
            editable,
            false,
        ));
        if session.is_some() && !d.archived {
            controls.push(FiniteControl::new(
                "Edit upcoming",
                ChannelsMessage::BeginTailEdit,
                idle && upcoming_editable(s),
                false,
            ));
        }
        let position = session.map(|v| v.position_ms).unwrap_or(0);
        let clock = format!(
            "{} · {}:{:02}",
            status(d, session),
            position / 60_000,
            position / 1000 % 60,
        );
        footer = if short {
            let mut bar =
                row![].spacing(sizes.scale(8.0)).align_y(Alignment::Center);
            if let Some(primary) =
                controls.iter().find(|control| control.primary)
            {
                bar = bar.push(finite_control(state, p, primary));
            }
            bar.push(label(state, clock, 16.0).width(Length::Fill))
                .push(finite_actions_menu(
                    state,
                    p,
                    &controls,
                    format!(
                        "finite-channel-actions:{}:{}:{}",
                        s.epoch, d.id, d.revision
                    ),
                    bounds.width.min(sizes.scale(240.0)),
                ))
                .width(Length::Fill)
                .into()
        } else {
            let controls = controls
                .iter()
                .fold(row![].spacing(sizes.scale(8.0)), |row, control| {
                    row.push(finite_control(state, p, control))
                });
            column![label(state, clock, 16.0), controls.wrap()]
                .spacing(sizes.scale(6.0))
                .into()
        };
    }
    // A tall title must compete for scroll space, never with essential actions.
    // This hierarchy stays the same at every size, retaining the body offset.
    let body = column![
        selector,
        container(header).padding([12, 16]),
        container(content).padding([0, 16]).width(Length::Fill),
    ]
    .width(Length::Fill);
    let details = column![
        scrollable(body)
            .id("finite-channel-body")
            .height(Length::Fill),
        // Recovery copy or additional controls can exceed a short viewport.
        // Bound their actual scroll region while reserving body space; there
        // is no inferred footer height or minimum supported window size.
        container(
            scrollable(footer)
                .id("finite-channel-controls")
                .width(Length::Fill),
        )
        .max_height(bounds.height * if short { 0.4 } else { 0.75 })
        .padding(if short {
            [sizes.scale(6.0), sizes.scale(12.0)]
        } else {
            [10.0, 16.0]
        })
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: Border {
                color: p.line,
                width: 1.0,
                ..Default::default()
            },
            ..p.panel(p.rail)
        })
    ]
    .width(Length::Fill)
    .height(Length::Fill);
    let page = container(row![rail, details].height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| p.panel(p.background))
        .into();
    if reviewing {
        let close = ChannelsMessage::FiniteReviewMenu(
            super::FiniteReviewMenuMessage::Close(
                review_scene(state).unwrap_or_default(),
            ),
        )
        .into();
        crate::domains::ui::views::browse_controls::native::popup_host(
            page,
            popup,
            popup_scene.as_ref().map(|_| REVIEW_ACTIONS),
            close,
        )
    } else {
        page
    }
}

fn entry_row<'a>(
    state: &'a State,
    p: Palette,
    entry: &'a ChannelEntry,
    index: usize,
    current: bool,
    position: Option<u64>,
) -> Element<'a, UiMessage> {
    entry_row_with_mode(state, p, entry, index, current, position, false)
}
fn entry_row_with_mode<'a>(
    state: &'a State,
    p: Palette,
    entry: &'a ChannelEntry,
    index: usize,
    current: bool,
    position: Option<u64>,
    tenfoot: bool,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let accessor = &state.domains.ui.state.repo_accessor;
    let (art_media, identity) = match entry.media_id {
        MediaID::Episode(_) => accessor
            .get_episode_yoke(&entry.media_id)
            .ok()
            .map(|yoke| {
                let episode = yoke.get();
                (
                    MediaID::Series(SeriesID(episode.series_id.0)),
                    format!(
                        "S{:02} E{:02}",
                        episode.details.season_number,
                        episode.details.episode_number
                    ),
                )
            })
            .unwrap_or((entry.source_media_id, "Episode".into())),
        MediaID::Movie(_) => (entry.media_id, "Movie".into()),
        MediaID::Series(_) => (entry.media_id, "Series".into()),
        _ => (entry.media_id, "Media".into()),
    };
    let iid = match art_media {
        MediaID::Movie(_) => {
            accessor.get_movie_yoke(&art_media).ok().and_then(|v| {
                match v.get().details.primary_poster_iid {
                    ArchivedOption::Some(iid) => Some(iid),
                    ArchivedOption::None => None,
                }
            })
        }
        MediaID::Series(_) => accessor
            .get_series_yoke(&art_media)
            .ok()
            .and_then(|v| match v.get().details.primary_poster_iid {
                ArchivedOption::Some(iid) => Some(iid),
                ArchivedOption::None => None,
            }),
        _ => None,
    };
    let poster = image_for(*art_media.as_uuid())
        .iid(iid)
        .skip_request(iid.is_none())
        .request_size(ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ))
        .display_size(
            sizes.scale(if tenfoot { 120.0 } else { 76.0 }),
            sizes.scale(if tenfoot { 180.0 } else { 114.0 }),
        )
        .radius(sizes.scale(3.0))
        .item_identity(format!("channel-occurrence:{}", entry.occurrence_id))
        .tight_bounds()
        .hover_scale_enabled(false)
        .context_menu(false)
        .priority(ferrex_core::player_prelude::Priority::Visible);
    let mut description = column![
        label(state, &entry.title, if tenfoot { 28.0 } else { 18.0 }),
        label(
            state,
            format!(
                "{}{}",
                identity,
                if entry.locked { " · Kept" } else { "" }
            ),
            if tenfoot { 24.0 } else { 12.0 }
        )
        .color(p.muted)
    ]
    .spacing(5)
    .width(Length::Fill);
    if current {
        let ms = position.unwrap_or(0);
        description = description.push(
            label(
                state,
                format!("Saved position {}:{:02}", ms / 60_000, ms / 1000 % 60),
                if tenfoot { 24.0 } else { 12.0 },
            )
            .color(p.accent),
        );
    }
    container(
        row![
            label(
                state,
                format!("{:02}", index + 1),
                if tenfoot { 24.0 } else { 13.0 }
            )
            .color(if current { p.accent } else { p.muted })
            .width(sizes.scale(if tenfoot { 48.0 } else { 24.0 })),
            poster,
            description,
            label(
                state,
                duration(entry.duration_ms),
                if tenfoot { 24.0 } else { 13.0 }
            )
            .color(p.muted)
            .width(sizes.scale(135.0))
            .align_x(iced::alignment::Horizontal::Right)
        ]
        .spacing(sizes.scale(12.0))
        .align_y(Alignment::Center),
    )
    .padding(if tenfoot {
        [sizes.scale(16.0), sizes.scale(18.0)]
    } else {
        [6.0, 10.0]
    })
    .width(Length::Fill)
    .style(move |_| container::Style {
        border: Border {
            color: if current { p.accent } else { p.line },
            width: 1.0,
            ..Default::default()
        },
        ..p.panel(if current { p.surface } else { p.background })
    })
    .into()
}

#[cfg(test)]
#[path = "presentation/keyboard_tests.rs"]
mod keyboard_tests;
