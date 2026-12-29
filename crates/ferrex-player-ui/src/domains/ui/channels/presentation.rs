//! Programme and preview boards for fixed lineups. The editor and
//! upcoming-change review live in `lineup` and `lineup::changes`.
#[path = "finite_tenfoot.rs"]
mod finite_tenfoot;
mod review_navigation;
use super::{
    ChannelDefinition, ChannelEntry, ChannelPreview, ChannelSession,
    ChannelSessionStatus, ChannelsMessage, State, UiMessage, authoring,
    duration, lineup, selected_session, text_probe, upcoming_editable,
};
use crate::domains::ui::views::components::metadata::{fact, media_icon};
use crate::{
    domains::ui::theme, infra::design_tokens::surfaces::SurfaceTokens,
};
use ferrex_model::MediaID;
use ferrex_player_kit::{Icon, item, menu, picture, popup, tone, word};
pub use finite_tenfoot::{finite_tenfoot_preferred_focus, finite_tenfoot_view};
use iced::{
    Alignment, Border, Color, Element, Font, Length, Size, Theme,
    widget::{
        button, column, container, pick_list, responsive, row, scrollable, text,
    },
};
pub(crate) use review_navigation::review_tab;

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
            background: t.background(tone::canvas()),
            rail: t.surface(tone::panel()),
            surface: t.surface(tone::selected()),
            line: t.border(tone::seam_strong()),
            text: t.primary(word::text()),
            muted: t.secondary(word::soft()),
            accent: theme::design_accent(),
            radius: t.control_radius(0.0),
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
    text(value)
        .size(state.domains.ui.state.size_provider.scale_font(size))
        .font(Font::with_name("Inter"))
        .shaping(text::Shaping::Advanced)
}

fn action<'a>(
    state: &State,
    title: &'static str,
    message: ChannelsMessage,
    enabled: bool,
    primary: bool,
) -> iced::widget::Button<'a, UiMessage> {
    use crate::domains::ui::views::components::primitives::{
        ControlRole, ControlState, ControlStyle,
    };
    let sizes = &state.domains.ui.state.size_provider;
    let role = if primary {
        ControlRole::Primary
    } else {
        ControlRole::Secondary
    };
    let controls = if state.interface_mode.is_tenfoot() {
        ControlStyle::couch(sizes)
    } else {
        ControlStyle::desktop(sizes)
    };
    button(label(state, title, 14.).font(role.font()))
        .padding([sizes.scale(7.), sizes.scale(11.)])
        .on_press_maybe(enabled.then(|| message.into()))
        .style(controls.button(role, ControlState::default()))
}

fn lineup_status(
    s: &super::ChannelsState,
    d: &ChannelDefinition,
) -> &'static str {
    if !d.archived && s.personal.guide.shared(d.id) {
        "Shared progress"
    } else {
        status(d, s.mode.sessions.iter().find(|v| v.channel_id == d.id))
    }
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
        Some(ChannelSessionStatus::Playing) => "In progress",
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

fn start_label(session: Option<&ChannelSession>) -> &'static str {
    if session.is_some_and(|s| s.status == ChannelSessionStatus::Exhausted) {
        "Start again"
    } else {
        "Start channel"
    }
}

fn skip_label(session: Option<&ChannelSession>) -> Option<&'static str> {
    let session = session?;
    if session.ticket.is_none()
        || session.status == ChannelSessionStatus::Exhausted
    {
        return None;
    }
    Some(
        if session.cursor.saturating_add(1) >= session.lineup.entries.len() {
            "Skip last title"
        } else {
            "Next title"
        },
    )
}

/// The same playback choices drive every finite lineup layout. The key keeps
/// controller focus stable while availability, labels and positions change.
fn playback_controls(
    s: &super::ChannelsState,
    d: &ChannelDefinition,
    idle: bool,
) -> Vec<(&'static str, FiniteControl)> {
    use ferrex_core::api::types::sharing::ChannelProgress;
    let mut controls = Vec::new();
    let mut add = |key, title, message, enabled, primary| {
        controls
            .push((key, FiniteControl::new(title, message, enabled, primary)));
    };
    if d.archived {
        return controls;
    }
    let mode = s.personal.guide.progress(d.id);
    if mode == Some(ChannelProgress::Shared) {
        add(
            "together",
            "Play together",
            ChannelsMessage::Resume,
            idle,
            true,
        );
        return controls;
    }
    let takeover = lineup::takeover(s);
    if let Some(command) = takeover.clone() {
        if mode == Some(ChannelProgress::Individual) {
            add("join", "Join playback", ChannelsMessage::Resume, idle, true);
        }
        add(
            "takeover",
            "Move playback here",
            command,
            idle,
            mode.is_none(),
        );
    }
    let session = selected_session(s);
    let resumable = session.is_some_and(|v| {
        v.has_started
            && v.status != ChannelSessionStatus::Exhausted
            && !v.lineup.entries.is_empty()
    });
    let update = s.saved_order();
    let reviewing_first = !resumable && update.is_some();
    if takeover.is_none()
        && !reviewing_first
        && (resumable || !d.preview.entries.is_empty())
    {
        let (key, title, message) = if s.mode.mode.active_channel_id.is_some()
            && s.mode.mode.active_channel_id != s.selected
        {
            ("switch", "Switch channel", ChannelsMessage::Switch)
        } else if resumable {
            ("resume", "Resume channel", ChannelsMessage::Resume)
        } else {
            ("start", start_label(session), ChannelsMessage::Start)
        };
        add(key, title, message, idle, true);
        if mode == Some(ChannelProgress::Individual) {
            add(
                "solo",
                "Play on my own",
                ChannelsMessage::PlayAlone,
                idle,
                false,
            );
        }
    }
    if s.mode.mode.active_channel_id == s.selected {
        if let (Some(label), Some(delivery)) =
            (skip_label(session), s.guide_delivery())
        {
            add(
                "next",
                label,
                ChannelsMessage::GuideNext(lineup::GuideAdvance::Request(
                    delivery,
                )),
                idle,
                false,
            );
        }
        add("exit", "Exit channel", ChannelsMessage::Exit, idle, false);
    }
    if let Some(order) = update {
        add(
            "review-updated",
            "Review updated lineup",
            ChannelsMessage::SavedOrder(lineup::OrderAction::Review(order)),
            idle,
            reviewing_first && takeover.is_none(),
        );
    }
    controls
}

fn board_controls(
    s: &super::ChannelsState,
    d: &ChannelDefinition,
) -> Vec<FiniteControl> {
    let session = selected_session(s);
    let editable = !s.busy
        && s.commands.pending.is_none()
        && s.save_attempt.is_none()
        && s.preview_request.is_none()
        && s.archive_request.is_none();
    let idle =
        !s.busy && s.commands.pending.is_none() && s.save_attempt.is_none();
    let mut controls = playback_controls(s, d, idle)
        .into_iter()
        .map(|(_, control)| control)
        .collect::<Vec<_>>();
    if s.personal.guide.can_edit(d.id) {
        controls.push(FiniteControl::new(
            "Edit saved lineup",
            ChannelsMessage::Edit,
            editable,
            false,
        ));
        if s.mode.mode.active_channel_id != Some(d.id) {
            controls.push(FiniteControl::new(
                if d.archived { "Restore" } else { "Archive" },
                ChannelsMessage::Archive,
                s.can_archive(),
                false,
            ));
        }
    }
    if !s.selected_shares_progress()
        && session.is_some_and(super::has_editable_upcoming)
        && !d.archived
    {
        controls.push(FiniteControl::new(
            "Edit upcoming",
            ChannelsMessage::BeginTailEdit,
            idle && upcoming_editable(s),
            false,
        ));
    }
    controls
}

// Short windows show the selected channel once, in the switcher. Keep
// secondary tools inside its Actions menu, leaving room for the current row.
fn short_board_controls(
    state: &State,
    d: &ChannelDefinition,
) -> Vec<FiniteControl> {
    let s = &state.domains.ui.state.channels;
    let mut choices = board_controls(s, d);
    let enabled = !s.busy
        && s.commands.pending.is_none()
        && s.save_attempt.is_none()
        && s.preview_request.is_none()
        && s.archive_request.is_none();
    choices.push(FiniteControl::new(
        "Refresh",
        ChannelsMessage::Refresh,
        enabled,
        false,
    ));
    if let Some(library) = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|l| l.enabled)
    {
        choices.push(FiniteControl::new(
            "Build a lineup",
            ChannelsMessage::New(library.id),
            enabled,
            false,
        ));
    }
    choices
}

struct FiniteControl {
    title: &'static str,
    message: ChannelsMessage,
    enabled: bool,
    primary: bool,
}

impl FiniteControl {
    fn new(
        title: &'static str,
        message: ChannelsMessage,
        enabled: bool,
        primary: bool,
    ) -> Self {
        Self {
            title,
            message,
            enabled,
            primary,
        }
    }
}

const REVIEW_ACTIONS: &str = "finite-review-actions-open";

fn review_scene(state: &State) -> Option<String> {
    state.domains.ui.state.channels.review_preview()?;
    menu_scene(state)
}
fn menu_scene(state: &State) -> Option<String> {
    let s = &state.domains.ui.state.channels;
    if state.interface_mode.is_tenfoot()
        || !matches!(state.domains.ui.state.view, super::ViewState::Channels)
        || !s.personal_finite
        || state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.artwork.editor.is_some()
        || !super::lineup_ready(state)
        || (!s.available && s.save_attempt.is_none())
        || s.upcoming.is_some()
        || s.lineup.pending.is_some()
        || s.lineup.archive.is_some()
        || s.ending_lineup().is_some()
        || s.reviewing_saved_order().is_some()
    {
        return None;
    }
    if !s.lineup_form_open() {
        let d = s.definitions.iter().find(|d| Some(d.id) == s.selected)?;
        return Some(format!(
            "finite-programme:{}:{}:{}:{:?}:{}:{}",
            s.epoch,
            d.id,
            d.revision,
            selected_session(s).map(|v| (v.id, v.revision)),
            s.mode.mode.revision,
            s.mode.mode.generation
        ));
    }
    let preview = s.review_preview()?;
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
    if menu_scene(state).as_ref() != Some(scene) {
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
            let enabled = if !s.lineup_form_open() {
                s.definitions
                    .iter()
                    .find(|d| Some(d.id) == s.selected)
                    .is_some_and(|d| {
                        short_board_controls(state, d)
                            .iter()
                            .filter(|c| c.enabled && !c.primary)
                            .any(|c| match (&c.message, action.as_ref()) {
                                (
                                    ChannelsMessage::New(id),
                                    ChannelsMessage::New(requested),
                                ) => id == requested,
                                (
                                    ChannelsMessage::Refresh,
                                    ChannelsMessage::Refresh,
                                ) => true,
                                (
                                    ChannelsMessage::GuideNext(shown),
                                    ChannelsMessage::GuideNext(requested),
                                ) => shown == requested,
                                (
                                    ChannelsMessage::Exit,
                                    ChannelsMessage::Exit,
                                )
                                | (
                                    ChannelsMessage::BeginTailEdit,
                                    ChannelsMessage::BeginTailEdit,
                                )
                                | (
                                    ChannelsMessage::Edit,
                                    ChannelsMessage::Edit,
                                )
                                | (
                                    ChannelsMessage::Archive,
                                    ChannelsMessage::Archive,
                                ) => true,
                                (
                                    ChannelsMessage::SavedOrder(
                                        lineup::OrderAction::Review(offered),
                                    ),
                                    ChannelsMessage::SavedOrder(
                                        lineup::OrderAction::Review(picked),
                                    ),
                                ) => offered == picked,
                                _ => false,
                            })
                    })
            } else {
                match action.as_ref() {
                    ChannelsMessage::PersonalDirectory => true,
                    ChannelsMessage::Refresh => {
                        !s.busy
                            && matches!(
                                phase,
                                Some(
                                    authoring::Phase::Unknown
                                        | authoring::Phase::ReadbackRequired
                                )
                            )
                    }
                    ChannelsMessage::EditDraft
                    | ChannelsMessage::Preview
                    | ChannelsMessage::Cancel => phase.is_none() && editable,
                    ChannelsMessage::ReviewSaved => {
                        phase == Some(authoring::Phase::ReadbackRequired)
                            && !s.busy
                    }
                    _ => false,
                }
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
    control: &FiniteControl,
) -> Element<'a, UiMessage> {
    let message: UiMessage = control.message.clone().into();
    let button = action(
        state,
        control.title,
        control.message.clone(),
        control.enabled,
        control.primary,
    )
    .on_press_maybe(control.enabled.then_some(message.clone()));
    if control.enabled
        && let Some(scene) = menu_scene(state)
    {
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            button,
            message,
            state.domains.ui.state.size_provider.scale,
            format!("{scene}:{}", control.title),
        )
    } else {
        button.into()
    }
}

/// Keep full names and scene identities for the keyboard, hints and the
/// compact menu. Keep the consequences of a retry or takeover visible.
fn desktop_button(
    state: &State,
    control: &FiniteControl,
) -> ferrex_player_kit::action::Action<'static, UiMessage> {
    use ferrex_player_kit::action;
    let kit = &state.domains.ui.state.size_provider.kit();
    let plain = action(kit, control.title);
    let short = |word: &'static str| {
        action(kit, word)
            .named(control.title)
            .explained(control.title)
    };
    let tool = match control.message {
        ChannelsMessage::Cancel => plain.only_icon(Icon::Trash2).quiet(),
        ChannelsMessage::Edit | ChannelsMessage::EditDraft => {
            plain.only_icon(Icon::Pencil).quiet()
        }
        ChannelsMessage::Preview if !control.primary => {
            plain.only_icon(Icon::RefreshCw).quiet()
        }
        ChannelsMessage::Refresh => plain.only_icon(Icon::RefreshCw).quiet(),
        ChannelsMessage::Save if control.title == "Save channel" => {
            short("Save").icon(Icon::Check)
        }
        ChannelsMessage::Archive => {
            let mark = if control.title == "Restore" {
                Icon::ArchiveRestore
            } else {
                Icon::Archive
            };
            plain.only_icon(mark).quiet()
        }
        ChannelsMessage::Start if control.title == "Start again" => {
            short("Replay").icon(Icon::RotateCcw)
        }
        ChannelsMessage::Start => short("Play").icon(Icon::Play),
        ChannelsMessage::Resume if control.title == "Resume channel" => {
            short("Resume").icon(Icon::Play)
        }
        ChannelsMessage::Resume => plain.icon(Icon::Play),
        ChannelsMessage::Switch => short("Switch").icon(Icon::Play),
        ChannelsMessage::GuideNext(_) if control.title == "Next title" => {
            plain.only_icon(Icon::SkipForward).quiet()
        }
        ChannelsMessage::BeginTailEdit => plain.icon(Icon::ListVideo).bare(),
        ChannelsMessage::Exit => plain.bare(),
        _ => plain,
    };
    let tool = if control.primary { tool.lead() } else { tool };
    let tool = if let Some(scene) = menu_scene(state) {
        tool.id(format!("{scene}:{}", control.title))
    } else {
        tool
    };
    tool.on_press_maybe(control.enabled.then(|| control.message.clone().into()))
}

/// Archive and editing a saved channel belong with its name. The bottom
/// bar is for the current session, or for saving the reviewed draft.
fn desktop_controls<'a>(
    state: &'a State,
    controls: &[FiniteControl],
    status: Option<String>,
) -> Element<'a, UiMessage> {
    use ferrex_player_kit::{ends, space};
    let kit = &state.domains.ui.state.size_provider.kit();
    let mut leading = row![].align_y(Alignment::Center);
    let mut tools = row![]
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    let keep = if status.is_some() { 145. } else { 40. };
    if let Some(status) = status {
        leading = leading.push(label(state, status, 16.0).width(Length::Fill));
    }
    // The primary action comes first in the compact menu, last in this row.
    for control in controls.iter().rev() {
        match control.message {
            ChannelsMessage::Edit | ChannelsMessage::Archive => {}
            ChannelsMessage::Cancel => {
                leading = leading.push(desktop_button(state, control))
            }
            _ => tools = tools.push(desktop_button(state, control)),
        }
    }
    ends(leading, tools.wrap())
        .gap(kit.px(space::GAP))
        .keep(kit.px(keep))
        .wraps()
        .into()
}

fn finite_actions_menu<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let Some(identity) = menu_scene(state) else {
        return iced::widget::Space::new().into();
    };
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
    .style(theme::Button::Secondary.style());
    crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
        trigger,
        message,
        sizes.scale,
        REVIEW_ACTIONS,
    )
}

/// Keep unsupported authoring stages in the existing editor. Review always
/// prefers the immutable in-flight snapshot over a mutable draft or preview.
pub(super) fn view(state: &State) -> Option<Element<'_, UiMessage>> {
    let s = &state.domains.ui.state.channels;
    if (!s.available
        && s.save_attempt.is_none()
        && !(state.interface_mode.is_tenfoot() && s.draft.is_some()))
        || s.upcoming.is_some()
    {
        return None;
    }
    let preview = s.review_preview();
    let definition = s.definitions.iter().find(|d| Some(d.id) == s.selected);
    let reviewing = preview.is_some();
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
    let reviewing = preview.is_some();
    let p = Palette::new(state);
    let sizes = &state.domains.ui.state.size_provider;
    let (compact, short) = super::viewport_modes(state, bounds);
    if let (Some(d), Some(order)) = (definition, s.reviewing_saved_order()) {
        let c = authoring::personal::PresentationContext::new(state)
            .measured(bounds);
        let mut content = column![
            c.label("Updated lineup", 24.).color(p.accent),
            c.label(&d.preview.request.title, 20.),
            c.muted(s.review_explanation(), 16.)
        ]
        .spacing(c.scale(12.))
        .width(Length::Fill);
        for (index, entry) in d.preview.entries.iter().enumerate() {
            content = content.push(entry_row(
                state,
                p,
                entry,
                index,
                false,
                Some(entry.resume_position_ms),
            ));
        }
        let controls = row![
            lineup::control(
                c,
                "Cancel",
                ChannelsMessage::SavedOrder(lineup::OrderAction::Cancel(order)),
                true,
                false
            ),
            lineup::control(
                c,
                "Start updated lineup",
                ChannelsMessage::SavedOrder(lineup::OrderAction::Start(order)),
                true,
                true
            ),
        ]
        .spacing(c.scale(12.))
        .wrap();
        return column![
            scrollable(content)
                .id("finite-saved-order")
                .height(Length::Fill),
            container(scrollable(controls)).max_height(bounds.height * 0.45)
        ]
        .spacing(c.scale(14.))
        .padding(c.scale(18.))
        .width(Length::Fill)
        .height(Length::Fill)
        .into();
    }
    let editable = !s.busy
        && s.commands.pending.is_none()
        && s.save_attempt.is_none()
        && s.preview_request.is_none()
        && s.archive_request.is_none();
    let navigate = editable && !reviewing;
    let c =
        authoring::personal::PresentationContext::new(state).measured(bounds);
    let library = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|l| l.enabled);
    let back = || {
        lineup::control(
            c,
            "All channels",
            ChannelsMessage::PersonalDirectory,
            true,
            false,
        )
    };
    let add = || {
        library.map(|l| {
            lineup::control(
                c,
                "Build a lineup",
                ChannelsMessage::New(l.id),
                navigate,
                false,
            )
        })
    };
    let mut rail = column![].spacing(sizes.scale(6.0));
    if !compact && !reviewing {
        rail = rail.push(
            row![back(), label(state, "Lineups", 16.0).width(Length::Fill)]
                .push(add())
                .align_y(Alignment::Center)
                .spacing(c.scale(6.)),
        );
    }
    for d in &s.definitions {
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
                        label(state, lineup_status(s, d), 12.0).color(p.muted)
                    ),
                ]
                .spacing(4),
            )
            .width(Length::Fill)
            .padding(10)
            .on_press_maybe(
                navigate.then(|| ChannelsMessage::Select(d.id).into()),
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
    // Keep both navigation trees in place during reflow, including the rail's
    // scroll state. Compact navigation shares the same selected ID/messages.
    let rail = container(scrollable(rail).height(Length::Fill))
        .padding(if compact || reviewing {
            0.0
        } else {
            sizes.scale(12.0)
        })
        .width(if compact || reviewing {
            0.0
        } else {
            sizes.scale(220.0)
        })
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
        "Review lineup"
    } else {
        "Channels"
    };
    let selector: Element<'_, UiMessage> = if navigate {
        crate::domains::ui::widgets::pick_list_scope::dismiss_on_escape(
            if compact {
                "finite-channel-selector"
            } else {
                "finite-channel-selector-hidden"
            },
            pick_list(choices, selected, |choice| {
                ChannelsMessage::Select(choice.id).into()
            })
            .style(theme::PickList::style())
            .menu_style(theme::PickList::menu())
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
    let mut navigation =
        row![].spacing(sizes.scale(8.0)).align_y(Alignment::Center);
    if compact && !reviewing {
        navigation = navigation.push(back());
    }
    navigation = navigation.push(selector);
    if compact && !short && !reviewing {
        navigation = navigation.push(add());
    }
    let selector = container(navigation)
        .padding(if compact && !reviewing {
            sizes.scale(12.0)
        } else {
            0.0
        })
        .height(if compact && !reviewing {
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
            [
                fact(Icon::ListVideo, "Review lineup").primary(),
                fact(
                    Icon::Layers,
                    match preview.entries.len() {
                        1 => "1 title".to_owned(),
                        count => format!("{count} titles"),
                    },
                ),
                fact(Icon::CircleStop, "Stops at the end"),
            ],
        )
    } else {
        let d = definition.unwrap();
        (
            &d.preview.request.title,
            [
                fact(Icon::ListVideo, "Lineup").primary(),
                fact(Icon::CircleDot, lineup_status(s, d)).active(),
                fact(Icon::CircleStop, "Stops at the end"),
            ],
        )
    };
    let mut header = row![].spacing(c.scale(14.)).align_y(Alignment::Center);
    if reviewing && !short {
        header = header.push(back());
    }
    if !compact && !short {
        let cover = if let Some(d) = definition.filter(|_| !reviewing) {
            authoring::personal::guide_cover(
                c,
                d.id,
                title,
                c.scale(126.),
                c.scale(84.),
            )
            .map(|_| {
                ChannelsMessage::Personal(authoring::personal::Message::Noop)
                    .into()
            })
        } else {
            let size = Size::new(c.scale(126.), c.scale(84.));
            super::mark::mark(title, size, picture::corner(size))
        };
        header = header.push(cover);
    }
    let header = header.push(
        column![label(state, title, 25.0), c.facts(subtitle, 13.)]
            .spacing(c.scale(5.))
            .width(Length::Fill),
    );
    let mut content = column![].spacing(sizes.scale(8.0));
    let mut board = Vec::new();
    let header: Element<'_, UiMessage> =
        if let Some(d) = definition.filter(|_| !reviewing) {
            use crate::domains::ui::artwork::{self, Entity};
            let visibility = crate::domains::ui::sharing::channel_entry(
                state,
                d.id,
                &d.preview.request.title,
                editable,
            );
            let cover = artwork::entry(
                state,
                Entity::Channel(d.id),
                &d.preview.request.title,
                editable && s.personal.guide.can_edit(d.id),
            );
            if let Some(progress) = s.personal.guide.progress(d.id) {
                content = content
                    .push(c.muted(super::tuning::description(progress), 15.));
            }
            let mut tools = row![visibility, cover]
                .align_y(Alignment::Center)
                .spacing(c.scale(8.));
            if short {
                board = short_board_controls(state, d);
                content = content.push(tools.wrap());
                iced::widget::Space::new().into()
            } else {
                board = board_controls(s, d);
                tools = tools.push(lineup::control(
                    c,
                    "Refresh",
                    ChannelsMessage::Refresh,
                    !s.busy && s.commands.pending.is_none(),
                    false,
                ));
                for control in &board {
                    if matches!(
                        control.message,
                        ChannelsMessage::Edit | ChannelsMessage::Archive
                    ) {
                        tools = tools.push(desktop_button(state, control));
                    }
                }
                ferrex_player_kit::ends(header, tools.wrap())
                    .keep(c.scale(290.))
                    .gap(c.scale(12.))
                    .wraps()
                    .into()
            }
        } else {
            header.into()
        };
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
                    attempt.retry_label(),
                    ChannelsMessage::RetryRetainedSave(attempt.id),
                    editable,
                    false
                )
            ]
            .spacing(8),
        );
    }
    if s.commands.pending.is_some() && !s.busy {
        content = content.push(
            row![
                action(
                    state,
                    "Retry",
                    ChannelsMessage::RetryCommand,
                    true,
                    true
                ),
                action(
                    state,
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
    let inventory;
    if reviewing {
        let preview = preview.unwrap();
        if !state.interface_mode.is_tenfoot() {
            for (index, entry) in preview.entries.iter().enumerate() {
                content = content
                    .push(entry_row(state, p, entry, index, false, None));
            }
        }
        let phase = s.save_attempt.as_ref().map(|a| a.phase);
        let expired = phase.is_none() && super::lineup::expired(preview);
        let (heading, explanation, save_label) = match phase {
            Some(authoring::Phase::Pending) => (
                "Saving…",
                "This lineup stays here while the save completes.",
                "Save channel",
            ),
            Some(authoring::Phase::Unknown) => (
                "Save not confirmed",
                "This is the original lineup. Retry save won’t create a second copy.",
                "Retry save",
            ),
            Some(authoring::Phase::Verifying) => (
                "Checking saved channel…",
                "Waiting for the server to confirm the saved lineup.",
                "Save channel",
            ),
            Some(authoring::Phase::ReadbackRequired) => (
                "Saved channel needs verification",
                "Verify checks the lineup without saving again. Review opens the latest version.",
                "Verify saved channel",
            ),
            None if expired => (
                "Preview expired",
                "Refresh the lineup and check the titles again before saving.",
                "Refresh preview",
            ),
            None => (
                "Ready to save",
                "You decide when to start playback.",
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
            message: if expired {
                ChannelsMessage::Preview
            } else {
                ChannelsMessage::Save
            },
            enabled: if expired { editable } else { save_enabled },
            primary: true,
        }];
        if phase.is_none() {
            controls.extend([
                FiniteControl::new(
                    "Edit lineup",
                    ChannelsMessage::EditDraft,
                    editable,
                    false,
                ),
                FiniteControl::new(
                    "Discard draft",
                    ChannelsMessage::Cancel,
                    editable,
                    false,
                ),
            ]);
            if !expired {
                controls.insert(
                    2,
                    FiniteControl::new(
                        "Refresh preview",
                        ChannelsMessage::Preview,
                        editable,
                        false,
                    ),
                );
            }
        } else if phase == Some(authoring::Phase::ReadbackRequired) {
            controls.push(FiniteControl::new(
                "Review current channel",
                ChannelsMessage::ReviewSaved,
                !s.busy,
                false,
            ));
        }
        if short {
            controls.push(FiniteControl::new(
                "All channels",
                ChannelsMessage::PersonalDirectory,
                true,
                false,
            ));
        }
        if phase.is_some() {
            controls.push(FiniteControl::new(
                "Reload channels",
                ChannelsMessage::Refresh,
                !s.busy
                    && matches!(
                        phase,
                        Some(
                            authoring::Phase::Unknown
                                | authoring::Phase::ReadbackRequired
                        )
                    ),
                false,
            ));
        }
        if state.interface_mode.is_tenfoot() {
            return tv_review(
                state,
                bounds,
                preview,
                heading,
                explanation,
                &controls,
            );
        }
        let copy = column![
            label(state, heading, 16.0),
            c.explanation(explanation, 13.),
        ]
        .spacing(6);
        let editing = s.reviewing_update();
        let lineup_copy = || {
            c.explanation("Resume keeps your current lineup. Exit playback to start the updated lineup.", 13.)
        };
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
                finite_control(state, &controls[0]),
                label(state, concise, 16.0).width(Length::Fill),
            ]
            .spacing(sizes.scale(8.0))
            .align_y(Alignment::Center);
            if controls.len() > 1 {
                bar = bar.push(finite_actions_menu(state));
            }
            footer = bar.width(Length::Fill).into();
        } else {
            let mut full = copy.push(desktop_controls(state, &controls, None));
            if editing {
                full = full.push(lineup_copy());
            }
            footer = full.into();
        }
        inventory = controls;
    } else {
        let d = definition.unwrap();
        let group = s.personal.guide.shared_bookmark(d.id);
        let session = s.displayed_session();
        if let Some(bookmark) = &group {
            content =
                content.push(c.label(bookmark.clone(), 21.).color(p.accent));
        }
        let entries = session
            .map(|s| s.lineup.entries.as_slice())
            .unwrap_or(&d.preview.entries);
        let cursor = session
            .filter(|v| {
                v.has_started && v.status != ChannelSessionStatus::Exhausted
            })
            .map(|v| v.cursor);
        if let Some(session) =
            session.filter(|v| v.lineup.definition_revision != d.revision)
        {
            content = content.push(
                label(
                    state,
                    if s.mode.mode.active_channel_id.is_some(){
                        "This order is still in use. Exit the selected channel to start the updated lineup."
                    }else if session.has_started && session.status!=ChannelSessionStatus::Exhausted{
                        "The saved lineup has changed. Resume keeps this order and your place."
                    }else{
                        "The saved lineup has changed. Review the new order before you start."
                    },
                    13.0,
                )
                .color(p.muted),
            );
        }
        for (index, heading) in lineup::display_order(session, entries.len()) {
            if let Some(heading) = heading {
                content = content.push(c.label(heading, 18.).color(p.accent));
            }
            let entry = &entries[index];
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
        if lineup::takeover(s).is_some() {
            content=content.push(c.explanation("Another device is using Channels. Moving playback here will stop it there.",15.));
        }
        let controls = board;
        let position = session.map(|v| v.position_ms).unwrap_or(0);
        let clock = if position >= 1000 && cursor.is_some() {
            format!(
                "{}  ·  {}",
                status(d, session),
                authoring::personal::guide_clock(position)
            )
        } else {
            status(d, session).to_owned()
        };
        let clock = if group.is_some() {
            "Shared progress".to_owned()
        } else {
            s.saved_status(d, &clock)
        };
        footer = if short {
            let mut bar =
                row![].spacing(sizes.scale(8.0)).align_y(Alignment::Center);
            if let Some(primary) =
                controls.iter().find(|control| control.primary)
            {
                bar = bar.push(finite_control(state, primary));
            }
            bar.push(label(state, clock, 16.0).width(Length::Fill))
                .push(finite_actions_menu(state))
                .width(Length::Fill)
                .into()
        } else {
            desktop_controls(state, &controls, Some(clock))
        };
        inventory = controls;
    }
    let mut list = None;
    if short
        && let Some(scene) = menu_scene(state)
        && s.finite_review_menu.as_ref() == Some(&scene)
    {
        let kit = &sizes.kit();
        let others = inventory.iter().filter(|control| !control.primary);
        let lines = others.map(|control| {
            let message = ChannelsMessage::FiniteReviewMenu(
                super::FiniteReviewMenuMessage::Pick(
                    scene.clone(),
                    Box::new(control.message.clone()),
                ),
            );
            item(kit, control.title)
                .id(format!("{scene}:{}", control.title))
                .on_press_maybe(control.enabled.then(|| message.into()))
        });
        let lines = menu(kit, lines).id("finite-review-menu-scroll");
        list = Some(lines.into());
    }
    // A tall title must compete for scroll space, never with essential actions.
    // This hierarchy stays the same at every size, retaining the body offset.
    let body = column![
        selector,
        container(header).padding(if short && !reviewing {
            [0, 0]
        } else {
            [12, 16]
        }),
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
        .style(move |_| c.page())
        .into();
    if let Some(scene) = menu_scene(state) {
        let close = ChannelsMessage::FiniteReviewMenu(
            super::FiniteReviewMenuMessage::Close(scene),
        )
        .into();
        popup(&sizes.kit(), page, list, close)
            .below(REVIEW_ACTIONS)
            .into()
    } else {
        page
    }
}

/// Keep the whole order reachable with a remote before offering Save.
/// The desktop and couch buttons come from the same checked action list.
fn tv_review<'a>(
    state: &'a State,
    bounds: Size,
    preview: &'a ChannelPreview,
    heading: &str,
    explanation: &str,
    controls: &[FiniteControl],
) -> Element<'a, UiMessage> {
    use crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id;
    let p = Palette::new(state);
    let c =
        authoring::personal::PresentationContext::new(state).measured(bounds);
    let s = &state.domains.ui.state.channels;
    let mut rows = column![
        c.label(&preview.request.title, 23.),
        c.muted(
            format!(
                "{} {}  ·  Stops at the end",
                preview.entries.len(),
                if preview.entries.len() == 1 {
                    "title"
                } else {
                    "titles"
                }
            ),
            17.
        )
    ]
    .spacing(c.scale(12.))
    .width(Length::Fill);
    if s.reviewing_update() {
        rows=rows.push(c.muted("Resume keeps your current order. Exit playback to start the updated lineup.",17.));
    }
    for (index, item) in preview.entries.iter().enumerate() {
        let id = if index == 0 {
            iced::widget::Id::from("lineup:first")
        } else {
            iced::widget::Id::from(format!(
                "lineup:preview:{}",
                item.occurrence_id
            ))
        };
        rows = rows.push(keyboard_action_with_id(
            entry_row_with_mode(state, p, item, index, false, None, true),
            UiMessage::NoOp,
            c.scale(1.),
            id,
        ));
    }
    let mut actions = row![].spacing(c.scale(10.));
    for control in controls {
        actions = actions.push(lineup::control(
            c,
            control.title,
            control.message.clone(),
            control.enabled,
            control.primary,
        ));
    }
    let footer = column![
        c.label(heading.to_string(), 18.).color(p.accent),
        c.muted(explanation.to_string(), 16.),
        actions.wrap(),
    ]
    .spacing(c.scale(8.));
    container(
        column![
            scrollable(
                container(rows)
                    .padding(iced::Padding::ZERO.right(c.scale(18.)))
                    .width(Length::Fill)
            )
            .id("lineup-review-rows")
            .height(Length::Fill),
            container(scrollable(footer).id("lineup-review-actions"))
                .max_height(bounds.height * 0.38),
        ]
        .spacing(c.scale(16.)),
    )
    .padding(c.scale(20.))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| p.panel(p.background))
    .into()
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
    let c = authoring::personal::PresentationContext::new(state);
    let narrow = c.bounds.width < c.scale(if tenfoot { 760. } else { 650. });
    let images = super::programme_art::programme(state, entry.media_id);
    let (title, episode) = images.lineup_title(&entry.title);
    let identity = episode.unwrap_or_else(|| {
        match entry.media_id {
            MediaID::Movie(_) => "Movie",
            MediaID::Episode(_) => "Episode",
            MediaID::Series(_) => "Series",
            _ => "Media",
        }
        .to_owned()
    });
    let feature = (current && !narrow && !tenfoot)
        .then(|| {
            images.backdrop(
                state,
                state.domains.ui.state.channels.selected,
                c.scale(680.),
            )
        })
        .flatten();
    let mut details = vec![
        fact(media_icon(entry.media_id), identity),
        fact(Icon::Clock, duration(entry.duration_ms)),
    ];
    if entry.locked {
        details.push(fact(Icon::Lock, "Required").primary());
    }
    let mut description = column![
        label(
            state,
            title,
            if tenfoot {
                28.0
            } else if current {
                21.
            } else {
                17.0
            }
        ),
        if tenfoot {
            Element::from(
                label(
                    state,
                    crate::domains::ui::views::components::metadata::plain(
                        details,
                    ),
                    22.,
                )
                .color(p.muted),
            )
        } else {
            c.facts(details, 14.)
        }
    ]
    .spacing(sizes.scale(6.))
    .width(Length::Fill);
    if current
        || state
            .domains
            .ui
            .state
            .channels
            .reviewing_saved_order()
            .is_some()
    {
        if let Some(ms) = position.filter(|ms| *ms >= 1000) {
            description = description.push(
                c.label(
                    format!(
                        "Resume at {}",
                        authoring::personal::guide_clock(ms)
                    ),
                    if tenfoot { 23. } else { 14. },
                )
                .color(p.accent),
            );
            if let Some(total) = entry.duration_ms.filter(|d| *d > 0) {
                description = description.push(
                    iced::widget::progress_bar(
                        0.0..=1.0,
                        (ms as f32 / total as f32).min(1.),
                    )
                    .style(theme::Progress::style())
                    .girth(c.scale(5.)),
                );
            }
        }
    }
    let s = &state.domains.ui.state.channels;
    let mut body = row![
        label(
            state,
            format!("{:02}", index + 1),
            if tenfoot { 24. } else { 14. }
        )
        .width(c.scale(if tenfoot { 34. } else { 20. }))
        .color(if current { p.accent } else { p.muted })
    ]
    .spacing(c.scale(14.))
    .align_y(Alignment::Center);
    if !tenfoot && c.bounds.width < c.scale(370.) {
        let banner = iced::widget::responsive(move |size| {
            images.tile(
                state,
                ("lineup", entry.occurrence_id),
                &entry.title,
                size,
            )
        })
        .height(c.scale(88.));
        description = column![banner, description]
            .spacing(c.scale(9.))
            .width(Length::Fill);
    } else if feature.is_none() && (!narrow || c.bounds.width >= c.scale(370.))
    {
        let width = c.scale(if narrow {
            96.
        } else if tenfoot || current {
            218.
        } else {
            154.
        });
        let tile = images.tile(
            state,
            ("lineup", entry.occurrence_id),
            &entry.title,
            Size::new(width, width * 9. / 16.),
        );
        body = body.push(tile);
    }
    let action = lineup::Programme::target(s, entry);
    if let Some(target) = action
        && !tenfoot
    {
        let details = lineup::control(
            c,
            "Details",
            ChannelsMessage::Programme(target),
            !s.busy && s.commands.pending.is_none(),
            false,
        );
        if narrow || feature.is_some() {
            body = body.push(description.push(details));
        } else {
            body = body.push(description).push(details);
        }
    } else {
        if action.is_some() && tenfoot {
            description = description.push(c.muted("OK for details", 21.));
        }
        body = body.push(description);
    }
    if let Some(art) = feature {
        let content = row![
            container(body)
                .padding(c.scale(20.))
                .width(Length::FillPortion(6)),
            iced::widget::Space::new()
                .width(Length::FillPortion(5))
                .height(c.scale(178.))
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill);
        let background = art.backdrop(
            ("lineup", entry.occurrence_id),
            0.55,
            c.scale(1.),
            c.scale(8.),
        );
        return iced::widget::Stack::new()
            .push(content)
            .push_under(background)
            .into();
    }
    container(body)
        .padding(c.scale(if tenfoot { 18. } else { 12. }))
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: Border {
                color: if current { p.accent } else { p.line },
                width: if current { 1.5 } else { 0.6 },
                radius: p.radius.into(),
            },
            ..p.panel(if current { p.surface } else { p.rail })
        })
        .into()
}

#[cfg(test)]
#[path = "presentation/keyboard_tests.rs"]
mod keyboard_tests;
