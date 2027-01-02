//! Playback overlay views for the optional UI feature.
//!
//! Views here render the playback surface from `PlayerDomainState` without
//! owning app-shell state transitions.

use super::film_panel::film_note;
use super::messages::PlayerMessage;
use super::state::{PlayerDomainState, TrackNotification};
use super::theme;
use crate::contract::{
    PlaybackSnapshot, PlaybackState, PresentationMode, PresenterState,
};
use crate::controls::Transport;
use iced::Theme;
use iced::{
    Element, Length,
    widget::{
        Space, column, container, mouse_area, responsive, scrollable, text,
    },
};

/// Backend-neutral status plate rendered over a playback surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackSurfaceStatus {
    Loading,
    Buffering { percentage: Option<u8> },
    Seeking,
    Stopping,
    AwaitingHost,
    AwaitingVideoOutput,
    PresenterFailed(String),
    PlaybackFailed(String),
}

impl PlaybackSurfaceStatus {
    /// Derive transient presentation UI exclusively from the reduced playback
    /// snapshot. Backend adapters never participate in rendering decisions.
    pub fn from_snapshot(snapshot: &PlaybackSnapshot) -> Option<Self> {
        if snapshot.presenter == PresenterState::Failed {
            return Some(Self::PresenterFailed(snapshot_error_message(
                snapshot,
                "The native video surface could not be attached.",
            )));
        }

        match snapshot.state {
            PlaybackState::Loading => Some(Self::Loading),
            PlaybackState::Buffering => Some(Self::Buffering {
                percentage: snapshot
                    .buffer
                    .percentage
                    .filter(|percentage| percentage.is_finite())
                    .map(|percentage| {
                        (percentage.clamp(0.0, 1.0) * 100.0).round() as u8
                    }),
            }),
            PlaybackState::Seeking => Some(Self::Seeking),
            PlaybackState::Stopping => Some(Self::Stopping),
            PlaybackState::Failed => Some(Self::PlaybackFailed(
                snapshot_error_message(snapshot, "Playback failed."),
            )),
            PlaybackState::Idle
            | PlaybackState::Playing
            | PlaybackState::Paused
            | PlaybackState::Ended
            | PlaybackState::Terminated => {
                if snapshot.target.presentation
                    != PresentationMode::IntegratedNative
                {
                    return None;
                }

                match snapshot.presenter {
                    PresenterState::AwaitingHost => Some(Self::AwaitingHost),
                    PresenterState::AwaitingVideoOutput => {
                        Some(Self::AwaitingVideoOutput)
                    }
                    PresenterState::Detached
                    | PresenterState::Attached
                    | PresenterState::Hidden
                    | PresenterState::Suspended
                    | PresenterState::Failed => None,
                }
            }
        }
    }

    pub const fn title(&self) -> &'static str {
        match self {
            Self::Loading => "Loading video…",
            Self::Buffering { .. } => "Buffering…",
            Self::Seeking => "Seeking…",
            Self::Stopping => "Stopping playback…",
            Self::AwaitingHost => "Preparing video surface…",
            Self::AwaitingVideoOutput => "Waiting for video output…",
            Self::PresenterFailed(_) => "Video presentation failed",
            Self::PlaybackFailed(_) => "Playback failed",
        }
    }

    pub const fn symbol(&self) -> &'static str {
        match self {
            Self::Loading | Self::Buffering { .. } => "◌",
            Self::Seeking => "↦",
            Self::Stopping => "■",
            Self::AwaitingHost | Self::AwaitingVideoOutput => "▣",
            Self::PresenterFailed(_) | Self::PlaybackFailed(_) => "!",
        }
    }

    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Buffering {
                percentage: Some(percentage),
            } => Some(format!("{percentage}% buffered")),
            Self::PresenterFailed(message) | Self::PlaybackFailed(message) => {
                Some(message.clone())
            }
            Self::Loading
            | Self::Buffering { percentage: None }
            | Self::Seeking
            | Self::Stopping
            | Self::AwaitingHost
            | Self::AwaitingVideoOutput => None,
        }
    }
}

fn snapshot_error_message(
    snapshot: &PlaybackSnapshot,
    fallback: &'static str,
) -> String {
    snapshot
        .last_error
        .as_ref()
        .map(|error| error.message.trim())
        .filter(|message| !message.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// Status for the active surface, including source resolution before a session starts.
pub fn playback_surface_status(
    state: &PlayerDomainState,
) -> Option<PlaybackSurfaceStatus> {
    if let Some(snapshot) = state.playback_snapshot() {
        PlaybackSurfaceStatus::from_snapshot(snapshot)
    } else if state.is_loading_video || state.is_resolving_stream_url {
        Some(PlaybackSurfaceStatus::Loading)
    } else {
        None
    }
}

/// Render a static status plate without requesting a frame-rate redraw loop.
pub fn playback_status_overlay(
    status: PlaybackSurfaceStatus,
) -> Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer> {
    playback_status_overlay_at_scale(status, 1.0)
}

/// The same for an interface drawn at `scale`.
pub fn playback_status_overlay_at_scale(
    status: PlaybackSurfaceStatus,
    scale: f32,
) -> Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer> {
    let mut content = column![
        text(status.symbol())
            .size(44.0 * scale)
            .color(iced::Color::from_rgb(0.85, 0.85, 0.85)),
        text(status.title())
            .size(20.0 * scale)
            .color(iced::Color::WHITE),
    ]
    .align_x(iced::Alignment::Center)
    .spacing(10.0 * scale);

    if let Some(detail) = status.detail() {
        content = content.push(
            text(detail)
                .size(14.0 * scale)
                .color(iced::Color::from_rgb(0.72, 0.72, 0.72)),
        );
    }

    container(
        container(content)
            .padding([18.0 * scale, 26.0 * scale])
            .style(theme::container_playback_status),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl PlayerDomainState {
    /// Build the video surface and playback controls for the player window.
    pub fn view(
        &self,
        native_host_window: Option<iced::window::Id>,
    ) -> iced::Element<'_, PlayerMessage, Theme> {
        self.view_with_scale(native_host_window, 1.0)
    }

    /// Scale ordinary overlay chrome once in logical units. Iced already owns
    /// system DPI; the video widget keeps the original measured surface bounds.
    pub fn view_with_scale(
        &self,
        native_host_window: Option<iced::window::Id>,
        scale: f32,
    ) -> iced::Element<'_, PlayerMessage, Theme> {
        self.view_with_transport(native_host_window, scale, Transport::Local)
    }

    pub fn view_with_transport(
        &self,
        native_host_window: Option<iced::window::Id>,
        scale: f32,
        transport: Transport,
    ) -> iced::Element<'_, PlayerMessage, Theme> {
        self.view_with_actions(
            native_host_window,
            scale,
            transport,
            std::convert::identity,
            |_| None,
        )
    }

    /// Place shell actions in the same layout and scroller as the player
    /// controls. The playback crate need not know their message type.
    pub fn view_with_actions<'a, M: Clone + 'a>(
        &'a self,
        native_host_window: Option<iced::window::Id>,
        scale: f32,
        transport: Transport,
        emit: fn(PlayerMessage) -> M,
        actions: impl Fn(iced::Size) -> Option<Element<'a, M>> + 'a,
    ) -> Element<'a, M> {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        responsive(move |size| {
            self.view_at_size(
                native_host_window,
                size,
                scale,
                transport,
                emit,
                &actions,
            )
        })
        .into()
    }

    fn view_at_size<'a, M: Clone + 'a>(
        &'a self,
        native_host_window: Option<iced::window::Id>,
        size: iced::Size,
        scale: f32,
        transport: Transport,
        emit: fn(PlayerMessage) -> M,
        actions: &impl Fn(iced::Size) -> Option<Element<'a, M>>,
    ) -> Element<'a, M> {
        let playback = self.playback_snapshot();
        log::trace!(
            "PlayerState::view() called - position: {:.2}s, duration: {:?}, target: {:?}, controls: {}",
            playback
                .map(|snapshot| snapshot.position.as_secs_f64())
                .unwrap_or_default(),
            playback.and_then(|snapshot| snapshot.duration),
            playback.map(|snapshot| snapshot.target),
            self.controls
        );

        if let Some(video) = self.playback_widget(native_host_window) {
            let clickable_video = self.video_view(video);

            // Keep the background tree stable across menu visits. Modal menus
            // own the visible reading surface; HUD/title/track notices return
            // when the menu closes instead of competing underneath its content.
            let menu_open = self.menu_is_open() && !self.show_quality_scale;
            let mut children = vec![clickable_video.map(emit)];
            if self.cues.replaying {
                if let Some(overlay) = self.cue_overlay(size, scale, false) {
                    children.push(overlay.map(emit));
                }
                return mapped_mouse_area(
                    iced::widget::Stack::with_children(children),
                    self.controls || self.cues.replay_paused,
                    emit,
                );
            }
            let replay_visible = self.story.replay_controls_visible();
            if replay_visible {
                children.push(self.story_strip(scale, None).map(emit));
            } else if self.story.replay.is_none()
                && let Some(status) = playback_surface_status(self)
            {
                children.push(
                    playback_status_overlay_at_scale(status, scale).map(emit),
                );
            }
            let mut attached_cue = false;
            if self.controls && !menu_open {
                let row = actions(size);
                attached_cue = row.is_some();
                children.push(
                    self.controls_overlay(size, scale, transport, emit, row),
                );
            } else if !menu_open && let Some(note) = self.new_film_note() {
                children.push(note_overlay(note, scale).map(emit));
            }
            if !menu_open
                && self.track_notification.is_none()
                && self.story.replay.is_none()
                && self.cues.prompt.is_none()
                && self.cues.undo.is_none()
                && let Some(card) = self.pause_card(size, scale, false, None)
            {
                children.push(card.map(emit));
            }
            if !menu_open && let Some(notification) = &self.track_notification {
                children.push(
                    self.notification_overlay(notification, scale).map(emit),
                );
            }
            if !menu_open
                && self.story.replay.is_none()
                && transport == Transport::Local
                && !attached_cue
                && let Some(overlay) = self.cue_overlay(size, scale, false)
            {
                children.push(overlay.map(emit));
            }
            let background = iced::widget::Stack::with_children(children);

            let active_menu = if self.story.open && self.story.replay.is_none()
            {
                Some((
                    self.story_panel(size, scale),
                    PlayerMessage::Story(crate::story::Action::Back),
                ))
            } else if self.queue_open {
                let back = self.reviewing_lineup_end().map_or(
                    PlayerMessage::ToggleQueue,
                    PlayerMessage::CancelLineupEnd,
                );
                Some((self.queue_panel(scale), back))
            } else if self.show_film_details {
                Some((
                    self.build_film_details_at_scale(scale),
                    PlayerMessage::ToggleFilmDetails,
                ))
            } else if self.show_subtitle_menu {
                Some((
                    self.build_subtitle_menu_at_scale(scale),
                    PlayerMessage::ToggleSubtitleMenu,
                ))
            } else if self.show_settings {
                Some((
                    self.settings_panel(scale),
                    PlayerMessage::ToggleSettings,
                ))
            } else {
                None
            };
            let menu = active_menu
                .map(|(content, close)| {
                    Element::new(PlaybackMenuInput {
                        content: self.menu_overlay(content, size, scale),
                        scope: PlaybackInputScope::Menu(close),
                    })
                })
                .unwrap_or_else(|| Space::new().into());
            let player_with_notification =
                iced::widget::Stack::with_children([
                    background.into(),
                    menu.map(emit),
                ]);

            let pointer = if self.story.replay.is_some() {
                replay_visible
            } else {
                self.controls
                    || menu_open
                    || self.cues.undo.is_some()
                    || self.cues.prompt.is_some()
            };
            let interactive =
                mapped_mouse_area(player_with_notification, pointer, emit);

            container(interactive)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if let Some(status) = playback_surface_status(self) {
            playback_status_overlay_at_scale(status, scale).map(emit)
        } else {
            container(
                column![
                    text("No video loaded")
                        .size(24.0 * scale)
                        .color(iced::Color::from_rgb(0.7, 0.7, 0.7)),
                ]
                .align_x(iced::Alignment::Center)
                .spacing(10.0 * scale),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(theme::container_player)
            .into()
        }
    }

    /// Build the video player view
    fn video_view<'a>(
        &self,
        player: Element<'a, PlayerMessage>,
    ) -> Element<'a, PlayerMessage> {
        // Presentation redraw cadence is backend-owned. Player state arrives
        // through copied event signals or the bounded legacy snapshot timer,
        // never through a decoded-frame callback.
        iced::widget::mouse_area(player)
            .on_press(PlayerMessage::VideoClicked)
            .into()
    }

    /// Build the track notification overlay
    fn notification_overlay<'a>(
        &self,
        notification: &'a TrackNotification,
        scale: f32,
    ) -> iced::Element<'a, PlayerMessage, Theme> {
        container(
            container(
                text(&notification.message)
                    .size(18.0 * scale)
                    .color([1.0, 1.0, 1.0, 0.9]),
            )
            .padding(15.0 * scale)
            .style(theme::container_notification),
        )
        .width(Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .padding(50.0 * scale)
        .into()
    }

    /// Build the settings panel
    fn settings_panel(
        &self,
        scale: f32,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced_wgpu::Renderer> {
        // Delegate to controls.rs for the full implementation
        self.build_settings_panel_at_scale(scale)
    }

    /// Keep every menu within the measured playback area, including short
    /// windows and application scaling. Long track/diagnostic lists scroll.
    fn menu_overlay<'a>(
        &self,
        menu: Element<'a, PlayerMessage>,
        size: iced::Size,
        scale: f32,
    ) -> Element<'a, PlayerMessage> {
        let inset = (16.0 * scale).min(size.width / 4.0).min(size.height / 4.0);
        container(
            container(scrollable(menu).style(theme::scrollable_dark))
                .max_width((size.width - 2.0 * inset).max(1.0))
                .max_height((size.height - 2.0 * inset).max(1.0))
                // Style the bounded viewport, not the translated long content.
                // The surface, border and clipping remain fixed while it scrolls.
                .style(theme::container_settings_panel)
                .clip(true),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::Alignment::End)
        .align_y(iced::Alignment::End)
        .padding(inset)
        .style(theme::container_playback_menu_backdrop)
        .into()
    }

    /// Build a minimal player view for embedding (e.g., in library view)
    pub fn minimal_view(&self) -> Option<Element<'_, PlayerMessage>> {
        self.playback_widget(None).map(|player| {
            container(player)
                .width(Length::Fill)
                .style(theme::container_player)
                .into()
        })
    }
}

/// Keep the pointer and transport controls in sync in both player layouts.
/// MouseArea only supplies the interaction inside its bounds and lets child
/// widgets (buttons, the seek bar and menus) choose their own cursor.
pub fn playback_mouse_area<'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, PlayerMessage, Theme, Renderer>>,
    controls_visible: bool,
) -> Element<'a, PlayerMessage, Theme, Renderer> {
    mapped_mouse_area(content, controls_visible, std::convert::identity)
}

fn mapped_mouse_area<
    'a,
    M: Clone + 'a,
    Renderer: iced::advanced::Renderer + 'a,
>(
    content: impl Into<Element<'a, M, Theme, Renderer>>,
    controls_visible: bool,
    emit: fn(PlayerMessage) -> M,
) -> Element<'a, M, Theme, Renderer> {
    let area = mouse_area(content)
        .on_move(move |point| emit(PlayerMessage::MouseMoved(point)))
        .on_release(emit(PlayerMessage::SeekRelease))
        .on_exit(emit(PlayerMessage::PointerLeft));
    if controls_visible {
        area.into()
    } else {
        area.interaction(iced::mouse::Interaction::Hidden).into()
    }
}

/// The visible menu owns all input while open. Children keep their normal
/// keyboard/scroll/dropdown behavior; only an unclaimed Escape closes the menu.
/// In particular, blank content and the backdrop cannot click or seek the video.
struct PlaybackMenuInput<'a, Renderer> {
    content: Element<'a, PlayerMessage, Theme, Renderer>,
    scope: PlaybackInputScope,
}

enum PlaybackInputScope {
    Menu(PlayerMessage),
    /// Everything around it stays in use, but it takes the first Escape.
    Part(PlayerMessage),
    Picker,
}

/// Something among the controls that Escape closes.
pub(crate) fn playback_part<'a>(
    content: impl Into<Element<'a, PlayerMessage>>,
    close: PlayerMessage,
) -> Element<'a, PlayerMessage> {
    Element::new(PlaybackMenuInput {
        content: content.into(),
        scope: PlaybackInputScope::Part(close),
    })
}

/// What the server makes of the film, while the controls are out of sight.
fn note_overlay(note: &str, scale: f32) -> Element<'_, PlayerMessage> {
    container(film_note(note, 15.0 * scale))
        .width(Length::Fill)
        .padding([18.0 * scale, 22.0 * scale])
        .style(theme::container_film_note)
        .into()
}

/// Give an open picker first Escape ownership without touching its parent scroll state.
pub(crate) fn playback_menu_picker<
    'a,
    Renderer: iced::advanced::Renderer + 'a,
>(
    picker: impl Into<Element<'a, PlayerMessage, Theme, Renderer>>,
) -> Element<'a, PlayerMessage, Theme, Renderer> {
    Element::new(PlaybackMenuInput {
        content: picker.into(),
        scope: PlaybackInputScope::Picker,
    })
}

impl<Renderer: iced::advanced::Renderer>
    iced::advanced::Widget<PlayerMessage, Theme, Renderer>
    for PlaybackMenuInput<'_, Renderer>
{
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> iced::Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> iced::Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, PlayerMessage>,
        viewport: &iced::Rectangle,
    ) {
        // Iced's picker exposes an overlay but no keyboard cancel handler.
        // Reset only this picker's widget-local open/hover state on Escape;
        // the selected value lives in PlayerDomainState, and parent scroll
        // state remains intact. No synthetic pointer event or command is sent.
        if matches!(self.scope, PlaybackInputScope::Picker)
            && let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key:
                    iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                repeat,
                ..
            }) = event
            && self
                .content
                .as_widget_mut()
                .overlay(tree, layout, renderer, viewport, iced::Vector::ZERO)
                .is_some()
        {
            if !repeat {
                *tree = iced::advanced::widget::Tree::new(&self.content);
                shell.invalidate_layout();
                shell.request_redraw();
            }
            shell.capture_event();
            return;
        }
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );

        let (PlaybackInputScope::Menu(close) | PlaybackInputScope::Part(close)) =
            &self.scope
        else {
            return;
        };
        if !shell.is_event_captured()
            && let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key:
                    iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                repeat: false,
                ..
            }) = event
        {
            shell.publish(close.clone());
            shell.capture_event();
        }

        if matches!(self.scope, PlaybackInputScope::Menu(_))
            && matches!(
                event,
                iced::Event::Mouse(_)
                    | iced::Event::Touch(_)
                    | iced::Event::Keyboard(_)
                    | iced::Event::InputMethod(_)
            )
        {
            shell.capture_event();
        }
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &Renderer,
    ) -> iced::mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<
        iced::advanced::overlay::Element<'b, PlayerMessage, Theme, Renderer>,
    > {
        self.content.as_widget_mut().overlay(
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// Helper functions for formatting time
pub fn format_time(seconds: f64) -> String {
    let total_seconds = seconds as u64;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let secs = total_seconds % 60;

    if hours > 0 {
        format!("{:02}:{:02}:{:02}", hours, minutes, secs)
    } else {
        format!("{:02}:{:02}", minutes, secs)
    }
}

/// Calculate seek position from slider interaction
pub fn calculate_seek_position(x: f32, width: f32, duration: f64) -> f64 {
    let normalized = (x / width).clamp(0.0, 1.0);
    normalized as f64 * duration
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        BufferState, PlaybackCapabilities, PlaybackError, PlaybackErrorKind,
        PlaybackTarget, SessionGeneration,
    };

    #[test]
    fn hiding_the_pointer_does_not_generate_motion_or_lose_the_next_move() {
        use iced::{
            Event, Point,
            mouse::{Cursor, Event as Mouse, Interaction},
        };
        use iced_runtime::user_interface::{Cache, State, UserInterface};

        let size = iced::Size::new(200.0, 120.0);
        let mut cache = Cache::new();
        let mut interaction = |visible, event, cursor| {
            let video = playback_mouse_area(
                mouse_area(
                    Space::new().width(Length::Fill).height(Length::Fill),
                )
                .on_press(PlayerMessage::VideoClicked),
                visible,
            );
            let mut renderer = ();
            let mut ui = UserInterface::build(
                video,
                size,
                std::mem::take(&mut cache),
                &mut renderer,
            );
            let mut messages = Vec::new();
            let (state, _) = ui.update(
                &[event],
                cursor,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            let State::Updated {
                mouse_interaction, ..
            } = state
            else {
                panic!("unexpected rebuild")
            };
            cache = ui.into_cache();
            (mouse_interaction, messages)
        };
        let redraw = || {
            Event::Window(iced::window::Event::RedrawRequested(
                std::time::Instant::now(),
            ))
        };
        let motion = |position| Event::Mouse(Mouse::CursorMoved { position });
        let at = Point::new(120.0, 60.0);
        let (active, _) = interaction(true, motion(at), Cursor::Available(at));
        assert_ne!(active, Interaction::Hidden);
        let (idle, messages) =
            interaction(false, redraw(), Cursor::Available(at));
        assert_eq!(idle, Interaction::Hidden);
        assert!(messages.is_empty());

        let moved = Point::new(140.0, 60.0);
        let (_, messages) =
            interaction(false, motion(moved), Cursor::Available(moved));
        assert!(
            matches!(messages.as_slice(), [PlayerMessage::MouseMoved(p)] if *p == moved)
        );
        let (restored, _) =
            interaction(true, redraw(), Cursor::Available(moved));
        assert_eq!(restored, active);
        let (outside, messages) = interaction(
            false,
            Event::Mouse(Mouse::CursorLeft),
            Cursor::Unavailable,
        );
        assert_eq!(outside, Interaction::None);
        assert!(matches!(messages.as_slice(), [PlayerMessage::PointerLeft]));
    }

    fn menu_input_fixture() -> Element<'static, PlayerMessage, Theme, ()> {
        menu_input_scene(
            iced::widget::button(Space::new().width(80.0).height(30.0))
                .on_press(PlayerMessage::SetPlaybackSpeed(1.25))
                .into(),
        )
    }

    fn menu_input_scene(
        child: Element<'static, PlayerMessage, Theme, ()>,
    ) -> Element<'static, PlayerMessage, Theme, ()> {
        let background =
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(PlayerMessage::VideoClicked)
                .on_release(PlayerMessage::SeekRelease)
                .on_scroll(|_| PlayerMessage::SeekRelative(10.0));
        let content = container(child).width(Length::Fill).height(Length::Fill);
        iced::widget::Stack::with_children([
            background.into(),
            Element::new(PlaybackMenuInput {
                content: content.into(),
                scope: PlaybackInputScope::Menu(PlayerMessage::ToggleSettings),
            }),
        ])
        .into()
    }

    fn menu_key(key: iced::keyboard::key::Named, repeat: bool) -> iced::Event {
        use iced::keyboard::{
            self, Key,
            key::{Code, Named, Physical},
        };
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modified_key: Key::Named(key),
            physical_key: Physical::Code(match key {
                Named::Space => Code::Space,
                Named::ArrowRight => Code::ArrowRight,
                _ => Code::Escape,
            }),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::default(),
            text: None,
            repeat,
        })
    }

    #[test]
    fn playback_menu_input_blocks_video_and_shortcuts_then_closes_once() {
        use iced::{Event, keyboard::key::Named, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};
        let mut renderer = ();
        let mut ui = UserInterface::build(
            menu_input_fixture(),
            iced::Size::new(200.0, 120.0),
            Cache::new(),
            &mut renderer,
        );
        let events = [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: 20.0 },
            }),
            menu_key(Named::Space, false),
            menu_key(Named::ArrowRight, false),
            menu_key(Named::Escape, true),
            menu_key(Named::Escape, false),
        ];
        let mut messages = Vec::new();
        let (_, statuses) = ui.update(
            &events,
            mouse::Cursor::Available(iced::Point::new(150.0, 80.0)),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        assert!(
            statuses
                .iter()
                .all(|status| *status == iced::event::Status::Captured)
        );
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0], PlayerMessage::ToggleSettings));
    }

    #[test]
    fn playback_menu_input_preserves_child_selection() {
        use iced::{Event, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};
        let mut renderer = ();
        let mut ui = UserInterface::build(
            menu_input_fixture(),
            iced::Size::new(200.0, 120.0),
            Cache::new(),
            &mut renderer,
        );
        let mut messages = Vec::new();
        let (_, statuses) = ui.update(
            &[
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(iced::Point::new(8.0, 8.0)),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        assert!(
            statuses
                .iter()
                .all(|status| *status == iced::event::Status::Captured)
        );
        assert_eq!(messages.len(), 1);
        assert!(
            matches!(messages[0], PlayerMessage::SetPlaybackSpeed(speed) if speed == 1.25)
        );
    }

    #[test]
    fn playback_menu_input_escape_closes_picker_before_menu() {
        use iced::{Event, keyboard::key::Named, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};
        let picker = playback_menu_picker(
            iced::widget::pick_list(
                [1.0, 1.25, 2.0],
                Some(1.0),
                PlayerMessage::SetPlaybackSpeed,
            )
            .width(100.0),
        );
        let mut renderer = ();
        let mut ui = UserInterface::build(
            menu_input_scene(picker),
            iced::Size::new(200.0, 120.0),
            Cache::new(),
            &mut renderer,
        );
        let mut messages = Vec::new();
        let cursor = mouse::Cursor::Available(iced::Point::new(8.0, 8.0));
        ui.update(
            &[Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))],
            cursor,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        let (_, statuses) = ui.update(
            &[menu_key(Named::Escape, false)],
            cursor,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        assert!(
            statuses
                .iter()
                .all(|status| *status == iced::event::Status::Captured)
        );
        assert!(
            messages.is_empty(),
            "picker Escape must not close the menu or issue a playback setting"
        );
        ui.update(
            &[
                menu_key(Named::Escape, true),
                menu_key(Named::Escape, false),
            ],
            cursor,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0], PlayerMessage::ToggleSettings));
    }

    fn snapshot(target: PlaybackTarget) -> PlaybackSnapshot {
        PlaybackSnapshot::new(
            SessionGeneration::INITIAL,
            target,
            PlaybackCapabilities::default(),
        )
    }

    #[test]
    fn transient_surface_status_is_derived_from_snapshot_state() {
        let mut snapshot = snapshot(PlaybackTarget::MPV_NATIVE_WINDOW);

        snapshot.state = PlaybackState::Loading;
        assert_eq!(
            PlaybackSurfaceStatus::from_snapshot(&snapshot),
            Some(PlaybackSurfaceStatus::Loading)
        );

        snapshot.state = PlaybackState::Buffering;
        snapshot.buffer = BufferState {
            buffering: true,
            percentage: Some(0.426),
            ..BufferState::default()
        };
        let status = PlaybackSurfaceStatus::from_snapshot(&snapshot)
            .expect("buffering has a status plate");
        assert_eq!(
            status,
            PlaybackSurfaceStatus::Buffering {
                percentage: Some(43)
            }
        );
        assert_eq!(status.detail().as_deref(), Some("43% buffered"));

        snapshot.state = PlaybackState::Seeking;
        assert_eq!(
            PlaybackSurfaceStatus::from_snapshot(&snapshot),
            Some(PlaybackSurfaceStatus::Seeking)
        );

        snapshot.state = PlaybackState::Playing;
        assert_eq!(PlaybackSurfaceStatus::from_snapshot(&snapshot), None);
    }

    #[test]
    fn integrated_presenter_readiness_has_an_explicit_status() {
        let mut snapshot = snapshot(PlaybackTarget::MPV_INTEGRATED);
        snapshot.state = PlaybackState::Playing;

        snapshot.presenter = PresenterState::AwaitingHost;
        assert_eq!(
            PlaybackSurfaceStatus::from_snapshot(&snapshot),
            Some(PlaybackSurfaceStatus::AwaitingHost)
        );

        snapshot.presenter = PresenterState::AwaitingVideoOutput;
        assert_eq!(
            PlaybackSurfaceStatus::from_snapshot(&snapshot),
            Some(PlaybackSurfaceStatus::AwaitingVideoOutput)
        );

        snapshot.presenter = PresenterState::Attached;
        assert_eq!(PlaybackSurfaceStatus::from_snapshot(&snapshot), None);

        // The host can detach while the integrated session winds down.
        snapshot.presenter = PresenterState::Detached;
        assert_eq!(PlaybackSurfaceStatus::from_snapshot(&snapshot), None);

        // A native-window target does not wait on an Iced presenter either.
        snapshot.target = PlaybackTarget::MPV_NATIVE_WINDOW;
        assert_eq!(PlaybackSurfaceStatus::from_snapshot(&snapshot), None);
    }

    #[test]
    fn failures_use_structured_snapshot_errors_with_safe_fallback_text() {
        let mut snapshot = snapshot(PlaybackTarget::MPV_NATIVE_WINDOW);
        snapshot.state = PlaybackState::Failed;
        assert_eq!(
            PlaybackSurfaceStatus::from_snapshot(&snapshot),
            Some(PlaybackSurfaceStatus::PlaybackFailed(
                "Playback failed.".to_string()
            ))
        );

        snapshot.last_error = Some(PlaybackError::new(
            PlaybackErrorKind::UnsupportedMedia,
            "Unsupported codec",
        ));
        assert_eq!(
            PlaybackSurfaceStatus::from_snapshot(&snapshot),
            Some(PlaybackSurfaceStatus::PlaybackFailed(
                "Unsupported codec".to_string()
            ))
        );

        snapshot.state = PlaybackState::Playing;
        snapshot.presenter = PresenterState::Failed;
        assert_eq!(
            PlaybackSurfaceStatus::from_snapshot(&snapshot),
            Some(PlaybackSurfaceStatus::PresenterFailed(
                "Unsupported codec".to_string()
            ))
        );
    }
}
