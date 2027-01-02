//! 10-foot player overlay and controller action handling.
//!
//! This module keeps the existing player/video pipeline intact and layers a
//! TV-scale transport HUD over it only while the existing player controls are
//! visible. Keyboard/controller focus is derived from the rendered control
//! rectangles and resolved with the shared spatial focus scorer.

use std::sync::{Mutex, MutexGuard};

use crate::domains::ui::channels::broadcast;
use crate::{
    common::{
        controller_input::{
            ControllerButton, ControllerEvent, ControllerInputMapper,
        },
        focus::{
            FocusLayoutRect, FocusMargins, FocusRect, SpatialAction,
            SpatialDirection, SpatialFocusBuilder, SpatialFocusId,
            SpatialFocusState, SpatialFocusable,
        },
        messages::{DomainMessage, DomainUpdateResult},
        ui_utils::lucide_font,
    },
    domains::{
        player::{messages::PlayerMessage, state::PlayerDomainState},
        ui::{
            shell_ui::{UiShellMessage, tenfoot::Message as ShellInput},
            types::ViewState,
        },
    },
    infra::constants::player::seeking::{
        SEEK_BACKWARD_COURSE, SEEK_FORWARD_COURSE,
    },
    state::State,
};
use ferrex_player_kit::{tone, word};
use ferrex_player_playback::{
    contract::{FilmQuality, PlaybackState, TrackId},
    film_panel::{
        SCALE_HEIGHT, SOURCE_HEADING, SOURCE_HEIGHT, SOURCE_WIDTH,
        film_details, film_note, quality_scale, source_heading, source_list,
    },
    story::Action as StoryAction,
    theme::{
        accent, amount, button_raised, button_transparent, container_film_note,
        off, quiet,
    },
    view::{
        playback_mouse_area, playback_status_overlay, playback_surface_status,
    },
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Shadow,
    Subscription, Theme, Vector,
    event::{self, Event as RuntimeEvent},
    keyboard::{self, Key, Modifiers, key::Named},
    widget::{Space, button, column, container, mouse_area, row, text},
};
use lucide_icons::Icon;

const PLAY_ID: &str = "10ft.player.play_pause";
const REWIND_ID: &str = "10ft.player.seek_back";
const FORWARD_ID: &str = "10ft.player.seek_forward";
const PREVIOUS_ID: &str = "10ft.player.previous";
const NEXT_ID: &str = "10ft.player.next";
const SUBTITLE_ID: &str = "10ft.player.subtitles";
const AUDIO_ID: &str = "10ft.player.audio";
const QUALITY_ID: &str = "10ft.player.quality";
const DETAILS_ID: &str = "10ft.player.details";
const FULLSCREEN_ID: &str = "10ft.player.fullscreen";
const EXIT_ID: &str = "10ft.player.exit";
const QUEUE_ID: &str = "10ft.player.queue";
const OUTPUTS_ID: &str = "10ft.player.outputs";
const BROADCAST_ID: &str = "10ft.player.broadcast";
const LIVE_EDGE_ID: &str = "10ft.player.live";
const STORY_ID: &str = "10ft.player.story";
const EXCHANGE_ID: &str = "10ft.player.exchange";
const RESTORE_ID: &str = "10ft.player.restore";
const PAUSE_ACTIONS: [&str; 2] =
    ["10ft.player.pause-story", "10ft.player.pause-follow"];
const COMMAND_IDS: [&str; 11] = [
    STORY_ID,
    SUBTITLE_ID,
    AUDIO_ID,
    QUALITY_ID,
    DETAILS_ID,
    QUEUE_ID,
    OUTPUTS_ID,
    BROADCAST_ID,
    LIVE_EDGE_ID,
    FULLSCREEN_ID,
    EXIT_ID,
];

// The decoder exposes a different set of actions for a growing recording,
// an airing at the live edge and delayed TV. Draw and navigate the same row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Commands {
    Standard,
    Broadcast { quick: bool, jump: bool },
}

impl Commands {
    fn ids(self) -> impl Iterator<Item = &'static str> {
        COMMAND_IDS.into_iter().filter(move |&id| match self {
            Self::Standard => !matches!(id, BROADCAST_ID | LIVE_EDGE_ID),
            Self::Broadcast { quick, jump } => match id {
                SUBTITLE_ID | AUDIO_ID | FULLSCREEN_ID | EXIT_ID => true,
                BROADCAST_ID => quick,
                LIVE_EDGE_ID => jump,
                _ => false,
            },
        })
    }
}

#[derive(Debug, Default)]
struct OverlayRuntime {
    focused: Option<SpatialFocusId>,
    menu: Option<PlayerMenu>,
    menu_focus: Option<TrackChoice>,
    menu_index: usize,
}

static OVERLAY_RUNTIME: Mutex<OverlayRuntime> = Mutex::new(OverlayRuntime {
    focused: None,
    menu: None,
    menu_focus: None,
    menu_index: 0,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PlayerMenu {
    Story,
    Subtitles,
    Audio,
    Quality,
    Details,
    Queue,
}

impl PlayerMenu {
    /// The control that opens it.
    fn opener(self) -> SpatialFocusId {
        SpatialFocusId::from(match self {
            Self::Story => STORY_ID,
            Self::Subtitles => SUBTITLE_ID,
            Self::Audio => AUDIO_ID,
            Self::Quality => QUALITY_ID,
            Self::Details => DETAILS_ID,
            Self::Queue => QUEUE_ID,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum TrackChoice {
    Story(StoryAction, &'static str),
    Subtitle(Option<TrackId>),
    Audio(TrackId),
    Source(String),
    Quality(FilmQuality),
    Queue(String, u64),
    QueuePage(u32),
    SkipTurn(uuid::Uuid),
    ReviewEnd(uuid::Uuid),
    CancelEnd(uuid::Uuid),
    Finish(uuid::Uuid),
    Close(PlayerMenu),
}
impl TrackChoice {
    fn message(&self) -> PlayerMessage {
        match self {
            Self::Story(action, _) => PlayerMessage::Story(action.clone()),
            Self::Close(PlayerMenu::Story) => {
                PlayerMessage::Story(StoryAction::Back)
            }
            Self::Subtitle(id) => {
                PlayerMessage::SubtitleTrackSelected(id.clone())
            }
            Self::Audio(id) => PlayerMessage::AudioTrackSelected(id.clone()),
            Self::Source(file) => PlayerMessage::SourceSelected(file.clone()),
            Self::Quality(quality) => PlayerMessage::QualitySelected(*quality),
            Self::Queue(key, attempt) => {
                PlayerMessage::QueueJump(key.clone(), *attempt)
            }
            Self::SkipTurn(id) => PlayerMessage::SkipChannelTurn(*id),
            Self::ReviewEnd(id) => PlayerMessage::ReviewLineupEnd(*id),
            Self::CancelEnd(token) => PlayerMessage::CancelLineupEnd(*token),
            Self::Finish(token) => PlayerMessage::FinishLineup(*token),
            Self::QueuePage(offset) => PlayerMessage::QueuePage(*offset),
            Self::Close(PlayerMenu::Queue) => PlayerMessage::ToggleQueue,
            Self::Close(PlayerMenu::Subtitles) => {
                PlayerMessage::ToggleSubtitleMenu
            }
            Self::Close(PlayerMenu::Audio) => PlayerMessage::ToggleSettings,
            Self::Close(PlayerMenu::Quality) => {
                PlayerMessage::ToggleQualityScale
            }
            Self::Close(PlayerMenu::Details) => {
                PlayerMessage::ToggleFilmDetails
            }
        }
    }
}

fn active_menu(player: &PlayerDomainState) -> Option<PlayerMenu> {
    if player.story.open {
        Some(PlayerMenu::Story)
    } else if player.queue_open {
        Some(PlayerMenu::Queue)
    } else if player.show_subtitle_menu {
        Some(PlayerMenu::Subtitles)
    } else if player.show_settings {
        Some(PlayerMenu::Audio)
    } else if player.show_quality_scale {
        Some(PlayerMenu::Quality)
    } else if player.show_film_details {
        Some(PlayerMenu::Details)
    } else {
        None
    }
}

fn track_choices(
    player: &PlayerDomainState,
    menu: PlayerMenu,
) -> Vec<TrackChoice> {
    let mut choices = match menu {
        PlayerMenu::Queue => {
            if let Some(token) = player.reviewing_lineup_end() {
                return vec![
                    TrackChoice::CancelEnd(token),
                    TrackChoice::Finish(token),
                ];
            }
            let mut rows: Vec<_> = player
                .queue
                .as_ref()
                .map(|queue| {
                    queue
                        .entries
                        .iter()
                        .map(|row| {
                            TrackChoice::Queue(
                                row.item.key.clone(),
                                player.playback_attempt,
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let Some(queue) = &player.queue {
                if let (Some(id), Some(at)) = (
                    player.skip_turn_id(),
                    queue.entries.iter().position(|row| row.is_current),
                ) {
                    rows.insert(at + 1, TrackChoice::SkipTurn(id));
                }
                if let Some(id) = player.last_title_id() {
                    rows.push(TrackChoice::ReviewEnd(id));
                }
                if queue.offset > 0 {
                    rows.push(TrackChoice::QueuePage(
                        queue.offset.saturating_sub(256),
                    ));
                }
                if queue.offset + (queue.entries.len() as u32)
                    < queue.facts.total_entries
                {
                    rows.push(TrackChoice::QueuePage(queue.offset + 256));
                }
            }
            rows
        }
        PlayerMenu::Subtitles => std::iter::once(TrackChoice::Subtitle(None))
            .chain(
                player
                    .available_subtitle_tracks
                    .iter()
                    .map(|t| TrackChoice::Subtitle(Some(t.id.clone()))),
            )
            .collect::<Vec<_>>(),
        PlayerMenu::Audio => player
            .available_audio_tracks
            .iter()
            .map(|t| TrackChoice::Audio(t.id.clone()))
            .collect(),
        PlayerMenu::Quality => {
            let sources = player.sources().into_iter();
            let sources = sources.map(|one| TrackChoice::Source(one.file));
            let steps = player.quality_scale().map(|scale| {
                let steps = scale.steps.into_iter().map(|step| step.quality);
                std::iter::once(FilmQuality::Auto).chain(steps)
            });
            let steps = steps.into_iter().flatten();
            return sources.chain(steps.map(TrackChoice::Quality)).collect();
        }
        PlayerMenu::Details => Vec::new(),
        PlayerMenu::Story => {
            return player
                .story
                .choices()
                .into_iter()
                .map(|(action, title)| TrackChoice::Story(action, title))
                .collect();
        }
    };
    choices.push(TrackChoice::Close(menu));
    choices
}

fn menu_focus(
    menu: PlayerMenu,
    choices: &[TrackChoice],
    selected: Option<&TrackChoice>,
) -> usize {
    let mut runtime = overlay_runtime();
    // A mouse click can replace the current remote menu. The first
    // activation in any new question must land on Cancel.
    let same = runtime.menu == Some(menu)
        && (!matches!(
            choices.first(),
            Some(
                TrackChoice::CancelEnd(_)
                    | TrackChoice::Story(StoryAction::Back, _)
            )
        ) || runtime
            .menu_focus
            .as_ref()
            .is_some_and(|focus| choices.contains(focus)));
    let index = if same {
        runtime
            .menu_focus
            .as_ref()
            .and_then(|focus| choices.iter().position(|choice| choice == focus))
            .unwrap_or(runtime.menu_index.min(choices.len().saturating_sub(1)))
    } else {
        runtime.focused = Some(menu.opener());
        selected
            .and_then(|focus| choices.iter().position(|choice| choice == focus))
            .unwrap_or(0)
    };
    runtime.menu = Some(menu);
    runtime.menu_index = index;
    runtime.menu_focus = choices.get(index).cloned();
    index
}

fn dismiss_menu_focus(menu: PlayerMenu) {
    let mut runtime = overlay_runtime();
    runtime.menu = None;
    runtime.menu_focus = None;
    runtime.focused = Some(menu.opener());
}

fn player_viewport_size(state: &State) -> iced::Size {
    state
        .windows
        .player_overlay_size()
        .unwrap_or(state.window_size)
}

fn overlay_runtime() -> MutexGuard<'static, OverlayRuntime> {
    OVERLAY_RUNTIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, Copy)]
struct PlayerOverlayLayout;

impl PlayerOverlayLayout {
    /// The commands do not fit beside the transport of a narrower player.
    const STACKED_BELOW: f32 = 1910.0;
    const STACKED_GAP: f32 = 12.0;

    const TOP_PAD_TOP: f32 = 28.0;
    const TOP_PAD_X: f32 = 44.0;
    const TOP_PAD_BOTTOM: f32 = 18.0;

    const PANEL_PAD_TOP: f32 = 18.0;
    const PANEL_PAD_RIGHT: f32 = 44.0;
    const PANEL_PAD_BOTTOM: f32 = 26.0;
    const PANEL_PAD_LEFT: f32 = 44.0;
    const PANEL_COLUMN_GAP: f32 = 16.0;

    const TIME_LABEL_W: f32 = 124.0;
    const PROGRESS_ROW_GAP: f32 = 18.0;
    const PROGRESS_ROW_H: f32 = 32.0;
    const PROGRESS_H: f32 = 18.0;
    const PROGRESS_VISUAL_H: f32 = 8.0;

    const CONTROL_ROW_GAP: f32 = 28.0;
    const CONTROL_ROW_H: f32 = Self::PLAY_H;

    const TRANSPORT_GAP: f32 = 10.0;
    const TRANSPORT_SMALL_W: f32 = 64.0;
    const TRANSPORT_SMALL_H: f32 = 58.0;
    const PLAY_W: f32 = 82.0;
    const PLAY_H: f32 = 70.0;

    const COMMAND_GAP: f32 = 6.0;
    const COMMAND_H: f32 = 52.0;
    const FOCUS_MARGIN_X: f32 = 8.0;
    const FOCUS_MARGIN_Y: f32 = 6.0;
    const STORY_W: f32 = 62.0;
    const EXCHANGE_W: f32 = 152.;
    const RESTORE_W: f32 = 248.;
    fn exchange_enabled_at(width: f32) -> bool {
        Self::transport_row_x(width)
            - Self::PANEL_PAD_LEFT
            - Self::CONTROL_ROW_GAP
            >= Self::EXCHANGE_W
    }
    fn restore_enabled_at(width: f32) -> bool {
        Self::transport_row_x(width)
            - Self::PANEL_PAD_LEFT
            - Self::CONTROL_ROW_GAP
            >= Self::RESTORE_W
    }
    const SUBTITLE_W: f32 = 66.0;
    const AUDIO_W: f32 = 86.0;
    const ICON_W: f32 = 50.0;
    const FULLSCREEN_W: f32 = 92.0;
    const EXIT_W: f32 = 72.0;

    const PANEL_H: f32 = Self::PANEL_PAD_TOP
        + Self::PROGRESS_ROW_H
        + Self::PANEL_COLUMN_GAP
        + Self::CONTROL_ROW_H
        + Self::PANEL_PAD_BOTTOM;

    fn focus_margins() -> FocusMargins {
        FocusMargins::symmetric(Self::FOCUS_MARGIN_X, Self::FOCUS_MARGIN_Y)
    }

    fn focus_layout(layout: FocusLayoutRect) -> FocusLayoutRect {
        layout.expanded(Self::focus_margins())
    }

    fn viewport_width(width: f32) -> f32 {
        width.max(1.0)
    }

    fn viewport_height(height: f32) -> f32 {
        height.max(1.0)
    }

    fn top_bar_padding() -> Padding {
        Padding {
            top: Self::TOP_PAD_TOP,
            right: Self::TOP_PAD_X,
            bottom: Self::TOP_PAD_BOTTOM,
            left: Self::TOP_PAD_X,
        }
    }

    fn panel_padding() -> Padding {
        Padding {
            top: Self::PANEL_PAD_TOP,
            right: Self::PANEL_PAD_RIGHT,
            bottom: Self::PANEL_PAD_BOTTOM,
            left: Self::PANEL_PAD_LEFT,
        }
    }

    fn stacked(width: f32) -> bool {
        width < Self::STACKED_BELOW
    }

    fn panel_height(width: f32) -> f32 {
        Self::PANEL_H
            + if Self::stacked(width) {
                Self::STACKED_GAP + Self::COMMAND_H
            } else {
                0.0
            }
    }

    fn panel_y(viewport_width: f32, viewport_height: f32) -> f32 {
        Self::viewport_height(viewport_height)
            - Self::panel_height(viewport_width)
    }

    fn content_width(viewport_width: f32) -> f32 {
        (Self::viewport_width(viewport_width)
            - Self::PANEL_PAD_LEFT
            - Self::PANEL_PAD_RIGHT)
            .max(0.0)
    }

    fn progress_rect(
        viewport_width: f32,
        viewport_height: f32,
    ) -> FocusLayoutRect {
        let content_width = Self::content_width(viewport_width);
        FocusLayoutRect::new(
            Self::PANEL_PAD_LEFT + Self::TIME_LABEL_W + Self::PROGRESS_ROW_GAP,
            Self::panel_y(viewport_width, viewport_height)
                + Self::PANEL_PAD_TOP
                + (Self::PROGRESS_ROW_H - Self::PROGRESS_H) / 2.0,
            (content_width
                - Self::TIME_LABEL_W * 2.0
                - Self::PROGRESS_ROW_GAP * 2.0)
                .max(0.0),
            Self::PROGRESS_H,
        )
    }

    fn control_row_y(viewport_width: f32, viewport_height: f32) -> f32 {
        Self::panel_y(viewport_width, viewport_height)
            + Self::PANEL_PAD_TOP
            + Self::PROGRESS_ROW_H
            + Self::PANEL_COLUMN_GAP
    }

    fn transport_row_width() -> f32 {
        Self::TRANSPORT_SMALL_W * 4.0 + Self::PLAY_W + Self::TRANSPORT_GAP * 4.0
    }

    fn transport_row_x(viewport_width: f32) -> f32 {
        let content_width = Self::content_width(viewport_width);
        let side_slot = ((content_width
            - Self::transport_row_width()
            - Self::CONTROL_ROW_GAP * 2.0)
            / 2.0)
            .max(0.0);

        Self::PANEL_PAD_LEFT + side_slot + Self::CONTROL_ROW_GAP
    }

    fn transport_button_size(id: &str) -> (f32, f32) {
        if id == PLAY_ID {
            (Self::PLAY_W, Self::PLAY_H)
        } else {
            (Self::TRANSPORT_SMALL_W, Self::TRANSPORT_SMALL_H)
        }
    }

    fn transport_button_rect(
        viewport_width: f32,
        viewport_height: f32,
        id: &str,
    ) -> FocusLayoutRect {
        let row_x = Self::transport_row_x(viewport_width);
        let small_pitch = Self::TRANSPORT_SMALL_W + Self::TRANSPORT_GAP;
        let x = match id {
            PREVIOUS_ID => row_x,
            REWIND_ID => row_x + small_pitch,
            PLAY_ID => row_x + small_pitch * 2.0,
            FORWARD_ID => {
                row_x + small_pitch * 2.0 + Self::PLAY_W + Self::TRANSPORT_GAP
            }
            NEXT_ID => {
                row_x
                    + small_pitch * 2.0
                    + Self::PLAY_W
                    + Self::TRANSPORT_GAP
                    + Self::TRANSPORT_SMALL_W
                    + Self::TRANSPORT_GAP
            }
            _ => row_x,
        };
        let (width, height) = Self::transport_button_size(id);

        FocusLayoutRect::new(
            x,
            Self::control_row_y(viewport_width, viewport_height)
                + (Self::CONTROL_ROW_H - height) / 2.0,
            width,
            height,
        )
    }

    fn command_button_width(id: &str) -> f32 {
        match id {
            STORY_ID => Self::STORY_W,
            EXCHANGE_ID => Self::EXCHANGE_W,
            RESTORE_ID => Self::RESTORE_W,
            SUBTITLE_ID => Self::SUBTITLE_W,
            AUDIO_ID => Self::AUDIO_W,
            QUALITY_ID | DETAILS_ID => Self::ICON_W,
            FULLSCREEN_ID => Self::FULLSCREEN_W,
            EXIT_ID => Self::EXIT_W,
            BROADCAST_ID => 126.,
            LIVE_EDGE_ID => 138.,
            QUEUE_ID => Self::AUDIO_W,
            _ => Self::AUDIO_W,
        }
    }

    fn command_row_width(commands: Commands) -> f32 {
        commands
            .ids()
            .map(|id| Self::command_button_width(id) + Self::COMMAND_GAP)
            .sum::<f32>()
            - Self::COMMAND_GAP
    }

    fn command_row_x(viewport_width: f32, commands: Commands) -> f32 {
        let width = Self::command_row_width(commands);
        if Self::stacked(viewport_width) {
            (viewport_width - width) / 2.0
        } else {
            Self::PANEL_PAD_LEFT + Self::content_width(viewport_width) - width
        }
    }

    fn command_button_rect(
        viewport_width: f32,
        viewport_height: f32,
        id: &str,
        commands: Commands,
    ) -> FocusLayoutRect {
        let x = Self::command_row_x(viewport_width, commands)
            + commands
                .ids()
                .take_while(|&candidate| candidate != id)
                .map(|candidate| {
                    Self::command_button_width(candidate) + Self::COMMAND_GAP
                })
                .sum::<f32>();
        let width = Self::command_button_width(id);

        FocusLayoutRect::new(
            x,
            Self::control_row_y(viewport_width, viewport_height)
                + if Self::stacked(viewport_width) {
                    Self::CONTROL_ROW_H + Self::STACKED_GAP
                } else {
                    (Self::CONTROL_ROW_H - Self::COMMAND_H) / 2.0
                },
            width,
            Self::COMMAND_H,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TenFootPlayerInputSnapshot {
    has_internal_video: bool,
    overlay_visible: bool,
    viewport_width_bits: u32,
    viewport_height_bits: u32,
    scale_bits: u32,
    menu: Option<PlayerMenu>,
    choices: Vec<TrackChoice>,
    selected: Option<TrackChoice>,
    can_play: bool,
    can_seek: bool,
    can_previous: bool,
    can_next: bool,
    commands: Commands,
    has_qualities: bool,
    has_details: bool,
    has_story: bool,
    exchange: bool,
    restore: bool,
    exchange_blocked: Option<&'static str>,
    disabled_story: Vec<StoryAction>,
    pause_actions: [Option<StoryAction>; 2],
}

impl TenFootPlayerInputSnapshot {
    fn from_state(state: &State) -> Self {
        let player = &state.domains.player.state;
        let has_internal_video = player.has_internal_session();
        let overlay_visible = overlay_controls_visible(player);
        let viewport = player_viewport_size(state);
        let menu = active_menu(player);
        let transport = crate::remote::party::transport(state);

        Self {
            has_internal_video,
            can_play: transport.can_play(),
            can_seek: broadcast::active(state) || transport.can_seek(player),
            can_previous: broadcast::switching(state)
                || transport.can_previous(player),
            can_next: broadcast::switching(state) || transport.can_next(player),
            commands: if broadcast::active(state) {
                Commands::Broadcast {
                    quick: broadcast::quick_action(state).is_some(),
                    jump: broadcast::can_jump(state),
                }
            } else {
                Commands::Standard
            },
            has_qualities: player.film_choice().is_some(),
            has_details: player.has_film_details(),
            has_story: player.story.available,
            exchange: player.story.available
                && player.story.tools
                && !player.story.shared
                && PlayerOverlayLayout::exchange_enabled_at(
                    viewport.width / state.domains.ui.state.size_provider.scale,
                ),
            restore: player.story.tools
                && !player.story.shared
                && player.story.restore.is_some()
                && PlayerOverlayLayout::restore_enabled_at(
                    viewport.width / state.domains.ui.state.size_provider.scale,
                ),
            exchange_blocked: player
                .story
                .disabled_reason(&StoryAction::Exchange),
            pause_actions: if menu.is_none()
                && overlay_visible
                && player.track_notification.is_none()
            {
                player.couch_pause_actions(
                    viewport,
                    state.domains.ui.state.size_provider.scale,
                )
            } else {
                [None, None]
            },
            disabled_story: if menu == Some(PlayerMenu::Story) {
                player
                    .story
                    .choices()
                    .into_iter()
                    .map(|(action, _)| action)
                    .filter(|action| {
                        player.story.disabled_reason(action).is_some()
                    })
                    .collect()
            } else {
                Vec::new()
            },
            overlay_visible,
            viewport_width_bits: viewport.width.to_bits(),
            viewport_height_bits: viewport.height.to_bits(),
            scale_bits: state.domains.ui.state.size_provider.scale.to_bits(),
            menu,
            choices: menu
                .map_or_else(Vec::new, |menu| track_choices(player, menu)),
            selected: menu.and_then(|menu| match menu {
                PlayerMenu::Subtitles => Some(TrackChoice::Subtitle(
                    player
                        .current_subtitle_track
                        .clone()
                        .filter(|_| player.subtitles_enabled),
                )),
                PlayerMenu::Audio => {
                    player.current_audio_track.clone().map(TrackChoice::Audio)
                }
                PlayerMenu::Quality => {
                    let mut sources = player.sources().into_iter();
                    let plays = sources.find(|one| one.plays);
                    let scale = player.quality_scale();
                    let chosen =
                        scale.map(|it| TrackChoice::Quality(it.chosen));
                    chosen.or(plays.map(|one| TrackChoice::Source(one.file)))
                }
                PlayerMenu::Details | PlayerMenu::Story => None,
                PlayerMenu::Queue => player
                    .queue
                    .as_ref()
                    .and_then(|queue| queue.facts.current_key.clone())
                    .map(|key| {
                        TrackChoice::Queue(key, player.playback_attempt)
                    }),
            }),
        }
    }

    fn focusables(&self) -> Vec<SpatialFocusable> {
        let mut controls = scaled_focusables_for_viewport(
            f32::from_bits(self.viewport_width_bits),
            f32::from_bits(self.viewport_height_bits),
            f32::from_bits(self.scale_bits),
            self.has_internal_video && self.overlay_visible,
            self.commands,
        );
        for control in &mut controls {
            if control.id.as_str() == PLAY_ID {
                control.enabled &= self.can_play;
            }
            if matches!(control.id.as_str(), REWIND_ID | FORWARD_ID) {
                control.enabled &= self.can_seek;
            }
            if control.id.as_str() == PREVIOUS_ID {
                control.enabled &= self.can_previous;
            }
            if control.id.as_str() == NEXT_ID {
                control.enabled &= self.can_next;
            }
            if control.id.as_str() == QUALITY_ID {
                control.enabled &= self.has_qualities;
            }
            if control.id.as_str() == DETAILS_ID {
                control.enabled &= self.has_details;
            }
            if control.id.as_str() == STORY_ID {
                control.enabled &= self.has_story;
            }
        }
        if (self.exchange || self.restore)
            && self.has_internal_video
            && self.overlay_visible
        {
            let scale = f32::from_bits(self.scale_bits);
            let w = f32::from_bits(self.viewport_width_bits) / scale;
            let h = f32::from_bits(self.viewport_height_bits) / scale;
            let left = PlayerOverlayLayout::transport_row_x(w);
            let x = left
                - PlayerOverlayLayout::CONTROL_ROW_GAP
                - PlayerOverlayLayout::EXCHANGE_W;
            let y = PlayerOverlayLayout::control_row_y(w, h)
                + (PlayerOverlayLayout::CONTROL_ROW_H
                    - PlayerOverlayLayout::COMMAND_H)
                    * 0.5;
            let mut add = |id: &'static str, at: f32| {
                let width = PlayerOverlayLayout::command_button_width(id);
                controls.push(SpatialFocusable::new(
                    id,
                    FocusRect::new(
                        at * scale,
                        y * scale,
                        width * scale,
                        PlayerOverlayLayout::COMMAND_H * scale,
                    ),
                ));
            };
            if self.exchange && self.exchange_blocked.is_none() {
                add(EXCHANGE_ID, x)
            }
            if self.restore {
                // Leave Next and Previous in place. In the wide layout the
                // playback options occupy the right side of this same row.
                let at = if PlayerOverlayLayout::stacked(w) {
                    left + PlayerOverlayLayout::transport_row_width()
                        + PlayerOverlayLayout::CONTROL_ROW_GAP
                } else {
                    x - PlayerOverlayLayout::RESTORE_W
                };
                add(RESTORE_ID, at);
            }
        }
        // Append after the transport so that the first Select always
        // belongs to Play. A suggestion never steals focus on arrival.
        let s = f32::from_bits(self.scale_bits) * 1.28;
        for (i, id) in PAUSE_ACTIONS.iter().enumerate() {
            if self.pause_actions[i].is_some()
                && self.has_internal_video
                && self.overlay_visible
            {
                controls.push(SpatialFocusable::new(
                    *id,
                    FocusRect::new(
                        (39. + 184. * i as f32) * s,
                        150. * s,
                        166. * s,
                        36. * s,
                    ),
                ));
            }
        }
        controls
    }

    fn handle_event(&self, event: RuntimeEvent) -> Option<DomainMessage> {
        let RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) = event
        else {
            return None;
        };

        if modifiers.control() || modifiers.alt() || modifiers.logo() {
            return None;
        }

        let action = spatial_action_for_player_key(key, modifiers)?;
        if repeat && action == SpatialAction::Activate {
            return None;
        }
        Some(DomainMessage::Ui(
            UiShellMessage::TenFoot(ShellInput::Input(action)).into(),
        ))
    }

    /// Where this leads from one of the sources, which are one below the other,
    /// or of the qualities, which are side by side under them.
    fn beside(&self, index: usize, direction: SpatialDirection) -> usize {
        let source = |one: &&TrackChoice| matches!(one, TrackChoice::Source(_));
        let sources = self.choices.iter().take_while(source).count();
        let last = self.choices.len().saturating_sub(1);
        match direction {
            SpatialDirection::Up if index < sources => index.saturating_sub(1),
            SpatialDirection::Up => sources.checked_sub(1).unwrap_or(index),
            SpatialDirection::Down if index + 1 < sources => index + 1,
            SpatialDirection::Down if index < sources => {
                let mut qualities = self.choices.iter().skip(sources);
                let chosen = self.selected.as_ref();
                let chosen = qualities.position(|one| Some(one) == chosen);
                (sources + chosen.unwrap_or_default()).min(last)
            }
            SpatialDirection::Left if index > sources => index - 1,
            SpatialDirection::Right if index >= sources => {
                (index + 1).min(last)
            }
            _ => index,
        }
    }

    fn handle_action(&self, action: SpatialAction) -> DomainMessage {
        if self.has_internal_video
            && let Some(menu) = self.menu
        {
            // Never activate an invisible target. This includes the
            // first control in a party, which ends it for everyone.
            if menu == PlayerMenu::Story
                && !self.overlay_visible
                && !matches!(action, SpatialAction::Back | SpatialAction::Menu)
            {
                return player_message(PlayerMessage::ShowControls);
            }
            let index = menu_focus(menu, &self.choices, self.selected.as_ref());
            return match action {
                SpatialAction::Move(direction) => {
                    let [back, on] = match menu {
                        PlayerMenu::Story
                            if self.choices.iter().any(|choice| {
                                matches!(
                                    choice,
                                    TrackChoice::Story(
                                        StoryAction::Pause
                                            | StoryAction::Captions,
                                        _
                                    )
                                )
                            }) =>
                        {
                            [SpatialDirection::Left, SpatialDirection::Right]
                        }
                        _ => [SpatialDirection::Up, SpatialDirection::Down],
                    };
                    let next = if menu == PlayerMenu::Quality {
                        self.beside(index, direction)
                    } else if direction == back {
                        index.saturating_sub(1)
                    } else if direction == on {
                        (index + 1).min(self.choices.len().saturating_sub(1))
                    } else {
                        index
                    };
                    let mut runtime = overlay_runtime();
                    runtime.menu_index = next;
                    runtime.menu_focus = self.choices.get(next).cloned();
                    player_message(PlayerMessage::ShowControls)
                }
                SpatialAction::Activate => self.choices.get(index).map_or(
                    DomainMessage::NoOp,
                    |choice| {
                        if let TrackChoice::Story(action, _) = choice
                            && self.disabled_story.contains(action)
                        {
                            return DomainMessage::NoOp;
                        }
                        if matches!(
                            choice,
                            TrackChoice::Close(_)
                                | TrackChoice::Story(StoryAction::Back, _)
                                | TrackChoice::Subtitle(_)
                                | TrackChoice::Source(_)
                                | TrackChoice::Quality(_)
                                | TrackChoice::SkipTurn(_)
                                | TrackChoice::ReviewEnd(_)
                                | TrackChoice::CancelEnd(_)
                                | TrackChoice::Finish(_)
                        ) {
                            dismiss_menu_focus(menu);
                        }
                        player_message(choice.message())
                    },
                ),
                SpatialAction::Back | SpatialAction::Menu => {
                    dismiss_menu_focus(menu);
                    if let Some(TrackChoice::CancelEnd(token)) =
                        self.choices.first()
                    {
                        player_message(PlayerMessage::CancelLineupEnd(*token))
                    } else {
                        player_message(TrackChoice::Close(menu).message())
                    }
                }
                SpatialAction::Search if menu == PlayerMenu::Story => {
                    DomainMessage::NoOp
                }
                SpatialAction::Search => {
                    DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into())
                }
            };
        }
        if !self.has_internal_video {
            return match action {
                SpatialAction::Back => {
                    player_message(PlayerMessage::NavigateBack)
                }
                SpatialAction::Search => {
                    DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into())
                }
                _ => DomainMessage::NoOp,
            };
        }

        let focusables = self.focusables();

        match action {
            SpatialAction::Move(SpatialDirection::Left)
                if !self.overlay_visible && self.can_seek =>
            {
                player_message(PlayerMessage::SeekRelativeWithoutControls(
                    SEEK_BACKWARD_COURSE,
                ))
            }
            SpatialAction::Move(SpatialDirection::Right)
                if !self.overlay_visible && self.can_seek =>
            {
                player_message(PlayerMessage::SeekRelativeWithoutControls(
                    SEEK_FORWARD_COURSE,
                ))
            }
            SpatialAction::Move(direction) => {
                move_focus(&focusables, direction);
                player_message(PlayerMessage::ShowControls)
            }
            SpatialAction::Activate => {
                if !self.overlay_visible {
                    return player_message(PlayerMessage::ShowControls);
                }

                let focused = focused_id_for_focusables(&focusables);
                if let Some(index) =
                    PAUSE_ACTIONS.iter().position(|id| *id == focused.as_str())
                    && let Some(action) = &self.pause_actions[index]
                {
                    return player_message(PlayerMessage::Story(
                        action.clone(),
                    ));
                }
                player_message(player_message_for_focus(focused.as_str()))
            }
            SpatialAction::Back => {
                if self.overlay_visible
                    && let Some(StoryAction::OnPause(token, _)) =
                        &self.pause_actions[0]
                    && PAUSE_ACTIONS.contains(
                        &focused_id_for_focusables(&focusables).as_str(),
                    )
                {
                    focus_id(PLAY_ID, &focusables);
                    return player_message(PlayerMessage::Story(
                        StoryAction::OnPause(
                            *token,
                            ferrex_player_playback::story::OnPause::Dismiss,
                        ),
                    ));
                }
                if self.overlay_visible {
                    player_message(PlayerMessage::HideControls)
                } else {
                    player_message(PlayerMessage::NavigateBack)
                }
            }
            SpatialAction::Search => {
                DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into())
            }
            SpatialAction::Menu => {
                focus_id(SUBTITLE_ID, &focusables);
                player_message(PlayerMessage::ToggleSubtitleMenu)
            }
        }
    }
}

/// The shell's admitted controller input and the native keyboard use the same
/// current player projection. Window/repeat admission remains with the shell.
pub fn input(state: &mut State, action: SpatialAction) -> DomainUpdateResult {
    // Where nothing plays, the remote goes between what does and Back.
    let offers = state.domains.player.state.offer().is_some();
    if let ViewState::VideoError { leaves, .. } =
        &mut state.domains.ui.state.view
    {
        match action {
            SpatialAction::Move(way) => {
                *leaves = matches!(
                    way,
                    SpatialDirection::Right | SpatialDirection::Down
                );
            }
            SpatialAction::Activate => {
                let chosen = if offers && !*leaves {
                    PlayerMessage::PlayOffer
                } else {
                    PlayerMessage::NavigateBack
                };
                return DomainUpdateResult::task(iced::Task::done(
                    player_message(chosen),
                ));
            }
            _ => {}
        }
    }
    let snapshot = TenFootPlayerInputSnapshot::from_state(state);
    let mut message = snapshot.handle_action(action);
    // Back closes the notice above the player before it leaves the player.
    let notice = &state.domains.ui.state.tenfoot_shell.notice;
    if action == SpatialAction::Back
        && notice.is_some()
        && matches!(message, DomainMessage::Player(PlayerMessage::NavigateBack))
    {
        message = DomainMessage::Ui(ShellInput::DismissNotice.into());
    }
    // Refresh the existing controls owner when a track menu action closes it.
    // A user can dwell in the modal past the ordinary HUD idle timeout; the
    // restored opener must still be visible. This adds no playback command.
    let reveal = if snapshot.has_internal_video && snapshot.menu.is_some() {
        iced::Task::done(player_message(PlayerMessage::ShowControls))
    } else {
        iced::Task::none()
    };
    DomainUpdateResult::task(iced::Task::batch([
        reveal,
        iced::Task::done(message),
    ]))
}

fn player_message(message: PlayerMessage) -> DomainMessage {
    DomainMessage::Player(message)
}

fn spatial_action_for_player_key(
    key: Key,
    _modifiers: Modifiers,
) -> Option<SpatialAction> {
    let button = match key {
        Key::Named(Named::ArrowUp) => ControllerButton::DPadUp,
        Key::Named(Named::ArrowDown) => ControllerButton::DPadDown,
        Key::Named(Named::ArrowLeft) => ControllerButton::DPadLeft,
        Key::Named(Named::ArrowRight) => ControllerButton::DPadRight,
        Key::Named(Named::Enter) | Key::Named(Named::Space) => {
            ControllerButton::South
        }
        Key::Named(Named::Escape) | Key::Named(Named::Backspace) => {
            ControllerButton::East
        }
        Key::Character(value) if value == "/" => ControllerButton::Select,
        Key::Character(value) if value.eq_ignore_ascii_case("s") => {
            ControllerButton::Select
        }
        Key::Character(value) if value.eq_ignore_ascii_case("b") => {
            ControllerButton::East
        }
        Key::Character(value) if value.eq_ignore_ascii_case("m") => {
            ControllerButton::Start
        }
        _ => return None,
    };

    Some(
        ControllerInputMapper::new()
            .handle_event(ControllerEvent::ButtonPressed(button)),
    )
}

/// Player-view keyboard/controller subscription for 10-foot mode. A film that
/// does not play leaves something to choose as well.
pub fn keyboard_subscription(state: &State) -> Subscription<DomainMessage> {
    if !state.interface_mode.is_tenfoot()
        || state.domains.search.state.presentation.is_open()
        || !matches!(
            state.domains.ui.state.view,
            ViewState::Player | ViewState::VideoError { .. }
        )
    {
        return Subscription::none();
    }

    let snapshot = TenFootPlayerInputSnapshot::from_state(state);
    let boundary = crate::domains::player::cut::can_cross(state);
    event::listen().with((snapshot, boundary)).map(
        |((snapshot, boundary), event)| {
            if boundary
                && matches!(
                    event,
                    RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
                        key: Key::Named(keyboard::key::Named::ArrowLeft),
                        repeat: true,
                        ..
                    })
                )
            {
                return DomainMessage::NoOp;
            }
            snapshot.handle_event(event).unwrap_or(DomainMessage::NoOp)
        },
    )
}

/// Build the 10-foot player view while preserving the existing video widget.
pub fn view_player(
    state: &State,
    native_host_window: Option<iced::window::Id>,
) -> Element<'_, PlayerMessage, Theme> {
    let player = &state.domains.player.state;

    if let Some(video) = player.playback_widget(native_host_window) {
        let video_surface: Element<
            '_,
            PlayerMessage,
            Theme,
            iced_wgpu::Renderer,
        > = mouse_area(video)
            .on_press(PlayerMessage::VideoClicked)
            .into();

        let mut layers: Vec<
            Element<'_, PlayerMessage, Theme, iced_wgpu::Renderer>,
        > = vec![video_surface];

        if player.story.open {
            let menu = PlayerMenu::Story;
            let visible = overlay_controls_visible(player);
            if player.story.replay.is_none() {
                layers.push(track_menu(state, menu));
            } else if visible {
                let choices = track_choices(player, menu);
                let index = menu_focus(menu, &choices, None);
                let scale = state.domains.ui.state.size_provider.scale;
                layers.push(player.story_strip(1.4 * scale, Some(index)));
            }
            return playback_mouse_area(
                iced::widget::Stack::with_children(layers),
                visible,
            );
        }
        if let Some(status) = playback_surface_status(player) {
            layers.push(playback_status_overlay(status));
        }
        let controls_visible = overlay_controls_visible(player);
        if controls_visible {
            layers.push(overlay(state));
        } else if let Some(note) = player.new_film_note() {
            let scale = state.domains.ui.state.size_provider.scale;
            let padding = PlayerOverlayLayout::top_bar_padding();
            layers.push(
                container(film_note(note, 22.0 * scale))
                    .width(Length::Fill)
                    .padding(scale_padding(padding, scale))
                    .style(container_film_note)
                    .into(),
            );
        }
        if active_menu(player).is_none()
            && player.track_notification.is_none()
            && player.story.pause.visible(controls_visible)
        {
            let focus = (controls_visible
                && !crate::domains::player::cut::controls_focused(state))
            .then(|| {
                let focused = focused_id_for_focusables(
                    &TenFootPlayerInputSnapshot::from_state(state).focusables(),
                );
                PAUSE_ACTIONS.iter().position(|id| *id == focused.as_str())
            })
            .flatten();
            if let Some(card) = player.pause_card(
                player_viewport_size(state),
                state.domains.ui.state.size_provider.scale,
                true,
                focus,
            ) {
                layers.push(card);
            }
        }
        match active_menu(player) {
            Some(PlayerMenu::Quality) => layers.push(quality_menu(state)),
            Some(menu) => layers.push(track_menu(state, menu)),
            None => {}
        }

        if let Some(notification) = &player.track_notification {
            layers.push(notification_overlay(&notification.message));
        }

        let interactive = playback_mouse_area(
            iced::widget::Stack::with_children(layers),
            controls_visible,
        );

        return container(interactive)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(player_container_style)
            .into();
    }

    if player.is_loading_video
        || crate::domains::player::view::starts_soon(state)
    {
        return loading_player_view();
    }

    no_video_view()
}

/// 10-foot loading surface for the pre-player `ViewState::LoadingVideo` route.
pub fn view_loading_status(
    url: &str,
) -> Element<'static, PlayerMessage, Theme> {
    let target = if url.is_empty() {
        "Resolving playback stream".to_string()
    } else {
        "Preparing playback stream".to_string()
    };

    centered_status_view("Loading video…", target)
}

fn scale_padding(padding: Padding, scale: f32) -> Padding {
    Padding {
        top: padding.top * scale,
        right: padding.right * scale,
        bottom: padding.bottom * scale,
        left: padding.left * scale,
    }
}

/// The episode actions sit above the real transport, including its
/// second row at compact sizes and the viewer's UI scale.
pub(crate) fn transport_height(width: f32, scale: f32) -> f32 {
    PlayerOverlayLayout::panel_height(width / scale) * scale
}

/// Keep all existing upward paths (the lower command row, Story on pause)
/// reachable. Only leave them for the episode actions at the top edge.
pub(crate) fn up_has_destination(state: &State) -> bool {
    let nodes = TenFootPlayerInputSnapshot::from_state(state).focusables();
    let mut focus = spatial_state_from_runtime(&overlay_runtime(), &nodes);
    let current = focus.focused().cloned();
    focus.move_focus(SpatialDirection::Up) != current.as_ref()
}

fn overlay(
    state: &State,
) -> Element<'_, PlayerMessage, Theme, iced_wgpu::Renderer> {
    let player = &state.domains.player.state;
    let viewport = player_viewport_size(state);
    let scale = state.domains.ui.state.size_provider.scale;
    let width = viewport.width / scale;
    let height = viewport.height / scale;
    let stacked = PlayerOverlayLayout::stacked(width);
    let controls = TenFootPlayerInputSnapshot::from_state(state);
    let focused_id = if crate::domains::player::cut::controls_focused(state) {
        String::new()
    } else {
        focused_id_for_focusables(&controls.focusables())
            .as_str()
            .to_owned()
    };
    let (title, following) = broadcast::titles(state).unwrap_or_else(|| {
        (
            player.display_title().unwrap_or("Now playing").to_owned(),
            None,
        )
    });

    let status = crate::remote::party::transport(state)
        .hint()
        .unwrap_or_else(|| player_status_label(player));
    let (position, duration) = broadcast::window_time(state).unwrap_or((
        player.last_valid_position,
        player.source_duration.unwrap_or(player.last_valid_duration),
    ));
    let remaining = (duration - position).max(0.0);
    let ratio = progress_ratio(position, duration);
    let elapsed_time = crate::domains::player::view::format_time(position);
    let remaining_time = if duration > 0.0 {
        format!("-{}", crate::domains::player::view::format_time(remaining))
    } else {
        "--:--".to_string()
    };

    let (elapsed_time, remaining_time) = broadcast::clocks(state)
        .unwrap_or_else(|| {
            if broadcast::active(state) {
                (
                    elapsed_time,
                    crate::domains::player::view::format_time(duration),
                )
            } else {
                (elapsed_time, remaining_time)
            }
        });
    let top_bar = container(
        row![
            column![
                text(if broadcast::active(state) {
                    broadcast::label(state)
                } else {
                    status.into()
                })
                .size(if broadcast::active(state) {
                    18. * scale
                } else {
                    14. * scale
                })
                .color(accent()),
                container(text(title).size(28.0 * scale).color(Color::WHITE))
                    .max_height(68.0 * scale)
                    .clip(true),
            ]
            .push(following.map(|next| {
                container(text(next).size(18. * scale).color(Color::WHITE))
                    .max_height(26. * scale)
                    .clip(true)
            }))
            .push(player.film_note().map(|note| film_note(note, 18.0 * scale)))
            .spacing(2.0 * scale),
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(scale_padding(PlayerOverlayLayout::top_bar_padding(), scale))
    .style(top_gradient_style);

    let progress_layout = PlayerOverlayLayout::progress_rect(width, height);
    let bar = progress_bar(ratio, scale);
    let seek = container(if broadcast::active(state) {
        broadcast::seek_bar(
            state,
            scale,
            PlayerMessage::Seek,
            PlayerMessage::SeekRelease,
        )
    } else if controls.can_seek {
        mouse_area(bar)
            .on_press(PlayerMessage::SeekBarPressed)
            .into()
    } else {
        bar
    })
    .width(Length::Fixed(progress_layout.width * scale));

    let step = |icon: Icon, channel: &'static str, enabled: bool| {
        if broadcast::active(state) {
            text(if enabled { channel } else { "" }).size(18.0 * scale)
        } else {
            text(icon.unicode()).font(lucide_font()).size(27.0 * scale)
        }
    };
    let transport = row![
        transport_button(
            PREVIOUS_ID,
            step(Icon::SkipBack, "CH−", controls.can_previous),
            PlayerMessage::PreviousEpisode,
            &focused_id,
            false,
            scale,
            controls.can_previous,
        ),
        transport_button(
            REWIND_ID,
            text(Icon::Rewind.unicode())
                .font(lucide_font())
                .size(27.0 * scale),
            PlayerMessage::SeekRelative(SEEK_BACKWARD_COURSE),
            &focused_id,
            false,
            scale,
            controls.can_seek,
        ),
        transport_button(
            PLAY_ID,
            text(
                (if player.is_playing() {
                    Icon::Pause
                } else {
                    Icon::Play
                })
                .unicode()
            )
            .font(lucide_font())
            .size(34.0 * scale),
            PlayerMessage::PlayPause,
            &focused_id,
            true,
            scale,
            controls.can_play,
        ),
        transport_button(
            FORWARD_ID,
            text(Icon::FastForward.unicode())
                .font(lucide_font())
                .size(27.0 * scale),
            PlayerMessage::SeekRelative(SEEK_FORWARD_COURSE),
            &focused_id,
            false,
            scale,
            controls.can_seek,
        ),
        transport_button(
            NEXT_ID,
            step(Icon::SkipForward, "CH+", controls.can_next),
            PlayerMessage::NextEpisode,
            &focused_id,
            false,
            scale,
            controls.can_next,
        ),
    ]
    .spacing(PlayerOverlayLayout::TRANSPORT_GAP * scale)
    .align_y(Alignment::Center);

    let subtitle_label = if player.subtitles_enabled {
        "CC on"
    } else {
        "CC"
    };

    let command_row =
        iced::widget::Row::with_children(controls.commands.ids().map(|id| {
            match id {
            STORY_ID if player.story.available => command_button(
                id,
                "Story",
                PlayerMessage::Story(StoryAction::Open),
                &focused_id,
                scale,
            ),
            STORY_ID => Space::new()
                .width(PlayerOverlayLayout::STORY_W * scale)
                .into(),
            SUBTITLE_ID => command_button(
                id,
                subtitle_label,
                PlayerMessage::ToggleSubtitleMenu,
                &focused_id,
                scale,
            ),
            AUDIO_ID => command_button(
                id,
                "Audio",
                PlayerMessage::ToggleSettings,
                &focused_id,
                scale,
            ),
            QUALITY_ID => command_icon(
                id,
                Icon::Gauge,
                player
                    .film_choice()
                    .map(|_| PlayerMessage::ToggleQualityScale),
                &focused_id,
                scale,
            ),
            DETAILS_ID => command_icon(
                id,
                Icon::Info,
                player
                    .has_film_details()
                    .then_some(PlayerMessage::ToggleFilmDetails),
                &focused_id,
                scale,
            ),
            BROADCAST_ID => {
                let caption = broadcast::quick_action(state)
                    .map_or("Record now", |quick| quick.caption());
                command_button(
                    id,
                    caption,
                    PlayerMessage::ToggleQueue,
                    &focused_id,
                    scale,
                )
            }
            QUEUE_ID if channel_lineup(player) => {
                crate::domains::ui::views::components::primitives::hint_tooltip(
                    command_icon(
                        id,
                        Icon::ListVideo,
                        Some(PlayerMessage::ToggleQueue),
                        &focused_id,
                        scale,
                    ),
                    "Channel lineup",
                    iced::widget::tooltip::Position::Top,
                    scale,
                )
                .into()
            }
            QUEUE_ID => command_button(
                id,
                "Up next",
                PlayerMessage::ToggleQueue,
                &focused_id,
                scale,
            ),
            LIVE_EDGE_ID => command_button(
                id,
                "Jump to live",
                PlayerMessage::OpenOutputPicker,
                &focused_id,
                scale,
            ),
            OUTPUTS_ID => command_button(
                id,
                "Devices",
                PlayerMessage::OpenOutputPicker,
                &focused_id,
                scale,
            ),
            FULLSCREEN_ID => command_button(
                id,
                if state.windows.native_display_fit() {
                    "Fit"
                } else if player.is_fullscreen {
                    "Window"
                } else {
                    "Full"
                },
                PlayerMessage::ToggleFullscreen,
                &focused_id,
                scale,
            ),
            EXIT_ID => command_button(
                id,
                "Exit",
                PlayerMessage::NavigateBack,
                &focused_id,
                scale,
            ),
            _ => unreachable!("all command IDs come from COMMAND_IDS"),
        }
        }))
        .spacing(PlayerOverlayLayout::COMMAND_GAP * scale)
        .align_y(Alignment::Center);

    let progress = row![
        container(text(elapsed_time).size(24.0 * scale).color(Color::WHITE))
            .width(PlayerOverlayLayout::TIME_LABEL_W * scale)
            .align_x(iced::alignment::Horizontal::Right),
        seek,
        container(text(remaining_time).size(24.0 * scale).color(Color::WHITE))
            .width(PlayerOverlayLayout::TIME_LABEL_W * scale)
            .align_x(iced::alignment::Horizontal::Left),
    ]
    .spacing(PlayerOverlayLayout::PROGRESS_ROW_GAP * scale)
    .align_y(Alignment::Center)
    .height(PlayerOverlayLayout::PROGRESS_ROW_H * scale);
    let exchange: Element<'_, PlayerMessage> = if controls.exchange {
        let reason = controls.exchange_blocked;
        let label = text("Replay · CC")
            .size(18. * scale)
            .line_height(1.)
            .width(Length::Fill)
            .height(Length::Fill)
            .center();
        let label = if reason.is_some() {
            label.color(off())
        } else {
            label
        };
        let item = command_control(
            EXCHANGE_ID,
            label.into(),
            reason
                .is_none()
                .then(|| PlayerMessage::Story(StoryAction::Exchange)),
            &focused_id,
            scale,
        );
        if let Some(why) = reason {
            // At couch scale the seek bar runs directly behind this text.
            // Give it the same opaque surface as the desktop transport.
            iced::widget::tooltip(
                iced::widget::opaque(item),
                container(text(why).size(17. * scale)).max_width(346. * scale),
                iced::widget::tooltip::Position::Top,
            )
            .style(ferrex_player_playback::theme::container_tip)
            .gap(4. * scale)
            .padding(10. * scale)
            .into()
        } else {
            item
        }
    } else {
        Space::new().into()
    };
    let restore: Element<'_, PlayerMessage> = if controls.restore
        && let Some(label) = &player.story.restore
    {
        command_button(
            RESTORE_ID,
            label.clone(),
            PlayerMessage::Story(StoryAction::Restore),
            &focused_id,
            scale,
        )
    } else {
        Space::new().width(0.).into()
    };
    let controls: Element<'_, PlayerMessage> = if stacked {
        column![
            row![
                container(exchange)
                    .width(Length::Fill)
                    .align_x(Alignment::End),
                transport,
                container(restore)
                    .width(Length::Fill)
                    .align_x(Alignment::Start)
            ]
            .align_y(Alignment::Center)
            .spacing(PlayerOverlayLayout::CONTROL_ROW_GAP * scale)
            .height(PlayerOverlayLayout::CONTROL_ROW_H * scale),
            container(command_row)
                .center_x(Length::Fill)
                .height(PlayerOverlayLayout::COMMAND_H * scale),
        ]
        .spacing(PlayerOverlayLayout::STACKED_GAP * scale)
        .into()
    } else {
        row![
            container(
                row![
                    container(
                        column![
                            text(action_label(state, &focused_id))
                                .size(22.0 * scale)
                                .color(accent()),
                            text("Back hides · OK selects")
                                .size(15.0 * scale)
                                .color(word::soft()),
                        ]
                        .spacing(2.0 * scale)
                    )
                    .width(Length::Fill),
                    restore,
                    exchange
                ]
                .align_y(Alignment::Center)
            )
            .width(Length::Fill),
            container(transport).width(Length::Shrink),
            container(command_row)
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Right),
        ]
        .spacing(PlayerOverlayLayout::CONTROL_ROW_GAP * scale)
        .align_y(Alignment::Center)
        .height(PlayerOverlayLayout::CONTROL_ROW_H * scale)
        .into()
    };
    let bottom_panel = container(
        column![progress, controls]
            .spacing(PlayerOverlayLayout::PANEL_COLUMN_GAP * scale),
    )
    .width(Length::Fill)
    .height(PlayerOverlayLayout::panel_height(width) * scale)
    .padding(scale_padding(PlayerOverlayLayout::panel_padding(), scale))
    .style(panel_style);

    container(column![
        top_bar,
        Space::new().height(Length::Fill),
        bottom_panel
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The sources and the qualities over the time bar. The controls below stay in
/// sight, and so does the title.
fn quality_menu(state: &State) -> Element<'_, PlayerMessage> {
    let player = &state.domains.player.state;
    let snapshot = TenFootPlayerInputSnapshot::from_state(state);
    let choices = &snapshot.choices;
    let index =
        menu_focus(PlayerMenu::Quality, choices, snapshot.selected.as_ref());
    let (source, quality) = match choices.get(index) {
        Some(TrackChoice::Source(file)) => (Some(file.as_str()), None),
        Some(TrackChoice::Quality(quality)) => (None, Some(*quality)),
        _ => (None, None),
    };
    let viewport = player_viewport_size(state);
    let scale = state.domains.ui.state.size_provider.scale;
    let edge = PlayerOverlayLayout::PANEL_PAD_LEFT * scale;
    let width = viewport.width - 2.0 * edge;
    let below = PlayerOverlayLayout::panel_height(viewport.width / scale);
    let large = 1.5 * scale;
    let film = player.quality_scale();
    let film = film
        .map(|film| quality_scale(&film, true, quality, width, large))
        .map(|line| (line, SCALE_HEIGHT * large));
    let mut panel = column![];
    let sources = player.sources();
    if !sources.is_empty() {
        let taken = (below + 120.0) * scale
            + SOURCE_HEADING * large
            + film.as_ref().map_or(0.0, |(_, height)| *height);
        let room = (viewport.height - taken) / (SOURCE_HEIGHT * large);
        let count = room.floor().max(1.0) as usize;
        // While the focus is elsewhere, the one that plays is in sight.
        let seen = source
            .map(|_| index)
            .or_else(|| sources.iter().position(|one| one.plays));
        let start =
            super::home::bounded_window_start(0, seen, sources.len(), count);
        let end = (start + count).min(sources.len());
        let heading = match (count, sources.len()) {
            (count, all) if count >= all => "Source".to_owned(),
            (1, all) => format!("Source · {end} of {all}"),
            (_, all) => format!("Source · {}–{end} of {all}", start + 1),
        };
        let list = source_list(&sources[start..end], true, source, large);
        let list = container(list).width(width.min(SOURCE_WIDTH * large));
        panel = panel.push(source_heading(heading, large)).push(list);
    }
    let panel = panel.push(film.map(|(line, _)| line));
    container(
        container(panel)
            .width(Length::Fill)
            .padding(Padding::from([8.0 * scale, edge]))
            .style(panel_style),
    )
    .height(Length::Fill)
    .align_y(iced::alignment::Vertical::Bottom)
    .padding(Padding::ZERO.bottom(below * scale))
    .into()
}

fn track_menu(state: &State, menu: PlayerMenu) -> Element<'_, PlayerMessage> {
    let player = &state.domains.player.state;
    let snapshot = TenFootPlayerInputSnapshot::from_state(state);
    let index = menu_focus(menu, &snapshot.choices, snapshot.selected.as_ref());
    let viewport = player_viewport_size(state);
    let scale = state.domains.ui.state.size_provider.scale;
    let header = if menu == PlayerMenu::Story {
        224.0
    } else {
        180.0
    };
    let count = ((viewport.height - header * scale).max(68.0 * scale)
        / (68.0 * scale))
        .floor()
        .max(1.0) as usize;
    let start = super::home::bounded_window_start(
        0,
        Some(index),
        snapshot.choices.len(),
        count,
    );
    let end = (start + count).min(snapshot.choices.len());
    let width = (viewport.width * 0.48)
        .clamp(320.0 * scale, 900.0 * scale)
        .min((viewport.width - 48.0 * scale).max(1.0));
    let finishing =
        menu == PlayerMenu::Queue && player.reviewing_lineup_end().is_some();
    let counter = if finishing {
        "Skipping ends this lineup without marking the title as watched."
            .to_owned()
    } else if menu == PlayerMenu::Queue && channel_lineup(player) {
        let total = player
            .queue
            .as_ref()
            .map_or(0, |queue| queue.facts.total_entries);
        if total == 1 {
            "1 title".to_owned()
        } else {
            format!("{total} titles")
        }
    } else {
        format!("{}–{} of {}", start + 1, end, snapshot.choices.len())
    };
    let title = match menu {
        PlayerMenu::Subtitles => text("Subtitles"),
        PlayerMenu::Audio => text("Audio tracks"),
        PlayerMenu::Quality => text("Quality"),
        PlayerMenu::Details => text("About this playback"),
        PlayerMenu::Story if player.story.exchange => {
            text("Replay exchange · CC")
        }
        PlayerMenu::Story => player
            .story
            .movie_question()
            .map_or_else(|| text("Story"), text),
        PlayerMenu::Queue if finishing => text("Skip the last title?"),
        PlayerMenu::Queue if channel_lineup(player) => text(
            player
                .queue
                .as_ref()
                .map_or("Channel lineup", |queue| queue.facts.title.as_str()),
        ),
        PlayerMenu::Queue => text("Play queue"),
    };
    let mut body = column![title.size(30.0 * scale)].spacing(8.0 * scale);
    body = if menu == PlayerMenu::Details {
        body.push(film_details(player.film_details(), 1.6 * scale))
    } else if menu == PlayerMenu::Story {
        let edits = &player.story.edits;
        let reason =
            snapshot.choices.get(index).and_then(|choice| match choice {
                TrackChoice::Story(action, _) => {
                    player.story.couch_disabled_reason(action)
                }
                _ => None,
            });
        let description = player
            .story
            .status
            .or(reason)
            .unwrap_or_else(|| player.story.couch_description());
        let color = if player.story.status.is_some() || reason.is_some() {
            accent()
        } else {
            quiet()
        };
        let mut body =
            body.push(text(description).color(color).size(19.0 * scale));
        // Keep a failed request visible even when focus is on a disabled
        // action. A remote user also needs the equivalent of its tooltip.
        if !player.story.busy
            && let Some(why) = reason
            && why != description
        {
            body = body.push(text(why).size(17.0 * scale).color(Color::WHITE));
        }
        if let Some(pair) = edits.adjustments.get(edits.review_index) {
            body.push(text(pair.as_str()).size(19.0 * scale))
        } else {
            body
        }
    } else {
        body.push(text(counter).size(18.0 * scale).color(quiet()))
    };
    if menu == PlayerMenu::Audio && player.available_audio_tracks.is_empty() {
        body = body
            .push(text("No audio tracks are available.").size(22.0 * scale));
    }
    for (position, choice) in
        snapshot.choices.iter().enumerate().take(end).skip(start)
    {
        let title = match choice {
            TrackChoice::Story(action, title) => player.story.label(action,title),
            TrackChoice::Subtitle(None) => "Off".to_owned(),
            TrackChoice::Subtitle(Some(id)) => player.available_subtitle_tracks.iter().find(|track| track.id == *id).map_or_else(|| id.to_string(), ferrex_player_playback::track_selection::format_subtitle_track),
            TrackChoice::Audio(id) => player.available_audio_tracks.iter().find(|track| track.id == *id).map_or_else(|| id.to_string(), ferrex_player_playback::track_selection::format_audio_track),
            TrackChoice::Source(file) => file.clone(),
            TrackChoice::Quality(quality) => format!("{quality:?}"),
            TrackChoice::SkipTurn(_) => "Next turn · Save the rest for later".into(),
            TrackChoice::ReviewEnd(_) | TrackChoice::Finish(_) => "Skip last title".into(),
            TrackChoice::CancelEnd(_) => "Cancel".into(),
            TrackChoice::Queue(key, _) => player.queue.as_ref().and_then(|queue|{
                let (index, row)=queue.entries.iter().enumerate().find(|(_,row)| row.item.key == *key)?;
                let channel=channel_lineup(player);
                let status=if channel{ferrex_player_playback::controls::lineup_status(row,queue.facts.channel_next_turn || matches!(&player.identified_playback,Some(ferrex_player_playback::channel_mode::IdentifiedPlaybackBinding::PersonalChannel(_))))}
                    else{&row.status_label};
                let mut parts=Vec::new();
                if channel{parts.push(format!("{:02}",queue.offset.saturating_add(index as u32).saturating_add(1)));}
                if !row.item.subtitle.trim().is_empty(){parts.push(row.item.subtitle.clone());}
                parts.push(row.item.title.clone());
                parts.push(status.to_owned());
                if row.is_current && let Some(progress)=row.progress_bp{
                    parts.push(format!("{}%",progress/100));
                }
                Some(parts.join(" · "))
            }).unwrap_or_default(),
            TrackChoice::QueuePage(offset) => if *offset < player.queue_offset { "Earlier".into() } else { "Later".into() },
            TrackChoice::Close(_) => "Back".to_owned(),
        };
        let actionable = match choice {
            TrackChoice::Story(action, _) => {
                player.story.disabled_reason(action).is_none()
            }
            TrackChoice::Queue(key, _) => player
                .queue
                .as_ref()
                .and_then(|queue| {
                    queue.entries.iter().find(|row| row.item.key == *key)
                })
                .is_some_and(|row| !row.locked),
            _ => true,
        };
        let focused = position == index;
        let selected = snapshot.selected.as_ref() == Some(choice);
        let label = match choice {
            TrackChoice::Story(action, _) => {
                ferrex_player_playback::controls::story_choice(
                    action,
                    title,
                    24.0 * scale,
                    true,
                    false,
                )
            }
            _ => text(title)
                .size(24.0 * scale)
                .wrapping(iced::widget::text::Wrapping::None)
                .into(),
        };
        body = body.push(
            button(
                container(label)
                    .width(Length::Fill)
                    .center_y(Length::Fill)
                    .clip(true),
            )
            .on_press_maybe(actionable.then(|| choice.message()))
            .padding([10.0 * scale, 16.0 * scale])
            .width(Length::Fill)
            .height(60.0 * scale)
            .style(move |_, _| button::Style {
                text_color: if actionable { Color::WHITE } else { off() },
                background: Some(
                    if selected {
                        tone::selected()
                    } else {
                        tone::panel()
                    }
                    .into(),
                ),
                border: Border {
                    color: if focused {
                        accent()
                    } else {
                        Color::TRANSPARENT
                    },
                    width: if focused { 3.0 * scale } else { 0.0 },
                    ..Default::default()
                },
                ..Default::default()
            }),
        );
    }
    let menu = container(body)
        .padding(24.0 * scale)
        .width(width)
        .style(|_| tone::canvas().into());
    // The modal consumes backdrop presses; its children keep the canonical
    // selection messages. Pointer input cannot activate transport underneath.
    mouse_area(
        container(menu)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(|_| container::Style {
                background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.65).into()),
                ..Default::default()
            }),
    )
    .on_press(PlayerMessage::ShowControls)
    .into()
}

fn player_status_label(player: &PlayerDomainState) -> &'static str {
    if player.channel_suspended
        && matches!(
            player.playback_context,
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(_)
        )
    {
        return "CHANNEL PAUSED";
    }
    if player.dragging {
        return "SCRUBBING";
    }

    match player.playback_snapshot().map(|snapshot| snapshot.state) {
        Some(PlaybackState::Loading) => "LOADING",
        Some(PlaybackState::Buffering) => "BUFFERING",
        Some(PlaybackState::Seeking) => "SEEKING",
        Some(PlaybackState::Playing) => "PLAYING",
        Some(PlaybackState::Paused) => "PAUSED",
        Some(PlaybackState::Stopping) => "STOPPING",
        Some(PlaybackState::Failed) => "ERROR",
        Some(PlaybackState::Ended | PlaybackState::Terminated) => "ENDED",
        Some(PlaybackState::Idle) => "READY",
        None if player.seeking => "SEEKING",
        None => "PAUSED",
    }
}

fn action_label(state: &State, focused_id: &str) -> String {
    if broadcast::active(state) {
        match focused_id {
            PREVIOUS_ID => return "Previous channel".into(),
            NEXT_ID => return "Next channel".into(),
            BROADCAST_ID => {
                return broadcast::quick_action(state)
                    .map_or("Record now", |quick| quick.description())
                    .into();
            }
            LIVE_EDGE_ID => return "Jump to live".into(),
            _ => {}
        }
    }
    if let Some(label) = crate::domains::player::cut::controls_label(state) {
        return label.into();
    }
    if matches!(
        crate::remote::party::transport(state),
        ferrex_player_playback::controls::Transport::Shared { .. }
    ) {
        match focused_id {
            PREVIOUS_ID => return "Previous title".into(),
            NEXT_ID => return "Next title".into(),
            _ => {}
        }
    }
    if let Some(queue) = &state.domains.player.state.queue {
        match focused_id {
            NEXT_ID => return queue.next_label.clone(),
            PREVIOUS_ID => return queue.previous_label.clone(),
            QUEUE_ID if channel_lineup(&state.domains.player.state) => {
                return "Channel lineup".into();
            }
            QUEUE_ID => return queue.up_next_label.clone(),
            _ => {}
        }
    }
    if focused_id == QUALITY_ID
        && let Some(choice) = state.domains.player.state.film_choice()
    {
        return format!("Choose the {}", choice.to_lowercase());
    }
    match focused_id {
        PLAY_ID => "Play / pause",
        REWIND_ID => "Seek back 15 seconds",
        FORWARD_ID => "Seek forward 30 seconds",
        PREVIOUS_ID => "Previous episode",
        QUEUE_ID => "Up next",
        OUTPUTS_ID => "Playback devices",
        NEXT_ID => "Next episode",
        SUBTITLE_ID => "Choose subtitles",
        AUDIO_ID => "Choose audio track",
        DETAILS_ID => "About this playback",
        STORY_ID => "Story replay",
        EXCHANGE_ID => "Replay exchange with captions",
        RESTORE_ID => "Restore saved position",
        id if PAUSE_ACTIONS.contains(&id) => {
            "Story suggestion  ·  Back to dismiss"
        }
        FULLSCREEN_ID if state.windows.native_display_fit() => "Fit screen",
        FULLSCREEN_ID => "Toggle fullscreen",
        EXIT_ID => "Exit player",
        _ => "Player controls",
    }
    .to_owned()
}

fn progress_bar(
    ratio: f64,
    scale: f32,
) -> Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer> {
    let (played, remaining) = progress_portions(ratio);

    container(row![
        container(Space::new().height(Length::Fixed(
            PlayerOverlayLayout::PROGRESS_VISUAL_H * scale,
        )))
        .width(Length::FillPortion(played))
        .style(progress_style),
        container(Space::new().height(Length::Fixed(
            PlayerOverlayLayout::PROGRESS_VISUAL_H * scale,
        )))
        .width(Length::FillPortion(remaining))
        .style(progress_track_style),
    ])
    .width(Length::Fill)
    .height(Length::Fixed(PlayerOverlayLayout::PROGRESS_H * scale))
    .center_y(Length::Fill)
    .into()
}

fn progress_ratio(position: f64, duration: f64) -> f64 {
    if duration <= 0.0 {
        0.0
    } else {
        (position / duration).clamp(0.0, 1.0)
    }
}

fn progress_portions(ratio: f64) -> (u16, u16) {
    let played = (progress_ratio(ratio, 1.0) * 1000.0).round() as u16;
    (played.max(1), 1000u16.saturating_sub(played).max(1))
}

fn transport_button(
    id: &'static str,
    glyph: iced::widget::Text<'static>,
    message: PlayerMessage,
    focused_id: &str,
    prominent: bool,
    scale: f32,
    enabled: bool,
) -> Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer> {
    let focused = focused_id == id;
    let (width, height) = PlayerOverlayLayout::transport_button_size(id);

    let glyph = glyph
        .line_height(1.0)
        .width(Length::Fill)
        .height(Length::Fill)
        .center();

    button(glyph)
        .on_press_maybe(enabled.then_some(message))
        .width(Length::Fixed(width * scale))
        .height(Length::Fixed(height * scale))
        .padding(0)
        // The status cannot tell what can be pressed: a button that was just
        // built counts as disabled.
        .style(move |theme, status| match (enabled, prominent) {
            (true, _) => {
                overlay_button_style(theme, status, focused, prominent)
            }
            (false, true) => button_raised(theme, status),
            (false, false) => button_transparent(theme, status),
        })
        .into()
}

fn command_button(
    id: &'static str,
    label: impl Into<String>,
    message: PlayerMessage,
    focused_id: &str,
    scale: f32,
) -> Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer> {
    let label = text(label.into())
        .size(18.0 * scale)
        .line_height(1.0)
        .width(Length::Fill)
        .height(Length::Fill)
        .center();

    command_control(id, label.into(), Some(message), focused_id, scale)
}

fn command_icon(
    id: &'static str,
    icon: Icon,
    message: Option<PlayerMessage>,
    focused_id: &str,
    scale: f32,
) -> Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer> {
    let icon = text(icon.unicode())
        .font(lucide_font())
        .size(27.0 * scale)
        .line_height(1.0)
        .width(Length::Fill)
        .height(Length::Fill)
        .center();
    command_control(id, icon.into(), message, focused_id, scale)
}

fn channel_lineup(player: &PlayerDomainState) -> bool {
    player.queue.as_ref().is_some_and(|queue| {
        queue.facts.source == ferrex_presentation::queue::QueueSource::Channel
    })
}

fn command_control(
    id: &'static str,
    content: Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer>,
    message: Option<PlayerMessage>,
    focused_id: &str,
    scale: f32,
) -> Element<'static, PlayerMessage, Theme, iced_wgpu::Renderer> {
    let focused = focused_id == id;
    let width = PlayerOverlayLayout::command_button_width(id);
    button(content)
        .on_press_maybe(message)
        .width(Length::Fixed(width * scale))
        .height(Length::Fixed(PlayerOverlayLayout::COMMAND_H * scale))
        .padding(0)
        .style(move |theme, status| {
            overlay_button_style(theme, status, focused, false)
        })
        .into()
}

fn notification_overlay<'a>(
    message: &'a str,
) -> Element<'a, PlayerMessage, Theme, iced_wgpu::Renderer> {
    container(
        container(text(message).size(28).color(Color::WHITE))
            .padding([18, 28])
            .style(notification_style),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 160.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    })
    .align_x(iced::alignment::Horizontal::Center)
    .into()
}

fn loading_player_view() -> Element<'static, PlayerMessage, Theme> {
    centered_status_view("Loading video…", "")
}

fn no_video_view() -> Element<'static, PlayerMessage, Theme> {
    centered_status_view("No video loaded", "")
}

fn centered_status_view(
    title: impl Into<String>,
    subtitle: impl Into<String>,
) -> Element<'static, PlayerMessage, Theme> {
    let subtitle = subtitle.into();
    let mut content = column![text(title.into()).size(44).color(Color::WHITE)]
        .align_x(Alignment::Center);
    if !subtitle.is_empty() {
        content = content
            .push(text(subtitle).size(26).color(word::soft()))
            .spacing(16);
    }
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(player_container_style)
        .into()
}

fn overlay_controls_visible(player: &PlayerDomainState) -> bool {
    if !player.has_internal_session() {
        return false;
    }

    if player.story.replay.is_some() {
        return player.story.replay_controls_visible();
    }
    if active_menu(player).is_some() {
        return true;
    }
    let mut runtime = overlay_runtime();
    runtime.menu = None;
    runtime.menu_focus = None;
    player.controls
}

fn play_focus_id() -> SpatialFocusId {
    SpatialFocusId::from(PLAY_ID)
}

fn focusables_for_viewport(
    viewport_width: f32,
    viewport_height: f32,
    visible: bool,
    commands: Commands,
) -> Vec<SpatialFocusable> {
    let mut builder: SpatialFocusBuilder = SpatialFocusBuilder::new();
    for id in [PLAY_ID, PREVIOUS_ID, REWIND_ID, FORWARD_ID, NEXT_ID] {
        let button = PlayerOverlayLayout::transport_button_rect(
            viewport_width,
            viewport_height,
            id,
        );
        builder.push_layout_if(
            id,
            PlayerOverlayLayout::focus_layout(button),
            visible,
            true,
        );
    }
    for id in commands.ids() {
        let button = PlayerOverlayLayout::command_button_rect(
            viewport_width,
            viewport_height,
            id,
            commands,
        );
        builder.push_layout_if(
            id,
            PlayerOverlayLayout::focus_layout(button),
            visible,
            true,
        );
    }
    builder.build()
}

fn scaled_focusables_for_viewport(
    width: f32,
    height: f32,
    scale: f32,
    visible: bool,
    commands: Commands,
) -> Vec<SpatialFocusable> {
    let mut controls = focusables_for_viewport(
        width / scale,
        height / scale,
        visible,
        commands,
    );
    for control in &mut controls {
        control.rect.x *= scale;
        control.rect.y *= scale;
        control.rect.width *= scale;
        control.rect.height *= scale;
    }
    controls
}

fn focused_id_for_focusables(
    focusables: &[SpatialFocusable],
) -> SpatialFocusId {
    let mut runtime = overlay_runtime();
    resolve_runtime_focus(&mut runtime, focusables)
}

fn focus_id(
    id: &'static str,
    focusables: &[SpatialFocusable],
) -> SpatialFocusId {
    let mut runtime = overlay_runtime();
    let mut focus_state = spatial_state_from_runtime(&runtime, focusables);
    let target = SpatialFocusId::from(id);
    if focus_state.focus(target.clone()) {
        runtime.focused = Some(target.clone());
        target
    } else {
        resolve_runtime_focus(&mut runtime, focusables)
    }
}

fn move_focus(
    focusables: &[SpatialFocusable],
    direction: SpatialDirection,
) -> SpatialFocusId {
    let mut runtime = overlay_runtime();
    let mut focus_state = spatial_state_from_runtime(&runtime, focusables);
    let focused = focus_state
        .move_focus(direction)
        .cloned()
        .unwrap_or_else(play_focus_id);
    runtime.focused = Some(focused.clone());
    focused
}

fn resolve_runtime_focus(
    runtime: &mut OverlayRuntime,
    focusables: &[SpatialFocusable],
) -> SpatialFocusId {
    if focusables.is_empty() {
        return runtime.focused.clone().unwrap_or_else(play_focus_id);
    }

    if let Some(focused) = runtime.focused.as_ref()
        && focusables
            .iter()
            .any(|candidate| candidate.enabled && &candidate.id == focused)
    {
        return focused.clone();
    }

    let fallback = focusables
        .iter()
        .find(|candidate| candidate.enabled)
        .map(|candidate| candidate.id.clone())
        .unwrap_or_else(play_focus_id);
    runtime.focused = Some(fallback.clone());
    fallback
}

fn spatial_state_from_runtime(
    runtime: &OverlayRuntime,
    focusables: &[SpatialFocusable],
) -> SpatialFocusState {
    let mut state = SpatialFocusState::default();
    state.set_focusables(focusables.to_vec());
    if let Some(focused) = runtime.focused.as_ref() {
        state.focus(focused.clone());
    }
    state
}

fn player_message_for_focus(focused_id: &str) -> PlayerMessage {
    match focused_id {
        PLAY_ID => PlayerMessage::PlayPause,
        REWIND_ID => PlayerMessage::SeekRelative(SEEK_BACKWARD_COURSE),
        FORWARD_ID => PlayerMessage::SeekRelative(SEEK_FORWARD_COURSE),
        PREVIOUS_ID => PlayerMessage::PreviousEpisode,
        NEXT_ID => PlayerMessage::NextEpisode,
        QUEUE_ID | BROADCAST_ID => PlayerMessage::ToggleQueue,
        OUTPUTS_ID | LIVE_EDGE_ID => PlayerMessage::OpenOutputPicker,
        SUBTITLE_ID => PlayerMessage::ToggleSubtitleMenu,
        AUDIO_ID => PlayerMessage::ToggleSettings,
        QUALITY_ID => PlayerMessage::ToggleQualityScale,
        DETAILS_ID => PlayerMessage::ToggleFilmDetails,
        STORY_ID => PlayerMessage::Story(StoryAction::Open),
        EXCHANGE_ID => PlayerMessage::Story(StoryAction::Exchange),
        RESTORE_ID => PlayerMessage::Story(StoryAction::Restore),
        FULLSCREEN_ID => PlayerMessage::ToggleFullscreen,
        EXIT_ID => PlayerMessage::NavigateBack,
        _ => PlayerMessage::ShowControls,
    }
}

fn player_container_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(Color::WHITE),
        // The HUD adds its own scrims over composited video. An opaque
        // background here would hide the frame underneath the controls.
        background: Some(Background::Color(Color::TRANSPARENT)),
        ..Default::default()
    }
}

fn top_gradient_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(Color::WHITE),
        background: Some(tone::canvas().scale_alpha(0.96).into()),
        ..Default::default()
    }
}

fn panel_style(_theme: &Theme) -> container::Style {
    top_gradient_style(_theme)
}

fn notification_style(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(Color::WHITE),
        background: Some(Background::Color(Color::from_rgba(
            0.0, 0.0, 0.0, 0.82,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            width: 1.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn progress_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(amount().into()),
        ..Default::default()
    }
}

fn progress_track_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0, 1.0, 1.0, 0.20,
        ))),
        ..Default::default()
    }
}

fn overlay_button_style(
    _theme: &Theme,
    status: button::Status,
    focused: bool,
    prominent: bool,
) -> button::Style {
    let hovered =
        matches!(status, button::Status::Hovered | button::Status::Pressed);
    let accent = accent();
    let primary = ferrex_player_playback::theme::button_play(_theme, status);
    let background = if focused {
        tone::selected()
    } else if hovered {
        Color::from_rgba(1.0, 1.0, 1.0, 0.08)
    } else {
        Color::TRANSPARENT
    };

    button::Style {
        background: if prominent {
            primary.background
        } else {
            Some(background.into())
        },
        text_color: if prominent {
            primary.text_color
        } else if focused {
            accent
        } else {
            Color::WHITE
        },
        border: Border {
            color: if focused {
                accent
            } else if prominent {
                Color::from_rgba(1.0, 1.0, 1.0, 0.18)
            } else {
                Color::TRANSPARENT
            },
            width: if focused || prominent { 1.5 } else { 0.0 },
            ..Default::default()
        },
        shadow: if focused {
            Shadow {
                color: accent.scale_alpha(0.3),
                offset: Vector::new(0.0, 0.0),
                blur_radius: 18.0,
            }
        } else {
            Shadow::default()
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::theme::MediaServerTheme;
    static PLAYER_RUNTIME_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn player_container_stays_transparent_for_composited_video() {
        let style = player_container_style(&MediaServerTheme::theme());

        match style.background {
            Some(Background::Color(color)) => {
                assert_eq!(color, Color::TRANSPARENT);
            }
            other => {
                panic!("expected transparent color background, got {other:?}")
            }
        }
    }

    #[test]
    fn progress_ratio_clamps_to_playable_range() {
        assert_eq!(progress_ratio(30.0, 120.0), 0.25);
        assert_eq!(progress_ratio(-5.0, 120.0), 0.0);
        assert_eq!(progress_ratio(180.0, 120.0), 1.0);
        assert_eq!(progress_ratio(30.0, 0.0), 0.0);
    }

    #[test]
    fn progress_portions_remain_non_zero_for_layout() {
        assert_eq!(progress_portions(0.0), (1, 1000));
        assert_eq!(progress_portions(0.5), (500, 500));
        assert_eq!(progress_portions(1.0), (1000, 1));
    }

    #[test]
    fn live_rows_have_no_film_controls_or_invisible_focus_stops() {
        for (width, scale) in [(1280.0_f32, 1.0_f32), (1920., 1.), (1280., 1.5)]
        {
            for (quick, jump) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let mut snapshot = completion_snapshot(None, vec![]);
                snapshot.viewport_width_bits = width.to_bits();
                snapshot.scale_bits = scale.to_bits();
                snapshot.commands = Commands::Broadcast { quick, jump };
                let items = snapshot.focusables();
                let ids = items
                    .iter()
                    .filter(|control| {
                        COMMAND_IDS.contains(&control.id.as_str())
                    })
                    .map(|control| control.id.as_str())
                    .collect::<Vec<_>>();
                let mut expected = vec![SUBTITLE_ID, AUDIO_ID];
                if quick {
                    expected.push(BROADCAST_ID);
                }
                if jump {
                    expected.push(LIVE_EDGE_ID);
                }
                expected.extend([FULLSCREEN_ID, EXIT_ID]);
                assert_eq!(ids, expected);
                let mut x = PlayerOverlayLayout::command_row_x(
                    width / scale,
                    snapshot.commands,
                );
                for id in expected {
                    let rect = items
                        .iter()
                        .find(|control| control.id.as_str() == id)
                        .unwrap()
                        .rect;
                    let center =
                        x + PlayerOverlayLayout::command_button_width(id) / 2.;
                    assert!(
                        (rect.x + rect.width / 2. - center * scale).abs()
                            < 0.01
                    );
                    assert!(rect.x >= 0. && rect.x + rect.width <= width);
                    x += PlayerOverlayLayout::command_button_width(id)
                        + PlayerOverlayLayout::COMMAND_GAP;
                }
            }
        }
    }

    #[test]
    fn overlay_focusables_filter_hidden_controls() {
        let focusables =
            focusables_for_viewport(1280.0, 800.0, false, Commands::Standard);

        assert!(focusables.is_empty());
    }

    #[test]
    fn overlay_focusables_keep_play_default_and_layout_ordered_rects() {
        let focusables =
            focusables_for_viewport(1920.0, 1080.0, true, Commands::Standard);
        let ids: Vec<&str> = focusables
            .iter()
            .map(|focusable| focusable.id.as_str())
            .collect();

        assert_eq!(
            ids,
            vec![
                PLAY_ID,
                PREVIOUS_ID,
                REWIND_ID,
                FORWARD_ID,
                NEXT_ID,
                STORY_ID,
                SUBTITLE_ID,
                AUDIO_ID,
                QUALITY_ID,
                DETAILS_ID,
                QUEUE_ID,
                OUTPUTS_ID,
                FULLSCREEN_ID,
                EXIT_ID,
            ]
        );

        let play = focusables
            .iter()
            .find(|focusable| focusable.id.as_str() == PLAY_ID)
            .expect("play focusable");
        let transport_x = PlayerOverlayLayout::transport_row_x(1920.0);
        assert_eq!(
            transport_x,
            (1920.0 - PlayerOverlayLayout::transport_row_width()) / 2.0
        );
        assert_eq!(
            play.rect,
            PlayerOverlayLayout::focus_layout(
                PlayerOverlayLayout::transport_button_rect(
                    1920.0, 1080.0, PLAY_ID,
                ),
            )
            .into_focus_rect()
        );
        assert_eq!(
            play.rect.x,
            transport_x
                + (PlayerOverlayLayout::TRANSPORT_SMALL_W
                    + PlayerOverlayLayout::TRANSPORT_GAP)
                    * 2.0
                - PlayerOverlayLayout::FOCUS_MARGIN_X
        );
        assert_eq!(
            play.rect.y,
            PlayerOverlayLayout::control_row_y(1920.0, 1080.0)
                - PlayerOverlayLayout::FOCUS_MARGIN_Y
        );
    }

    #[test]
    fn overlay_command_focusables_align_to_right_edge() {
        let focusables =
            focusables_for_viewport(1920.0, 1080.0, true, Commands::Standard);
        let subtitle = focusables
            .iter()
            .find(|focusable| focusable.id.as_str() == SUBTITLE_ID)
            .expect("subtitle focusable");
        let fullscreen = focusables
            .iter()
            .find(|focusable| focusable.id.as_str() == FULLSCREEN_ID)
            .expect("fullscreen focusable");
        let exit = focusables
            .iter()
            .find(|focusable| focusable.id.as_str() == EXIT_ID)
            .expect("exit focusable");

        assert_eq!(
            subtitle.rect.x,
            1920.0
                - PlayerOverlayLayout::PANEL_PAD_RIGHT
                - PlayerOverlayLayout::command_row_width(Commands::Standard)
                + PlayerOverlayLayout::STORY_W
                + PlayerOverlayLayout::COMMAND_GAP
                - PlayerOverlayLayout::FOCUS_MARGIN_X
        );
        assert_eq!(
            fullscreen.rect.x,
            subtitle.rect.x
                + PlayerOverlayLayout::SUBTITLE_W
                + PlayerOverlayLayout::COMMAND_GAP
                + (PlayerOverlayLayout::ICON_W
                    + PlayerOverlayLayout::COMMAND_GAP)
                    * 2.0
                + PlayerOverlayLayout::AUDIO_W
                + PlayerOverlayLayout::COMMAND_GAP
                + PlayerOverlayLayout::AUDIO_W
                + PlayerOverlayLayout::COMMAND_GAP
                + PlayerOverlayLayout::AUDIO_W
                + PlayerOverlayLayout::COMMAND_GAP
        );
        assert_eq!(
            exit.rect.x + exit.rect.width,
            1920.0 - PlayerOverlayLayout::PANEL_PAD_RIGHT
                + PlayerOverlayLayout::FOCUS_MARGIN_X
        );
    }

    #[test]
    fn overlay_progress_rect_uses_rendered_time_label_slots() {
        let rect = PlayerOverlayLayout::progress_rect(1280.0, 800.0);

        assert_eq!(
            rect.x,
            PlayerOverlayLayout::PANEL_PAD_LEFT
                + PlayerOverlayLayout::TIME_LABEL_W
                + PlayerOverlayLayout::PROGRESS_ROW_GAP
        );
        assert_eq!(
            rect.width,
            1280.0
                - PlayerOverlayLayout::PANEL_PAD_LEFT
                - PlayerOverlayLayout::PANEL_PAD_RIGHT
                - PlayerOverlayLayout::TIME_LABEL_W * 2.0
                - PlayerOverlayLayout::PROGRESS_ROW_GAP * 2.0
        );
        assert_eq!(
            rect.y,
            PlayerOverlayLayout::panel_y(1280.0, 800.0)
                + PlayerOverlayLayout::PANEL_PAD_TOP
                + (PlayerOverlayLayout::PROGRESS_ROW_H
                    - PlayerOverlayLayout::PROGRESS_H)
                    / 2.0
        );
    }

    #[test]
    fn overlay_focus_rects_stay_inside_800p_viewport() {
        let focusables =
            focusables_for_viewport(1280.0, 800.0, true, Commands::Standard);

        for focusable in focusables {
            assert!(focusable.rect.x >= 0.0, "{focusable:?}");
            assert!(focusable.rect.y >= 0.0, "{focusable:?}");
            assert!(
                focusable.rect.x + focusable.rect.width <= 1280.0,
                "{focusable:?}"
            );
            assert!(
                focusable.rect.y + focusable.rect.height <= 800.0,
                "{focusable:?}"
            );
        }
    }

    #[test]
    fn story_recovery_actions_stay_beside_transport_and_leave_play_selected() {
        for (width, height) in [(1280.0_f32, 720.0_f32), (1920., 1080.)] {
            let mut input = completion_snapshot(None, vec![]);
            input.viewport_width_bits = width.to_bits();
            input.viewport_height_bits = height.to_bits();
            input.exchange = true;
            input.restore = true;
            assert!(PlayerOverlayLayout::restore_enabled_at(width));
            let mut state = SpatialFocusState::default();
            state.set_focusables(input.focusables());
            assert!(state.focus(PLAY_ID));
            let stacked = PlayerOverlayLayout::stacked(width);
            let dir = if stacked {
                SpatialDirection::Right
            } else {
                SpatialDirection::Left
            };
            let recovery = if stacked {
                vec![FORWARD_ID, NEXT_ID, RESTORE_ID]
            } else {
                vec![REWIND_ID, PREVIOUS_ID, EXCHANGE_ID, RESTORE_ID]
            };
            for id in recovery {
                assert_eq!(
                    state.move_focus(dir).map(SpatialFocusId::as_str),
                    Some(id)
                );
            }
            if stacked {
                assert!(state.focus(PLAY_ID));
                for id in [REWIND_ID, PREVIOUS_ID, EXCHANGE_ID] {
                    assert_eq!(
                        state
                            .move_focus(SpatialDirection::Left)
                            .map(SpatialFocusId::as_str),
                        Some(id)
                    );
                }
            }
            input.exchange_blocked = Some("No text subtitles");
            let controls = input.focusables();
            assert!(!controls.iter().any(|c| c.id.as_str() == EXCHANGE_ID));
            assert!(controls.iter().any(|c| c.id.as_str() == RESTORE_ID));
            input.overlay_visible = false;
            assert!(
                !input
                    .focusables()
                    .iter()
                    .any(|c| matches!(c.id.as_str(), EXCHANGE_ID | RESTORE_ID))
            );
        }
        assert!(matches!(
            player_message_for_focus(RESTORE_ID),
            PlayerMessage::Story(StoryAction::Restore)
        ));
        assert!(matches!(
            player_message_for_focus(EXCHANGE_ID),
            PlayerMessage::Story(StoryAction::Exchange)
        ));
    }

    #[test]
    fn overlay_spatial_focus_moves_using_layout_rectangles() {
        for has_story in [true, false] {
            let mut input = completion_snapshot(None, vec![]);
            input.has_story = has_story;
            let mut state = SpatialFocusState::default();
            state.set_focusables(input.focusables());
            assert!(state.focus(PLAY_ID));

            let expected = [FORWARD_ID, NEXT_ID]
                .into_iter()
                .chain(has_story.then_some(STORY_ID))
                .chain([SUBTITLE_ID]);
            for id in expected {
                assert_eq!(
                    state
                        .move_focus(SpatialDirection::Right)
                        .map(SpatialFocusId::as_str),
                    Some(id)
                );
            }
        }
    }

    #[test]
    fn player_focus_survives_reflow_and_reaches_every_visible_control() {
        for (width, height, scale) in [
            (960.0, 540.0, 1.0),
            (1440.0, 900.0, 1.5),
            (1920.0, 1080.0, 2.0),
            (3840.0, 2160.0, 2.0),
        ] {
            let controls = scaled_focusables_for_viewport(
                width,
                height,
                scale,
                true,
                Commands::Standard,
            );
            for target in &controls {
                assert!(
                    target.rect.x >= 0.0 && target.rect.y >= 0.0,
                    "{target:?}"
                );
                assert!(
                    target.rect.x + target.rect.width <= width,
                    "{target:?}"
                );
                assert!(
                    target.rect.y + target.rect.height <= height,
                    "{target:?}"
                );
            }
            let mut runtime = OverlayRuntime {
                focused: Some(SpatialFocusId::from(AUDIO_ID)),
                ..Default::default()
            };
            assert_eq!(
                resolve_runtime_focus(&mut runtime, &controls).as_str(),
                AUDIO_ID
            );
            let mut reached =
                std::collections::HashSet::from([PLAY_ID.to_owned()]);
            let mut pending = vec![PLAY_ID.to_owned()];
            while let Some(id) = pending.pop() {
                for direction in [
                    SpatialDirection::Up,
                    SpatialDirection::Down,
                    SpatialDirection::Left,
                    SpatialDirection::Right,
                ] {
                    let mut navigation = SpatialFocusState::default();
                    navigation.set_focusables(controls.clone());
                    assert!(navigation.focus(id.clone()));
                    if let Some(next) = navigation.move_focus(direction) {
                        let next = next.as_str().to_owned();
                        if reached.insert(next.clone()) {
                            pending.push(next);
                        }
                    }
                }
            }
            assert_eq!(
                reached.len(),
                controls.len(),
                "unreachable control at {width}x{height}/{scale}: {reached:?}"
            );
        }
    }

    #[test]
    fn overlay_focus_ids_map_to_existing_player_messages() {
        assert!(matches!(
            player_message_for_focus(STORY_ID),
            PlayerMessage::Story(StoryAction::Open)
        ));
        assert!(matches!(
            player_message_for_focus(PLAY_ID),
            PlayerMessage::PlayPause
        ));
        assert!(matches!(
            player_message_for_focus(REWIND_ID),
            PlayerMessage::SeekRelative(SEEK_BACKWARD_COURSE)
        ));
        assert!(matches!(
            player_message_for_focus(AUDIO_ID),
            PlayerMessage::ToggleSettings
        ));
        assert!(matches!(
            player_message_for_focus(EXIT_ID),
            PlayerMessage::NavigateBack
        ));
    }

    #[test]
    fn story_remote_defaults_to_keep_and_back_returns_from_the_replay() {
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let mut player = PlayerDomainState::default();
        player.story.open = true;
        player.story.enabled = true;
        player.story.available = true;
        player.story.can_manage = true;
        let menu = PlayerMenu::Story;
        let choices = track_choices(&player, menu);
        assert!(matches!(
            choices[0],
            TrackChoice::Story(StoryAction::Callback, _)
        ));
        overlay_runtime().menu_index = choices.len() - 2;
        player.story.confirm_erase = true;
        let confirm =
            completion_snapshot(Some(menu), track_choices(&player, menu));
        assert!(matches!(
            confirm.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::Story(StoryAction::Back))
        ));
        player.story.confirm_erase = false;
        player.story.replay = Some(ferrex_player_playback::story::Replay {
            clips: 1,
            elapsed_ms: 150,
            duration_ms: 10_000,
            paused: false,
            moments: vec![],
            captions: Some(true),
        });
        let replay =
            completion_snapshot(Some(menu), track_choices(&player, menu));
        assert!(matches!(
            replay.choices.last(),
            Some(TrackChoice::Story(StoryAction::Captions, _))
        ));
        assert!(matches!(
            replay.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::Story(StoryAction::Pause))
        ));
        assert!(matches!(
            replay.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::Story(StoryAction::Back))
        ));
        let active = player.story.replay.as_mut().unwrap();
        active.clips = 2;
        active.moments = [4_000, 10_000]
            .into_iter()
            .map(|until_ms| ferrex_core::api::types::story::StoryMoment {
                until_ms,
                source_ms: 110_000,
                season: None,
                episode: None,
            })
            .collect();
        let jumps = track_choices(&player, menu);
        assert!(jumps.iter().any(|choice| matches!(
            choice,
            TrackChoice::Story(StoryAction::PreviousScene, _)
        )));
        assert!(matches!(
            jumps.last(),
            Some(TrackChoice::Story(StoryAction::NextScene, _))
        ));
        player.story.shared = true;
        let mut group =
            completion_snapshot(Some(menu), track_choices(&player, menu));
        assert_eq!(group.choices.len(), 2);
        assert!(matches!(
            group.choices.first(),
            Some(TrackChoice::Story(StoryAction::Back, _))
        ));
        group.overlay_visible = false;
        for action in [
            SpatialAction::Activate,
            SpatialAction::Move(SpatialDirection::Right),
        ] {
            assert!(matches!(
                group.handle_action(action),
                DomainMessage::Player(PlayerMessage::ShowControls)
            ));
        }
        assert!(matches!(
            group.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::Story(StoryAction::Back))
        ));
        group.overlay_visible = true;
        drop(group.handle_action(SpatialAction::Move(SpatialDirection::Right)));
        assert!(matches!(
            group.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::Story(StoryAction::Captions))
        ));
    }

    fn completion_snapshot(
        menu: Option<PlayerMenu>,
        choices: Vec<TrackChoice>,
    ) -> TenFootPlayerInputSnapshot {
        TenFootPlayerInputSnapshot {
            has_internal_video: true,
            overlay_visible: true,
            viewport_width_bits: 1920.0_f32.to_bits(),
            viewport_height_bits: 1080.0_f32.to_bits(),
            scale_bits: 1.0_f32.to_bits(),
            menu,
            choices,
            selected: None,
            can_play: true,
            can_seek: true,
            can_previous: true,
            can_next: true,
            commands: Commands::Standard,
            has_qualities: true,
            has_details: true,
            has_story: true,
            exchange: false,
            restore: false,
            exchange_blocked: None,
            disabled_story: vec![],
            pause_actions: [None, None],
        }
    }

    #[test]
    fn story_suggestions_are_reachable_without_stealing_play_and_back_dismisses_only_the_card()
     {
        use ferrex_player_playback::story::OnPause;
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let mut input = completion_snapshot(None, vec![]);
        let token = uuid::Uuid::new_v4();
        input.pause_actions = [
            Some(StoryAction::OnPause(token, OnPause::Callback)),
            Some(StoryAction::OnPause(token, OnPause::Follow)),
        ];
        let controls = input.focusables();
        assert_eq!(focused_id_for_focusables(&controls).as_str(), PLAY_ID);
        let mut visited = std::collections::BTreeSet::new();
        let mut pending = vec![PLAY_ID.to_owned()];
        while let Some(id) = pending.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            for direction in [
                SpatialDirection::Up,
                SpatialDirection::Down,
                SpatialDirection::Left,
                SpatialDirection::Right,
            ] {
                let mut navigation = SpatialFocusState::default();
                navigation.set_focusables(controls.clone());
                assert!(navigation.focus(SpatialFocusId::from(id.as_str())));
                if let Some(next) = navigation.move_focus(direction) {
                    pending.push(next.as_str().to_owned());
                }
            }
        }
        for (i, key) in PAUSE_ACTIONS.iter().enumerate() {
            assert!(visited.contains(*key));
            focus_id(key, &controls);
            assert!(matches!(input.handle_action(SpatialAction::Activate),
                DomainMessage::Player(PlayerMessage::Story(ref a)) if Some(a) == input.pause_actions[i].as_ref()));
        }
        assert!(matches!(input.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::Story(StoryAction::OnPause(t, OnPause::Dismiss))) if t == token));
        assert_eq!(focused_id_for_focusables(&controls).as_str(), PLAY_ID);
        input.menu = Some(PlayerMenu::Story);
        input.choices =
            vec![TrackChoice::Story(StoryAction::Callback, "Show me why")];
        input.disabled_story = vec![StoryAction::Callback];
        assert!(matches!(
            input.handle_action(SpatialAction::Activate),
            DomainMessage::NoOp
        ));
    }

    #[test]
    fn individual_channel_guests_skip_transport_but_keep_local_controls() {
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let mut snapshot = completion_snapshot(None, Vec::new());
        snapshot.can_play = false;
        snapshot.can_seek = false;
        snapshot.can_previous = false;
        snapshot.can_next = false;
        let controls = snapshot.focusables();
        for id in [PLAY_ID, REWIND_ID, FORWARD_ID, NEXT_ID, PREVIOUS_ID] {
            assert!(!controls.iter().any(|c| c.id.as_str() == id && c.enabled));
        }
        for id in [AUDIO_ID, SUBTITLE_ID, EXIT_ID] {
            assert!(controls.iter().any(|c| c.id.as_str() == id && c.enabled));
        }
        snapshot.overlay_visible = false;
        for direction in [SpatialDirection::Left, SpatialDirection::Right] {
            assert!(matches!(
                snapshot.handle_action(SpatialAction::Move(direction)),
                DomainMessage::Player(PlayerMessage::ShowControls)
            ));
        }
    }

    #[test]
    fn a_guests_play_is_a_plain_plate_and_gives_no_message() {
        use crate::domains::ui::home_rows::runtime::layout::tests;
        use iced::{
            Event, Point, Size,
            advanced::{clipboard, renderer},
            mouse,
        };
        use iced_runtime::user_interface::{Cache, UserInterface};
        let mut paper = tests::headless_renderer();
        let (width, height) =
            PlayerOverlayLayout::transport_button_size(PLAY_ID);
        let mut press = |can_play| {
            let play = transport_button(
                PLAY_ID,
                text(Icon::Play.unicode()).font(lucide_font()).size(34.),
                PlayerMessage::PlayPause,
                "",
                true,
                1.0,
                can_play,
            );
            let size = Size::new(width, height);
            let mut ui =
                UserInterface::build(play, size, Cache::default(), &mut paper);
            let left = mouse::Button::Left;
            let mut messages = Vec::new();
            let _ = ui.update(
                &[
                    Event::Mouse(mouse::Event::ButtonPressed(left)),
                    Event::Mouse(mouse::Event::ButtonReleased(left)),
                ],
                mouse::Cursor::Available(Point::new(8.0, 8.0)),
                &mut paper,
                &mut clipboard::Null,
                &mut messages,
            );
            let words = renderer::Style {
                text_color: Color::WHITE,
            };
            ui.draw(
                &mut paper,
                &Theme::Dark,
                &words,
                mouse::Cursor::Unavailable,
            );
            let size = Size::new(width as u32, height as u32);
            let seen = <iced::Renderer as renderer::Headless>::screenshot(
                &mut paper,
                size,
                1.0,
                Color::BLACK,
            );
            // Red and blue of the plate, away from its edge and its sign.
            let at = 4 * (8 * size.width as usize + 8);
            (messages.len(), seen[at], seen[at + 2])
        };
        let (given, red, blue) = press(true);
        assert_eq!(given, 1);
        assert!(red > blue, "Play leads in copper: {red} {blue}");
        let (given, red, blue) = press(false);
        assert_eq!(given, 0);
        assert!(red < blue, "a guest cannot press copper: {red} {blue}");
    }

    #[test]
    fn final_title_confirmation_starts_on_cancel_and_back_does_not_end_playback()
     {
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let token = uuid::Uuid::new_v4();
        let menu = PlayerMenu::Queue;
        let previous = [
            TrackChoice::Queue("one".to_owned(), 1),
            TrackChoice::ReviewEnd(token),
        ];
        menu_focus(menu, &previous, previous.get(1));
        let prompt = completion_snapshot(
            Some(menu),
            vec![TrackChoice::CancelEnd(token), TrackChoice::Finish(token)],
        );
        assert!(matches!(prompt.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::CancelLineupEnd(id)) if id == token));
        let _ =
            prompt.handle_action(SpatialAction::Move(SpatialDirection::Down));
        assert!(matches!(prompt.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::CancelLineupEnd(id)) if id == token));
        let _ =
            prompt.handle_action(SpatialAction::Move(SpatialDirection::Down));
        assert!(matches!(prompt.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::FinishLineup(id)) if id == token));
    }

    #[test]
    fn completion_player_track_menu_blocks_transport_and_keeps_typed_selection()
    {
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let id = TrackId::new("subtitle-17");
        let snapshot = completion_snapshot(
            Some(PlayerMenu::Subtitles),
            vec![
                TrackChoice::Subtitle(None),
                TrackChoice::Subtitle(Some(id.clone())),
                TrackChoice::Close(PlayerMenu::Subtitles),
            ],
        );
        assert!(matches!(
            snapshot.handle_action(SpatialAction::Move(SpatialDirection::Down)),
            DomainMessage::Player(PlayerMessage::ShowControls)
        ));
        assert!(
            matches!(snapshot.handle_action(SpatialAction::Activate), DomainMessage::Player(PlayerMessage::SubtitleTrackSelected(Some(selected))) if selected == id)
        );
        assert_eq!(
            overlay_runtime().focused,
            Some(SpatialFocusId::from(SUBTITLE_ID))
        );
        assert!(matches!(
            snapshot.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::ToggleSubtitleMenu)
        ));
    }

    #[test]
    fn a_remote_control_moves_along_the_qualities() {
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let steps = [
            FilmQuality::Auto,
            FilmQuality::P720,
            FilmQuality::P1080,
            FilmQuality::Original,
        ];
        let mut scale = completion_snapshot(
            Some(PlayerMenu::Quality),
            steps.map(TrackChoice::Quality).into(),
        );
        scale.selected = Some(TrackChoice::Quality(FilmQuality::P1080));
        for direction in [SpatialDirection::Left, SpatialDirection::Up] {
            scale.handle_action(SpatialAction::Move(direction));
        }
        assert!(matches!(
            scale.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::QualitySelected(
                FilmQuality::P720
            ))
        ));
        assert_eq!(
            overlay_runtime().focused,
            Some(SpatialFocusId::from(QUALITY_ID))
        );
        assert!(matches!(
            scale.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::ToggleQualityScale)
        ));
    }

    #[test]
    fn a_remote_control_moves_through_the_sources_and_the_qualities() {
        use SpatialDirection::{Down, Left, Right, Up};
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let sources = ["own", "olive", "bob"];
        let sources = sources.map(|file| TrackChoice::Source(file.into()));
        let [own, olive, bob] = &sources;
        let qualities =
            [FilmQuality::Auto, FilmQuality::P720, FilmQuality::Original];
        let qualities = qualities.map(TrackChoice::Quality);
        let [auto, p720, original] = &qualities;
        let all = sources.iter().chain(&qualities).cloned().collect();
        let mut panel = completion_snapshot(Some(PlayerMenu::Quality), all);
        let go = |panel: &TenFootPlayerInputSnapshot, way| {
            panel.handle_action(SpatialAction::Move(way));
            overlay_runtime().menu_focus.clone().unwrap()
        };
        // It opens on the chosen quality, as it does without sources.
        panel.selected = Some(p720.clone());
        for (at, (way, place)) in [
            (Left, auto),
            (Left, auto),
            (Up, bob),
            (Left, bob),
            (Right, bob),
            (Up, olive),
            (Up, own),
            (Up, own),
            (Down, olive),
            (Down, bob),
            (Down, p720),
            (Down, p720),
            (Right, original),
            (Right, original),
            (Up, bob),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(go(&panel, way), *place, "press {at}, {way:?}");
        }
        assert!(matches!(
            panel.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::SourceSelected(file))
                if file == "bob"
        ));
        let opener = Some(SpatialFocusId::from(QUALITY_ID));
        assert_eq!(overlay_runtime().focused, opener);

        // Without qualities it opens on what plays.
        panel.choices = sources.to_vec();
        panel.selected = Some(olive.clone());
        for (way, place) in
            [(Down, bob), (Down, bob), (Right, bob), (Up, olive)]
        {
            assert_eq!(go(&panel, way), *place, "{way:?}");
        }
        assert!(matches!(
            panel.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::ToggleQualityScale)
        ));
    }

    /// What plays and what has the focus are in sight, however many share a
    /// title and however large the words are.
    #[tokio::test]
    async fn a_television_lists_as_many_sources_as_fit() {
        use crate::{
            domains::player::{
                story,
                view::tests::{ALL, answer, opened, read, renderer},
            },
            infra::design_tokens::{ScalingContext, SizeProvider},
            state::InterfaceMode,
        };
        let some = answer(1, &ALL);
        let mut many = some.clone();
        let list = many["data"]["sources"].as_array_mut().unwrap();
        for number in 4..=12 {
            let mut one = list[0].clone();
            let file = uuid::Uuid::from_u128(number);
            one["file"] = file.to_string().into();
            one["name"] = format!("Friend {number}").into();
            list.push(one);
        }
        let [some, many] = [opened(&some).await, opened(&many).await];
        let (mut state, ..) = story::tests::fixture().await;
        state.interface_mode = InterfaceMode::TenFoot;
        let size = iced::Size::new(1920.0, 1080.0);
        state.window_size = size;

        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        let mut paper = renderer();
        let mut draws = |state: &State, name: &str| {
            let layers =
                iced::widget::stack![overlay(state), quality_menu(state)];
            read(&mut paper, layers.into(), size, name)
        };
        for (source, all, scale, heading, last_heading) in [
            (&some, 3, 1.0, "Source", "Source"),
            (&many, 12, 1.0, "Source · 1–9 of 12", "Source · 4–12 of 12"),
            (&some, 3, 1.5, "Source", "Source"),
            (&many, 12, 1.5, "Source · 1–3 of 12", "Source · 10–12 of 12"),
            (&some, 3, 2.0, "Source · 2 of 3", "Source · 3 of 3"),
        ] {
            *overlay_runtime() = OverlayRuntime::default();
            state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            let player = &mut state.domains.player.state;
            player.set_playback_source(source.clone());
            player.show_quality_scale = true;
            let name = format!("television-{all}-at-{}", scale * 100.0);
            let words = draws(&state, &name);
            let top = words.at(heading);
            let plays = words.at("Aunt Olive");
            let below = words.at("Auto");
            assert!(top.y > 0.0 && plays.y > top.y && below.y > plays.y);
            assert!(below.y + below.height < size.height, "{name}");

            // One press leads to the last of them.
            let mut panel = TenFootPlayerInputSnapshot::from_state(&state);
            panel.has_internal_video = true;
            panel.handle_action(SpatialAction::Move(SpatialDirection::Up));
            let words = draws(&state, &format!("{name}-last"));
            assert!(words.at(last_heading).y > 0.0, "{name}");
            let last = if all == 3 { "Uncle Bob" } else { "Friend 12" };
            assert!(words.at(last).y < words.at("Auto").y, "{name}");
        }
    }

    #[test]
    fn completion_player_removed_track_uses_neighbor_and_menu_back_keeps_playback()
     {
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let a = TrackChoice::Audio(TrackId::new("audio-a"));
        let b = TrackChoice::Audio(TrackId::new("audio-b"));
        let c = TrackChoice::Audio(TrackId::new("audio-c"));
        let initial = completion_snapshot(
            Some(PlayerMenu::Audio),
            vec![
                a.clone(),
                b,
                c.clone(),
                TrackChoice::Close(PlayerMenu::Audio),
            ],
        );
        initial.handle_action(SpatialAction::Move(SpatialDirection::Down));
        let refreshed = completion_snapshot(
            Some(PlayerMenu::Audio),
            vec![a, c, TrackChoice::Close(PlayerMenu::Audio)],
        );
        assert!(
            matches!(refreshed.handle_action(SpatialAction::Activate), DomainMessage::Player(PlayerMessage::AudioTrackSelected(id)) if id.as_str() == "audio-c")
        );
        assert!(matches!(
            refreshed.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::ToggleSettings)
        ));
        assert_eq!(
            overlay_runtime().focused,
            Some(SpatialFocusId::from(AUDIO_ID))
        );
    }

    #[test]
    fn completion_player_horizontal_input_switches_from_skipping_to_focus_when_controls_open()
     {
        let _serial = PLAYER_RUNTIME_TEST_LOCK.lock().unwrap();
        *overlay_runtime() = OverlayRuntime::default();
        let visible = completion_snapshot(None, Vec::new());
        assert!(matches!(
            visible.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::HideControls)
        ));
        let hidden = TenFootPlayerInputSnapshot {
            overlay_visible: false,
            ..visible
        };
        for (direction, offset) in [
            (SpatialDirection::Left, SEEK_BACKWARD_COURSE),
            (SpatialDirection::Right, SEEK_FORWARD_COURSE),
        ] {
            assert!(matches!(
                hidden.handle_action(SpatialAction::Move(direction)),
                DomainMessage::Player(PlayerMessage::SeekRelativeWithoutControls(seconds))
                    if seconds == offset
            ));
        }
        assert!(matches!(
            hidden.handle_action(SpatialAction::Back),
            DomainMessage::Player(PlayerMessage::NavigateBack)
        ));

        assert!(matches!(
            hidden.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::ShowControls)
        ));
        let reopened = TenFootPlayerInputSnapshot {
            overlay_visible: true,
            ..hidden
        };
        assert!(matches!(
            reopened
                .handle_action(SpatialAction::Move(SpatialDirection::Right)),
            DomainMessage::Player(PlayerMessage::ShowControls)
        ));
        assert_eq!(
            overlay_runtime().focused,
            Some(SpatialFocusId::from(FORWARD_ID))
        );
        assert!(matches!(
            reopened.handle_action(SpatialAction::Activate),
            DomainMessage::Player(PlayerMessage::SeekRelative(
                SEEK_FORWARD_COURSE
            ))
        ));
    }
}
