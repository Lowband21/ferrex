//! Playback control view helpers for the optional UI feature.
//!
//! Controls render playback buttons, seek bars, track menus, and related overlay
//! affordances using the state owned by this crate.

use super::film_panel::{
    NOTE_HEIGHT, SCALE_HEIGHT, SOURCE_HEADING, SOURCE_HEIGHT, SOURCE_WIDTH,
    film_details, film_note, quality_scale, source_heading, source_list,
};
use super::theme;
use super::track_selection::{
    chapter_at_position, format_chapter, format_edition,
};
use super::view::{playback_menu_picker, playback_part};
use crate::{
    constants::player_controls,
    contract::{ChapterId, EditionId, TrackId},
    messages::{PlayerMessage, subscriptions::shortcuts},
    state::{PlayerDomainState, SeriesEpisodes},
    story::Action as StoryAction,
    ui_support::{icon_text, lucide_font},
};
use ferrex_presentation::queue::{QueueEntry, QueueEntryStatus, QueueSource};
use iced::ContentFit;
use iced::Theme;
use iced::{
    Alignment, Element, Length,
    widget::{
        Space, button, column, container, pick_list, progress_bar, row,
        scrollable, slider, text, tooltip,
    },
};
use lucide_icons::Icon;
use std::borrow::Cow;

mod story;

/// The app's typeface for words that are strong.
const STRONG: iced::Font = iced::Font {
    weight: iced::font::Weight::Semibold,
    ..iced::Font::with_name("Inter")
};

/// The same for words that stand alone, without a ground.
const MEDIUM: iced::Font = iced::Font {
    weight: iced::font::Weight::Medium,
    ..STRONG
};

/// A channel screen has its own navigation and control rights. Keep these
/// in the view so a local gesture cannot change what the synchronizer can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Transport {
    #[default]
    Local,
    Following,
    Reconnecting,
    Shared {
        previous: bool,
        next: bool,
    },
}

impl Transport {
    pub fn can_play(self) -> bool {
        matches!(self, Self::Local | Self::Shared { .. })
    }
    pub fn can_seek(self, player: &PlayerDomainState) -> bool {
        self.can_play() && player.seek_controls_enabled()
    }
    pub fn can_previous(self, player: &PlayerDomainState) -> bool {
        match self {
            Self::Local => {
                player.queue.as_ref().is_some_and(|q| q.can_previous)
            }
            Self::Shared { previous, .. } => previous,
            _ => false,
        }
    }
    pub fn can_next(self, player: &PlayerDomainState) -> bool {
        match self {
            Self::Local => player.queue.as_ref().is_some_and(|q| q.can_next),
            Self::Shared { next, .. } => next,
            _ => false,
        }
    }
    pub fn hint(self) -> Option<&'static str> {
        match self {
            Self::Following => {
                Some("Following the host. Only the host controls playback.")
            }
            Self::Reconnecting => Some("Reconnecting to the channel…"),
            _ => None,
        }
    }
}

/// Keep the player menu recognizable when switching from mouse to remote.
/// The one that leads has thicker words, because thin dark ones are hard to
/// read on its color.
pub fn story_choice<'a>(
    action: &StoryAction,
    title: String,
    size: f32,
    single_line: bool,
    leads: bool,
) -> Element<'a, PlayerMessage> {
    let label = text(title).size(size);
    let label = if leads { label.font(STRONG) } else { label };
    let label = if single_line {
        label.wrapping(iced::widget::text::Wrapping::None)
    } else {
        label
    };
    let icon = match action {
        StoryAction::Callback => Icon::Rewind,
        StoryAction::Exchange => Icon::RotateCcw,
        StoryAction::Restore => Icon::Undo2,
        StoryAction::RewindTen | StoryAction::Recent => Icon::Rewind,
        StoryAction::Earlier | StoryAction::Movie => Icon::ListVideo,
        StoryAction::TogglePause => Icon::Eye,
        StoryAction::RetryContext => Icon::RefreshCw,
        StoryAction::Recap => Icon::History,
        StoryAction::Thread => Icon::Waypoints,
        StoryAction::BrowseThreads => Icon::ListVideo,
        StoryAction::Edit(crate::story::EditAction::Open) => Icon::Clapperboard,
        StoryAction::Back => Icon::ArrowLeft,
        StoryAction::Disable => Icon::Settings,
        StoryAction::Enable => Icon::Play,
        StoryAction::ConfirmErase
        | StoryAction::Edit(crate::story::EditAction::Confirm) => {
            return label.color(theme::deletes()).into();
        }
        _ => return label.into(),
    };
    row![icon_text(icon).size(size), label]
        .align_y(Alignment::Center)
        .spacing(size * 0.75)
        .into()
}

/// The line around the one that a remote is on, as in every menu over a film.
fn with_remote(
    mut style: button::Style,
    here: bool,
    scale: f32,
) -> button::Style {
    if here {
        style.border.color = theme::accent();
        style.border.width = 2.2 * scale;
    }
    style
}

/// A skipped title can precede the cursor without being watched. A
/// forecast may change again before its turn is actually committed.
pub fn lineup_status(entry: &QueueEntry, rotation: bool) -> &str {
    match entry.status {
        QueueEntryStatus::Played => "Earlier",
        QueueEntryStatus::Upcoming if rotation && !entry.item.available => {
            "Preview"
        }
        _ => &entry.status_label,
    }
}

/// What a row says about its title, from its status to how long it is.
pub fn lineup_caption(entry: &QueueEntry, rotation: bool) -> String {
    let mut caption = vec![lineup_status(entry, rotation).to_owned()];
    if !entry.item.subtitle.trim().is_empty() {
        caption.push(entry.item.subtitle.clone());
    }
    if entry.is_current {
        caption.push(super::view::format_time(
            entry.item.position_ms as f64 / 1000.,
        ));
    }
    if let Some(ms) = entry.item.duration_ms {
        caption.push(super::view::format_time(ms as f64 / 1000.));
    }
    caption.join("  ·  ")
}

/// Shared read-only row for the local player and a followed device.
pub fn lineup_entry<'a, Message: 'a>(
    entry: &QueueEntry,
    ordinal: u32,
    rotation: bool,
    scale: f32,
) -> Element<'a, Message, Theme> {
    use iced::{Border, Color};
    let muted = theme::quiet();
    let current = entry.is_current;
    let accent = theme::accent();
    let ordinal = format!("{ordinal:02}");
    // No digit is wider than this, so the titles begin below each other.
    let digits = 10. * ordinal.len() as f32 * scale;
    let mut details = column![
        text(entry.item.title.clone())
            .size(18. * scale)
            .color(Color::WHITE),
        text(lineup_caption(entry, rotation))
            .size(14. * scale)
            .color(if current { accent } else { muted }),
    ]
    .spacing(5. * scale)
    .width(Length::Fill);
    if current && let Some(progress) = entry.progress_bp {
        details = details.push(
            progress_bar(0.0..=10_000.0, progress as f32)
                .girth(3. * scale)
                .style(theme::progress),
        );
    }
    container(
        row![
            text(ordinal)
                .size(15. * scale)
                .width(Length::Fixed(digits))
                .color(if current { accent } else { muted }),
            details
        ]
        .spacing(14. * scale)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(12. * scale)
    .style(move |_| container::Style {
        background: Some(
            if current {
                theme::current()
            } else {
                theme::raised()
            }
            .into(),
        ),
        border: Border {
            width: if current { 1.5 * scale } else { 0. },
            color: accent,
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

/// Explains a control while the pointer is over it. A sentence goes on below.
fn hinted<'a>(
    control: impl Into<Element<'a, PlayerMessage>>,
    words: impl Into<Cow<'static, str>>,
    side: tooltip::Position,
    scale: f32,
) -> Element<'a, PlayerMessage> {
    let words: Cow<'static, str> = words.into();
    let words = container(text(words).size(16.0 * scale));
    tooltip(control, words.max_width(300.0 * scale), side)
        .gap(4.0 * scale)
        .padding(6.0 * scale)
        .style(theme::container_tip)
        .into()
}

/// A command in the bar of a panel.
fn panel_button(
    label: &'static str,
    scale: f32,
) -> iced::widget::Button<'static, PlayerMessage> {
    button(text(label).size(16.0 * scale))
        .padding([8.0 * scale, 12.0 * scale])
        .style(theme::button_raised)
}

/// A command that only helps beside what a panel shows. It gets a ground only
/// under a hand.
fn panel_helper(
    sign: Icon,
    label: &'static str,
    scale: f32,
) -> iced::widget::Button<'static, PlayerMessage> {
    let sign = icon_text(sign).size(16.0 * scale);
    let label = text(label).size(16.0 * scale).font(MEDIUM);
    let label = row![sign, label].spacing(6.0 * scale);
    button(label.align_y(Alignment::Center))
        .padding([8.0 * scale, 10.0 * scale])
        .style(theme::button_menu_item)
}

/// Helper function to create a control button with icon
fn icon_button(
    icon: Icon,
    message: Option<PlayerMessage>,
    scale: f32,
) -> Element<'static, PlayerMessage, Theme, iced::Renderer> {
    let label = match icon {
        Icon::ArrowLeft => "Back",
        Icon::House => "Home",
        Icon::Maximize2 => "Fullscreen (F)",
        Icon::Minimize2 => "Leave fullscreen (F)",
        Icon::Rewind => "Seek back (Left)",
        Icon::FastForward => "Seek forward (Right)",
        Icon::Square => "Stop and return",
        Icon::VolumeX => "Unmute (M)",
        Icon::Volume2 => "Mute (M)",
        Icon::Info => "About this playback",
        Icon::Settings => "Player settings",
        Icon::Cast => "Playback devices",
        Icon::ListVideo => "Channel lineup",
        _ => "Player control",
    };
    labelled_icon_button(icon, message, scale, label)
}

fn labelled_icon_button(
    icon: Icon,
    message: Option<PlayerMessage>,
    scale: f32,
    label: impl Into<Cow<'static, str>>,
) -> Element<'static, PlayerMessage, Theme, iced::Renderer> {
    // There is no room above the header, where the words would cover the sign.
    let side = match icon {
        Icon::ArrowLeft | Icon::House | Icon::Maximize2 | Icon::Minimize2 => {
            tooltip::Position::Bottom
        }
        _ => tooltip::Position::Top,
    };
    let sign = container(icon_text(icon).size(20.0 * scale));
    let control = button(sign.center(40. * scale))
        .style(theme::button_transparent)
        .on_press_maybe(message)
        .padding(0);
    hinted(control, label, side, scale)
}

/// Keep the seek thumb, hit area and rail weight consistent for rolling
/// time windows as well as the ordinary fixed-duration player.
pub fn seek_style(
    scale: f32,
) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |theme, status| scale_slider(theme::slider_seek(theme, status), scale)
}

fn scale_slider(mut style: slider::Style, scale: f32) -> slider::Style {
    style.rail.width *= scale;
    if let slider::HandleShape::Rectangle { width, .. } =
        &mut style.handle.shape
    {
        *width = (f32::from(*width) * scale).round() as u16;
    }
    style
}

// Reserve the third line for overflow detection. Use shaped cluster boundaries
// so accents and joined glyphs survive truncation at the end of the second.
fn fit_title(value: &str, width: f32, size: f32, font: iced::Font) -> String {
    use iced::advanced::{
        graphics::text::Paragraph,
        text::{LineHeight, Paragraph as _, Text},
    };
    let value = value.replace(['\r', '\n'], " ");
    let spec = Text {
        content: value.as_str(),
        bounds: iced::Size::new(width, 3. * size * 1.2),
        font,
        size: size.into(),
        line_height: LineHeight::Relative(1.2),
        align_x: Default::default(),
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::WordOrGlyph,
    };
    let layout = Paragraph::with_text(spec);
    let mut lines = layout.buffer().layout_runs();
    let Some(second) = lines.nth(1) else {
        return value;
    };
    if lines.next().is_none() {
        return value;
    }
    let mut end = second
        .glyphs
        .iter()
        .map(|g| g.end)
        .max()
        .unwrap_or_default();
    while end > 0 {
        let head = value[..end].trim_end_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, '·' | '–' | '—' | '|' | ':')
        });
        let candidate = format!("{head}…");
        let test = Paragraph::with_text(spec.with_content(candidate.as_str()));
        if test.buffer().layout_runs().nth(2).is_none() {
            return candidate;
        }
        end = second
            .glyphs
            .iter()
            .map(|g| g.start)
            .filter(|&i| i < head.len())
            .max()
            .unwrap_or_default();
    }
    "…".into()
}

fn playback_title(
    title: &str,
    width: f32,
    scale: f32,
) -> Element<'_, PlayerMessage> {
    let size = 18. * scale;
    if width < size * 1.2 {
        return Space::new().into();
    }
    // A time or volume update should not reshape an unchanged title.
    iced::widget::lazy(
        (title, width.to_bits(), size.to_bits()),
        move |(label, ..)| {
            container(
                text(fit_title(label, width, size, STRONG))
                    .font(STRONG)
                    .shaping(text::Shaping::Advanced)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .align_x(Alignment::Center)
                    .line_height(iced::advanced::text::LineHeight::Relative(
                        1.2,
                    ))
                    .size(size)
                    .color(iced::Color::WHITE),
            )
            .max_width(width)
        },
    )
    .into()
}

impl PlayerDomainState {
    /// Ordinary overlay chrome uses explicit app scale; video bounds remain native.
    pub fn build_controls(&self, width: f32) -> Element<'_, PlayerMessage> {
        iced::widget::responsive(move |bounds| {
            self.controls_overlay(
                iced::Size::new(width.min(bounds.width), bounds.height),
                1.,
                Transport::Local,
                std::convert::identity,
                None,
            )
        })
        .into()
    }

    /// The ordinary transport and its optional, fixed-height row of shell actions.
    pub fn controls_overlay<'a, M: Clone + 'a>(
        &'a self,
        bounds: iced::Size,
        scale: f32,
        controls: Transport,
        emit: fn(PlayerMessage) -> M,
        actions: Option<Element<'a, M>>,
    ) -> Element<'a, M> {
        // Never strip periods from a title supplied by the library or source.
        let title = self
            .named_title()
            .or_else(|| {
                let name = self.current_media.as_ref()?.filename.as_str();
                Some(
                    name.rsplit_once('.')
                        .filter(|(stem, ext)| {
                            !stem.is_empty()
                                && [
                                    "mp4", "mkv", "webm", "mov", "avi", "m4v",
                                    "mpeg", "ts", "m2ts",
                                ]
                                .iter()
                                .any(|known| ext.eq_ignore_ascii_case(known))
                        })
                        .map_or(name, |(stem, _)| stem),
                )
            })
            .unwrap_or("Now playing");
        // Preserve control sizes when the user raises the UI scale. In a
        // short viewport the soft edges take less room, leaving three rows
        // for the transport, volume and timing controls when necessary.
        let short = bounds.height < 390. * scale;
        let inset = if short {
            14.
        } else {
            player_controls::CONTROL_BUTTONS_PADDING
        } * scale;
        let available = (bounds.width - 2. * inset).max(0.);
        // Keep the title centered when possible. At the minimum window
        // width the fullscreen button can give up its empty leading space.
        let gap = 10. * scale;
        let end_width = 90. * scale;
        let fullscreen_width = 40. * scale;
        let badge = if self.is_hdr() { 56. * scale } else { 0. };
        let room = available - end_width - 2. * gap - badge;
        let right_width =
            (room - 80. * scale).clamp(fullscreen_width, end_width);
        let stacked = room - right_width < 70. * scale;
        let title_width = if stacked {
            available - badge
        } else {
            room - right_width
        };

        let navigation = row![
            icon_button(
                Icon::ArrowLeft,
                Some(PlayerMessage::NavigateBack),
                scale
            ),
            Space::new().width(6. * scale),
            icon_button(Icon::House, Some(PlayerMessage::NavigateHome), scale),
        ]
        .align_y(Alignment::Center);
        let fullscreen = icon_button(
            if self.is_fullscreen {
                Icon::Minimize2
            } else {
                Icon::Maximize2
            },
            Some(PlayerMessage::ToggleFullscreen),
            scale,
        );
        let mut title_line = row![playback_title(title, title_width, scale)]
            .spacing(gap)
            .align_y(Alignment::Center);
        if self.is_hdr() {
            title_line = title_line.push(
                container(text("HDR").size(12. * scale).color([1., 0.8, 0.]))
                    .padding([2. * scale, 6. * scale])
                    .style(theme::container_hdr_badge),
            );
        }
        let heading = container(title_line).center_x(Length::Fill);
        let header: Element<'_, PlayerMessage> = if stacked {
            column![
                row![navigation, Space::new().width(Length::Fill), fullscreen]
                    .align_y(Alignment::Center),
                heading,
            ]
            .spacing(4. * scale)
            .into()
        } else {
            row![
                navigation.width(end_width),
                heading,
                container(fullscreen)
                    .width(right_width)
                    .align_x(Alignment::End)
            ]
            .spacing(gap)
            .align_y(Alignment::Center)
            .into()
        };
        let note = self.film_note();
        let note_height = note.map_or(0., |_| NOTE_HEIGHT);
        let header = column![header].push(note.map(|note| {
            container(film_note(note, 13. * scale))
                .center_x(Length::Fill)
                .align_bottom(NOTE_HEIGHT * scale)
        }));
        // At large text sizes a second action row can occupy the narrow
        // gap above the seek bar. Keep the cue in the same scrolling
        // layout so neither button can cover the other.
        let cue = if actions.is_some()
            && controls == Transport::Local
            && self.story.replay.is_none()
        {
            self.cue_overlay(bounds, scale, true)
        } else {
            None
        };
        let cue_height = if cue.is_some() { 54. * scale } else { 0. };
        let header = header.push(cue);
        let title_inset =
            inset.min(((bounds.width - 126. * scale) / 2.).max(0.));
        let seek_gap = player_controls::SEEK_BAR_SPACING * scale;
        let (panel, panel_height) =
            self.build_film_panel(available, scale).unzip();
        let panel_height = panel_height.map_or(0., |height| height + seek_gap);
        // The live shell owns a rolling seek range. A decoder can report
        // zero duration or only the tail since the most recent seek.
        let broadcast =
            matches!(self.untitled, Some(crate::state::Untitled::Broadcast(_)));
        let mut lower = column![].push(panel);
        if !broadcast {
            lower = lower.push(self.build_seek_bar(scale, controls));
        }
        if !broadcast && !controls.can_seek(self) {
            let hint = if let Some(hint) = controls.hint() {
                hint
            } else if self.channel_suspended {
                "Playback paused while the channel updates."
            } else {
                "Seeking is unavailable for this title."
            };
            lower = lower.push(
                container(
                    text(hint).size(14. * scale).style(theme::text_bright),
                )
                .padding(iced::Padding::ZERO.top(4. * scale)),
            );
        }
        // One gradient per edge avoids a visible seam between the bar
        // and its fade when the display scale puts the join between pixels.
        let (buttons, button_height) =
            self.build_control_buttons(available, scale, controls);
        let mut transport_height = panel_height + button_height + inset;
        if !broadcast {
            transport_height +=
                seek_gap + player_controls::SEEK_BAR_HIT_ZONE_HEIGHT * scale;
        }
        let top = player_controls::TOP_BAR_PADDING * scale;
        let title_height = top
            + (if stacked { 88. } else { 44. } + note_height) * scale
            + cue_height;
        // Use the same button and title heights as the transport, including
        // the extra rows for Restore, the clock and separate volume controls.
        // In a short viewport give up the fades before asking for a scroll.
        let mut fade = if short { 20. } else { 72. } * scale;
        let mut min_height = (if bounds.width < 390. * scale {
            400.
        } else {
            320.
        } + note_height)
            * scale
            + panel_height;
        if let Some(row) = &actions {
            let height = match row.as_widget().size().height {
                Length::Fixed(height) => height,
                _ => 72. * scale,
            };
            transport_height += height + seek_gap;
            let needed = title_height + transport_height + 2. * scale;
            if bounds.width >= 390. * scale && controls.can_seek(self) {
                min_height = needed;
            } else {
                min_height = min_height.max(needed);
            }
            fade = fade.min(((bounds.height - needed) / 2.).max(1.));
        }
        let header: Element<'_, PlayerMessage> = container(header)
            .padding(
                iced::Padding::ZERO
                    .left(title_inset)
                    .right(title_inset)
                    .top(top)
                    .bottom(fade),
            )
            .width(Length::Fill)
            .style(move |_| {
                theme::title_shade(title_height / (title_height + fade))
            })
            .into();
        let rail: Element<'_, PlayerMessage> = container(
            lower.push(buttons).spacing(seek_gap).width(Length::Fill),
        )
        .padding([0., inset])
        .into();
        let rail = rail.map(emit);
        let lower = match actions {
            Some(row) => column![row, rail].spacing(seek_gap).into(),
            None => rail,
        };
        let controls = column![
            header.map(emit),
            Space::new().height(Length::Fill),
            // Buttons wrap to two or three lines. Keep any extra actions
            // directly above the seek bar, even at large text sizes.
            container(lower)
                .padding(iced::Padding::ZERO.bottom(inset).top(fade))
                .width(Length::Fill)
                .style(move |_| theme::transport_shade(
                    fade / (fade + transport_height)
                )),
        ];
        if bounds.height < min_height {
            scrollable(controls)
                .height(Length::Fill)
                .style(theme::scrollable_dark)
                .into()
        } else {
            controls.into()
        }
    }

    /// The sources above the qualities, and how high that is.
    fn build_film_panel(
        &self,
        width: f32,
        scale: f32,
    ) -> Option<(Element<'_, PlayerMessage, Theme>, f32)> {
        if !self.chooses_film() {
            return None;
        }
        let (mut panel, mut height) = (column![], 0.);
        let sources = self.sources();
        if !sources.is_empty() {
            // More of them scroll, so that the film stays in sight.
            let seen = sources.len().min(4) as f32;
            let seen = (SOURCE_HEIGHT * seen * scale).ceil();
            let list = scrollable(source_list(&sources, false, None, scale))
                .style(theme::scrollable_dark)
                .width(width.min(SOURCE_WIDTH * scale))
                .height(seen);
            panel = panel
                .push(source_heading("Source".into(), scale))
                .push(list);
            height += SOURCE_HEADING * scale + seen;
        }
        if let Some(film) = self.quality_scale() {
            height += SCALE_HEIGHT * scale;
            panel = panel.push(quality_scale(&film, false, None, width, scale));
        }
        let panel = playback_part(panel, PlayerMessage::ToggleQualityScale);
        Some((panel, height))
    }

    /// Let the native widget own hit testing and drag coordinates, so seeking
    /// follows the actual laid-out bar at every viewport and application scale.
    fn build_seek_bar(
        &self,
        scale: f32,
        controls: Transport,
    ) -> Element<'_, PlayerMessage, Theme> {
        let duration = self
            .source_duration
            .unwrap_or(self.last_valid_duration)
            .max(0.0);
        if duration.is_finite() && duration > 0.0 && !controls.can_seek(self) {
            let fraction =
                (self.last_valid_position / duration).clamp(0., 1.) as f32;
            return progress_bar(0.0..=1.0, fraction)
                .girth(4. * scale)
                .style(theme::progress)
                .into();
        }
        if !duration.is_finite() || duration <= 0.0 {
            let rail = progress_bar(0.0..=1.0, 0.0)
                .girth(4.0 * scale)
                .style(theme::progress);
            return container(rail).padding([13.0 * scale, 0.0]).into();
        }
        slider(
            0.0..=duration,
            self.last_valid_position.clamp(0.0, duration),
            PlayerMessage::Seek,
        )
        .step(0.1)
        .height(player_controls::SEEK_BAR_HIT_ZONE_HEIGHT * scale)
        .on_release(PlayerMessage::SeekRelease)
        .style(seek_style(scale))
        .into()
    }

    /// Reusable bounded queue panel; native shells retain focus/scroll ownership.
    pub fn queue_panel(&self, scale: f32) -> Element<'_, PlayerMessage, Theme> {
        if let Some(token) = self.reviewing_lineup_end() {
            let actions = row![
                panel_button("Cancel", scale)
                    .padding([10. * scale, 18. * scale])
                    .on_press(PlayerMessage::CancelLineupEnd(token)),
                panel_button("Skip last title", scale)
                    .style(theme::button_play)
                    .padding([10. * scale, 18. * scale])
                    .on_press(PlayerMessage::FinishLineup(token)),
            ]
            .spacing(10. * scale)
            .wrap();
            let question = column![
                text("Skip the last title?").size(24. * scale),
                text("Skipping ends this lineup without marking the title as watched.").size(17. * scale).style(theme::text_muted),
                actions
            ].spacing(16. * scale);
            return container(
                scrollable(question).style(theme::scrollable_dark),
            )
            .padding(20. * scale)
            .width(Length::Fixed(520. * scale))
            .height(Length::Fill)
            .style(theme::container_settings_panel)
            .into();
        }
        let next_turn = self.skip_turn_id().map(|id| {
            panel_button("Next turn", scale)
                .on_press(PlayerMessage::SkipChannelTurn(id))
        });
        let skip_last = self.last_title_id().map(|id| {
            panel_button("Skip last title", scale)
                .on_press(PlayerMessage::ReviewLineupEnd(id))
        });
        let close = panel_helper(Icon::X, "Close", scale)
            .on_press(PlayerMessage::ToggleQueue);
        let mut content = column![
            row![
                text(
                    self.queue
                        .as_ref()
                        .map(|queue| queue.facts.title.clone())
                        .unwrap_or_else(|| "Play queue".into())
                )
                .size(24.0 * scale)
                .width(Length::Fill),
                next_turn,
                skip_last,
                close
            ]
            .spacing(8.0 * scale)
            .align_y(Alignment::Center)
        ]
        .spacing(12.0 * scale);
        if self.skip_turn_id().is_some() {
            content = content.push(
                text("Next turn saves the rest of this turn for later.")
                    .size(14. * scale),
            );
        }
        if let Some(queue) = &self.queue {
            let mut entries = column![].spacing(4.0 * scale);
            let channel = queue.facts.source == QueueSource::Channel;
            // Keep the current programme in sight on open. Preserve the
            // canonical order and row numbers, including earlier titles.
            let first = if channel {
                queue
                    .entries
                    .iter()
                    .position(|e| e.is_current)
                    .unwrap_or_default()
            } else {
                0
            };
            for index in (first..queue.entries.len()).chain(0..first) {
                let row = &queue.entries[index];
                if channel {
                    entries = entries.push(lineup_entry(
                        row,
                        queue
                            .offset
                            .saturating_add(index as u32)
                            .saturating_add(1),
                        queue.facts.channel_next_turn || matches!(&self.identified_playback,
                            Some(crate::channel_mode::IdentifiedPlaybackBinding::PersonalChannel(_))),
                        scale,
                    ));
                    continue;
                }
                let mut details = column![
                    text(row.item.subtitle.clone()).size(13.0 * scale),
                    text(row.item.title.clone()).size(18.0 * scale),
                    text(row.status_label.clone()).size(13.0 * scale),
                ]
                .spacing(4.0 * scale)
                .width(Length::Fill);
                if row.is_current
                    && let Some(progress) = row.progress_bp
                {
                    details = details.push(
                        progress_bar(0.0..=10_000.0, progress as f32)
                            .girth(3.0 * scale)
                            .style(theme::progress),
                    );
                }
                entries = entries.push(
                    button(details)
                        .on_press_maybe((!row.locked).then(|| {
                            PlayerMessage::QueueJump(
                                row.item.key.clone(),
                                self.playback_attempt,
                            )
                        }))
                        .style(if row.is_current {
                            theme::button_player_active
                        } else {
                            theme::button_menu_item
                        })
                        .padding(12.0 * scale)
                        .width(Length::Fill),
                );
            }
            content = content.push(
                scrollable(entries)
                    .height(Length::Fill)
                    .style(theme::scrollable_dark),
            );
            let page = PlayerMessage::QueuePage;
            let first = queue.offset;
            let end = first + queue.entries.len() as u32;
            let earlier = (first > 0).then(|| page(first.saturating_sub(256)));
            let later =
                (end < queue.facts.total_entries).then(|| page(first + 256));
            if earlier.is_some() || later.is_some() {
                content = content.push(row![
                    panel_helper(Icon::ArrowLeft, "Earlier", scale)
                        .on_press_maybe(earlier),
                    Space::new().width(Length::Fill),
                    panel_helper(Icon::ArrowRight, "Later", scale)
                        .on_press_maybe(later),
                ]);
            }
        }
        container(content)
            .padding(20.0 * scale)
            .width(Length::Fixed(520.0 * scale))
            .height(Length::Fill)
            .style(theme::container_settings_panel)
            .into()
    }

    /// Return the controls and the height to shade below the timeline.
    /// Additional wrapping in very narrow windows only extends the shade.
    fn build_control_buttons(
        &self,
        width: f32,
        scale: f32,
        controls: Transport,
    ) -> (Element<'_, PlayerMessage, Theme>, f32) {
        let time = text(
            if matches!(
                self.untitled,
                Some(crate::state::Untitled::Broadcast(_))
            ) {
                String::new()
            } else if self.last_valid_duration > 0.0 {
                format!(
                    "{} / {}",
                    super::view::format_time(self.last_valid_position),
                    super::view::format_time(self.last_valid_duration)
                )
            } else {
                format!(
                    "{} / --:--",
                    super::view::format_time(self.last_valid_position)
                )
            },
        )
        .size(14.0 * scale)
        .color(iced::Color::WHITE);
        // Match the server-backed action. Older rotations advance a whole turn.
        let channel = self
            .queue
            .as_ref()
            .filter(|queue| queue.facts.source == QueueSource::Channel);
        // A movie also has a queue containing its one current entry.
        // Keep that entry accessible without disabled episode arrows.
        let neighbors = match controls {
            Transport::Local => self
                .queue
                .as_ref()
                .is_some_and(|q| q.facts.source != QueueSource::OneOff),
            _ => controls.can_previous(self) || controls.can_next(self),
        };
        // The arrows of an episode stay in place while its series loads.
        let episode = |label: &str| match self.series_episodes {
            SeriesEpisodes::Known => label.to_owned(),
            SeriesEpisodes::Loading => "Loading episodes…".to_owned(),
            SeriesEpisodes::Failed => {
                "The other episodes did not load".to_owned()
            }
        };
        let play_size = player_controls::CONTROL_BUTTONS_HEIGHT * scale;
        let navigation = self.story.available
            && self.story.tools
            && controls == Transport::Local;
        let compact = width < 542. * scale;
        let tight = width < 459. * scale;
        let side_width = if tight {
            60.
        } else if compact {
            108.
        } else {
            138.
        };
        let shortcut = |exchange: bool| -> Element<'_, PlayerMessage> {
            if !navigation {
                return Space::new().into();
            }
            let (action, icon, label, tip) = if exchange {
                (
                    StoryAction::Exchange,
                    Icon::RotateCcw,
                    if tight { "CC" } else { "Replay · CC" },
                    "Replay the last exchange with temporary captions (Shift + R)",
                )
            } else {
                (
                    StoryAction::Open,
                    Icon::Clapperboard,
                    "Story",
                    "Story menu (R)",
                )
            };
            let why = exchange
                .then(|| self.story.disabled_reason(&action))
                .flatten();
            let mut content =
                row![].spacing(6. * scale).align_y(Alignment::Center);
            if !compact || tight && exchange {
                content = content.push(icon_text(icon).size(17. * scale));
            }
            content = content.push(text(label).font(MEDIUM).size(14. * scale));
            // A disabled button should explain itself without sending the
            // same press through to the video's play/pause surface.
            let control = button(container(content).center_y(40. * scale))
                .on_press_maybe(
                    why.is_none().then_some(PlayerMessage::Story(action)),
                )
                .style(theme::button_transparent)
                .padding([0., 7. * scale]);
            hinted(
                iced::widget::opaque(control),
                why.unwrap_or(tip),
                tooltip::Position::Top,
                scale,
            )
        };
        // Keep the familiar transport centered even when tools become
        // available a moment after the first frame.
        let mut transport = row![];
        if navigation {
            transport = transport.push(
                container(shortcut(true))
                    .width(side_width * scale)
                    .align_x(Alignment::End),
            );
        }
        let middle = row![
            if neighbors {
                labelled_icon_button(
                    Icon::SkipBack,
                    controls
                        .can_previous(self)
                        .then_some(PlayerMessage::PreviousEpisode),
                    scale,
                    channel.map_or_else(
                        || {
                            if controls == Transport::Local {
                                episode("Previous episode")
                            } else {
                                "Previous title".to_owned()
                            }
                        },
                        |queue| {
                            if queue.can_previous {
                                queue.previous_label.clone()
                            } else {
                                "Previous title unavailable".to_owned()
                            }
                        },
                    ),
                )
            } else {
                Space::new().into()
            },
            icon_button(
                Icon::Rewind,
                controls
                    .can_seek(self)
                    .then_some(PlayerMessage::SeekRelative(
                        -self.seek_amounts.backward_coarse
                    )),
                scale
            ),
            hinted(
                button(
                    container(
                        text(if self.is_playing() {
                            Icon::Pause.unicode()
                        } else {
                            Icon::Play.unicode()
                        })
                        .font(lucide_font())
                        .size(24.0 * scale)
                    )
                    .center(play_size)
                )
                .on_press_maybe(
                    controls.can_play().then_some(PlayerMessage::PlayPause)
                )
                // Its color is for what can be pressed. The status cannot tell:
                // a button that was just built counts as disabled.
                .style(if controls.can_play() {
                    theme::button_play
                } else {
                    theme::button_raised
                })
                .padding(0),
                if let Some(hint) = controls.hint() {
                    hint
                } else if self.is_playing() {
                    "Pause (Space)"
                } else {
                    "Play (Space)"
                },
                tooltip::Position::Top,
                scale,
            ),
            icon_button(
                Icon::FastForward,
                controls
                    .can_seek(self)
                    .then_some(PlayerMessage::SeekRelative(
                        self.seek_amounts.forward_coarse
                    )),
                scale
            ),
            if neighbors {
                labelled_icon_button(
                    Icon::SkipForward,
                    controls
                        .can_next(self)
                        .then_some(PlayerMessage::NextEpisode),
                    scale,
                    channel.map_or_else(
                        || {
                            if controls == Transport::Local {
                                episode("Next episode")
                            } else {
                                "Next title".to_owned()
                            }
                        },
                        |queue| {
                            queue
                                .next_disabled_reason
                                .clone()
                                .unwrap_or_else(|| queue.next_label.clone())
                        },
                    ),
                )
            } else {
                Space::new().into()
            },
        ]
        .spacing(6.0 * scale)
        .align_y(Alignment::Center);
        transport = transport.push(middle);
        if navigation {
            transport = transport
                .push(container(shortcut(false)).width(side_width * scale));
        }
        let transport =
            transport.spacing(6. * scale).align_y(Alignment::Center);
        let volume = slider(0.0..=1.0, self.volume, PlayerMessage::SetVolume)
            .step(0.01)
            .width(Length::Fixed(if width < 1_020.0 * scale {
                60.0 * scale
            } else {
                80.0 * scale
            }))
            .height(player_controls::VOLUME_BAR_HIT_ZONE_HEIGHT * scale)
            .style(move |theme, status| {
                scale_slider(theme::slider_volume(theme, status), scale)
            });
        let shown = self.show_quality_scale;
        let quality = self.film_choice().map(|label| {
            hinted(
                button(
                    container(icon_text(Icon::Gauge).size(20. * scale))
                        .center(40. * scale),
                )
                .on_press(PlayerMessage::ToggleQualityScale)
                .style(move |theme, status| {
                    let mut style = theme::button_transparent(theme, status);
                    if shown {
                        style.text_color = theme::accent();
                    }
                    style
                })
                .padding(0),
                label,
                tooltip::Position::Top,
                scale,
            )
        });
        let about = self.has_film_details().then(|| {
            icon_button(
                Icon::Info,
                Some(PlayerMessage::ToggleFilmDetails),
                scale,
            )
        });
        // The widths below count one of the two icons.
        let more = match (&quality, &about) {
            (Some(_), Some(_)) => 46.,
            (None, None) => -46.,
            _ => 0.,
        };
        let options = row![
            if matches!(
                self.untitled,
                Some(crate::state::Untitled::Broadcast(_))
            ) {
                None
            } else {
                Some(icon_button(
                    Icon::Cast,
                    Some(PlayerMessage::OpenOutputPicker),
                    scale,
                ))
            },
            if let Some(queue) = &self.queue {
                let hint = match queue.facts.source {
                    QueueSource::OneOff => "Now playing".to_owned(),
                    QueueSource::Series => queue.up_next_label.clone(),
                    QueueSource::Channel => "Channel lineup".to_owned(),
                };
                labelled_icon_button(
                    Icon::ListVideo,
                    Some(PlayerMessage::ToggleQueue),
                    scale,
                    hint,
                )
            } else {
                Space::new().into()
            },
            icon_button(
                if self.is_muted {
                    Icon::VolumeX
                } else {
                    Icon::Volume2
                },
                Some(PlayerMessage::ToggleMute),
                scale
            ),
            volume,
            Space::new().width(6. * scale),
            hinted(
                button(
                    container(icon_text(Icon::MessageSquare).size(20. * scale))
                        .center(40. * scale)
                )
                .on_press_maybe(
                    (!self.available_subtitle_tracks.is_empty())
                        .then_some(PlayerMessage::ToggleSubtitleMenu)
                )
                .style(
                    if self.subtitles_enabled
                        && !self.available_subtitle_tracks.is_empty()
                    {
                        theme::button_player_active
                    } else {
                        theme::button_transparent
                    }
                )
                .padding(0),
                if self.available_subtitle_tracks.is_empty() {
                    "No subtitles"
                } else {
                    "Subtitles (Shift+S)"
                },
                tooltip::Position::Top,
                scale,
            ),
        ]
        .push(quality)
        .push(about)
        .push((self.story.available && !navigation).then(|| {
            let word = container(text("Story").size(15.0 * scale));
            hinted(
                button(word.center_y(40.0 * scale))
                    .style(theme::button_transparent)
                    .on_press(PlayerMessage::Story(StoryAction::Open))
                    .padding([0.0, 8.0 * scale]),
                "Story replay (R)",
                tooltip::Position::Top,
                scale,
            )
        }))
        .push(icon_button(
            Icon::Settings,
            Some(PlayerMessage::ToggleSettings),
            scale,
        ))
        .spacing(6.0 * scale)
        .align_y(Alignment::Center);
        // At large UI scales the clock already has its own row. A fourth
        // row for Restore would scroll Stop and the clock below the film.
        let separate_clock = width < (580. + more) * scale;
        let mut restore = self
            .story
            .restore
            .as_deref()
            .filter(|_| navigation && !self.story.open)
            .map(|label| -> Element<'_, PlayerMessage> {
                // Allow for a full hh:mm:ss / hh:mm:ss clock on small screens.
                let compact = width < 470. * scale;
                let words = if compact { "Restore" } else { label };
                let button = button(
                    row![icon_text(Icon::Undo2), text(words).size(15. * scale)]
                        .spacing(8. * scale)
                        .align_y(Alignment::Center),
                )
                .style(theme::button_raised)
                .padding([7. * scale, 13. * scale])
                .on_press(PlayerMessage::Story(StoryAction::Restore));
                if compact {
                    hinted(
                        button,
                        label.to_owned(),
                        tooltip::Position::Top,
                        scale,
                    )
                } else {
                    button.into()
                }
            });
        let mut timing = row![
            icon_button(Icon::Square, Some(PlayerMessage::Stop), scale),
            time
        ]
        .spacing(6. * scale)
        .align_y(Alignment::Center);
        if separate_clock && let Some(button) = restore.take() {
            timing = timing.push(Space::new().width(6. * scale)).push(button);
        }
        // Give timing and options equal space either side of Play.
        let single_row = 2. * more
            + if navigation {
                2. * side_width + 12.
            } else if self.story.available {
                140.
            } else {
                0.
            }
            + if neighbors {
                1020.
            } else if self.queue.is_some() {
                900.
            } else {
                860.
            };
        let mut height = play_size;
        let buttons = if width < single_row * scale {
            height += (6. + 40.) * scale;
            let tools: Element<'_, PlayerMessage> = if separate_clock {
                height += (4. + 40.) * scale;
                column![
                    container(options.wrap()).center_x(Length::Fill),
                    container(timing).center_x(Length::Fill)
                ]
                .spacing(4. * scale)
                .into()
            } else {
                row![container(timing).width(Length::Fill), options]
                    .align_y(Alignment::Center)
                    .into()
            };
            column![container(transport.wrap()).center_x(Length::Fill), tools,]
                .spacing(6.0 * scale)
                .into()
        } else {
            row![
                container(timing).width(Length::Fill),
                transport,
                container(options)
                    .width(Length::Fill)
                    .align_x(Alignment::End),
            ]
            .spacing(12.0 * scale)
            .align_y(Alignment::Center)
            .into()
        };
        if let Some(restore) = restore {
            return (
                column![container(restore).center_x(Length::Fill), buttons]
                    .spacing(6. * scale)
                    .into(),
                height + 44. * scale,
            );
        }
        (buttons, height)
    }

    /// Build the settings panel content
    pub(crate) fn build_settings_panel_at_scale(
        &self,
        scale: f32,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
        let mut shortcuts =
            shortcuts(self.seek_controls_enabled(), self.story.available);
        if self.cues.visit.is_some() {
            shortcuts.insert(
                shortcuts.len().saturating_sub(1),
                ("J", "Skip or undo"),
            );
        }
        if self.story.tools && self.story.available {
            shortcuts.insert(
                shortcuts.len().saturating_sub(1),
                ("Shift + R", "Replay exchange · CC"),
            );
        }
        container(
            column![
                // Header
                row![
                    text("Player Settings")
                        .size(20.0 * scale)
                        .style(theme::text_bright),
                    Space::new().width(Length::Fill),
                    button(
                        text(Icon::X.unicode())
                            .font(lucide_font())
                            .size(20.0 * scale)
                    )
                    .on_press(PlayerMessage::ToggleSettings)
                    .style(theme::button_ghost)
                    .padding(4.0 * scale),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(10.0 * scale)),
                // Playback section
                text("Playback").size(15.0 * scale).style(theme::text_muted),
                Space::new().height(Length::Fixed(8.0 * scale)),
                // Playback speed
                row![
                    text("Speed:").size(14.0 * scale),
                    Space::new().width(Length::Fill),
                    playback_menu_picker(
                        pick_list(
                            &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0][..],
                            Some(self.playback_speed),
                            PlayerMessage::SetPlaybackSpeed
                        )
                        .width(Length::Fixed(100.0 * scale))
                        .text_size(14.0 * scale)
                        .padding(5.0 * scale)
                        .style(theme::pick_list_dark::<f64>)
                        .menu_style(theme::pick_list_menu)
                    ),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(10.0 * scale)),
                row![
                    text("Picture:").size(14.0 * scale),
                    Space::new().width(Length::Fill),
                    playback_menu_picker(
                        pick_list(
                            &FITS[..],
                            Some(Fit(self.content_fit)),
                            |fit| PlayerMessage::SetContentFit(fit.0)
                        )
                        .width(Length::Fixed(200.0 * scale))
                        .text_size(14.0 * scale)
                        .padding(5.0 * scale)
                        .style(theme::pick_list_dark::<Fit>)
                        .menu_style(theme::pick_list_menu)
                    ),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(15.0 * scale)),
                // Audio & Subtitles section
                text("Audio & Subtitles")
                    .size(15.0 * scale)
                    .style(theme::text_muted),
                Space::new().height(Length::Fixed(8.0 * scale)),
                // Audio track selection
                self.build_audio_track_selector(scale),
                Space::new().height(Length::Fixed(10.0 * scale)),
                // Subtitle controls
                self.build_subtitle_controls(scale),
                Space::new().height(Length::Fixed(10.0 * scale)),
                self.cues.settings(scale),
                // Chapters and editions exposed by the active backend
                self.build_media_structure_controls(scale),
                Space::new().height(Length::Fixed(10.0 * scale)),
                // Technical evidence stays available without displacing playback choices.
                button(
                    row![
                        text(if self.show_diagnostics {
                            "Hide playback diagnostics"
                        } else {
                            "Playback diagnostics"
                        })
                        .size(14.0 * scale),
                        Space::new().width(Length::Fill),
                        icon_text(if self.show_diagnostics {
                            Icon::ChevronUp
                        } else {
                            Icon::ChevronDown
                        }),
                    ]
                    .align_y(Alignment::Center)
                )
                .on_press(PlayerMessage::ToggleDiagnostics)
                .style(theme::button_ghost)
                .padding(6.0 * scale)
                .width(Length::Fill),
                if self.show_diagnostics {
                    self.build_playback_diagnostic_summary(scale)
                } else {
                    Space::new().height(0.0).into()
                },
                // HDR information
                if self.is_hdr() {
                    container(
                        column![
                            text("HDR Information")
                                .size(13.0 * scale)
                                .style(theme::text_muted),
                            Space::new().height(Length::Fixed(4.0 * scale)),
                            text("HDR content detected")
                                .size(11.0 * scale)
                                .style(theme::text_bright),
                            if let Some(media) = &self.current_media {
                                if let Some(metadata) =
                                    &media.media_file_metadata
                                {
                                    let mut metadata_column =
                                        column![].spacing(2.0 * scale);

                                    if let Some(bit_depth) = metadata.bit_depth
                                    {
                                        metadata_column = metadata_column.push(
                                            text(format!(
                                                "Bit depth: {}",
                                                bit_depth
                                            ))
                                            .size(11.0 * scale)
                                            .style(theme::text_dim),
                                        );
                                    }

                                    if let Some(color_transfer) =
                                        &metadata.color_transfer
                                    {
                                        metadata_column = metadata_column.push(
                                            text(format!(
                                                "Transfer: {}",
                                                color_transfer
                                            ))
                                            .size(11.0 * scale)
                                            .style(theme::text_dim),
                                        );
                                    }

                                    if let Some(color_primaries) =
                                        &metadata.color_primaries
                                    {
                                        metadata_column = metadata_column.push(
                                            text(format!(
                                                "Primaries: {}",
                                                color_primaries
                                            ))
                                            .size(11.0 * scale)
                                            .style(theme::text_dim),
                                        );
                                    }

                                    metadata_column
                                } else {
                                    column![]
                                }
                            } else {
                                column![]
                            },
                        ]
                        .spacing(2.0 * scale),
                    )
                    .width(Length::Fill)
                    .padding(6.0 * scale)
                    .style(theme::container_subtle)
                } else {
                    container(Space::new().height(0.0))
                },
                Space::new().height(Length::Fixed(10.0 * scale)),
                container(
                    column![
                        text("Shortcuts")
                            .size(13.0 * scale)
                            .style(theme::text_muted),
                        Space::new().height(Length::Fixed(4.0 * scale)),
                    ]
                    .extend(shortcuts.into_iter().map(|(key, does)| {
                        row![
                            text(key)
                                .size(11.0 * scale)
                                .width(80.0 * scale)
                                .style(theme::text_muted),
                            text(does)
                                .size(11.0 * scale)
                                .style(theme::text_dim),
                        ]
                        .into()
                    }))
                    .spacing(2.0 * scale)
                )
                .width(Length::Fill)
                .padding(6.0 * scale)
                .style(theme::container_subtle),
            ]
            .spacing(5.0 * scale)
            .padding(12.0 * scale),
        )
        .width(Length::Fixed(300.0 * scale))
        .height(Length::Shrink)
        .into()
    }

    /// Build a concise, redacted session summary. Hardware decoding and HDR
    /// are described only as configured policy or observed evidence.
    fn build_playback_diagnostic_summary(
        &self,
        scale: f32,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        let Some(diagnostics) = self.playback_diagnostics() else {
            return container(
                text("No active playback session")
                    .size(11.0 * scale)
                    .style(theme::text_dim),
            )
            .padding(6.0 * scale)
            .style(theme::container_subtle)
            .into();
        };
        let summary = diagnostics.summary();
        let mut details = column![
            text(summary.selected_backend)
                .size(11.0 * scale)
                .style(theme::text_bright),
            text(summary.presentation_mode)
                .size(11.0 * scale)
                .width(Length::Fill)
                .style(theme::text_dim),
            text(format!("HDR content: {}", summary.hdr_content_evidence))
                .size(11.0 * scale)
                .style(theme::text_dim),
            text(format!("HDR output: {}", summary.native_hdr_evidence))
                .size(11.0 * scale)
                .style(theme::text_dim),
            text(format!(
                "Hardware decoding: {}",
                summary.hardware_decode_expectation
            ))
            .size(11.0 * scale)
            .style(theme::text_dim),
            text(format!(
                "Active decoder: {}",
                summary.observed_hardware_decoder
            ))
            .size(11.0 * scale)
            .style(theme::text_dim),
        ]
        .spacing(2.0 * scale);

        let own = self.current_media.as_ref();
        if let Some(media) = own.filter(|_| self.plays_own_file()) {
            details = details.push(
                text(format!("File: {}", media.filename))
                    .size(11.0 * scale)
                    .width(Length::Fill)
                    .style(theme::text_dim),
            );
        }

        if let Some(reason) = summary.fallback_reason {
            details = details.push(
                text(format!("Video output: {reason}"))
                    .size(11.0 * scale)
                    .width(Length::Fill)
                    .style(theme::text_bright),
            );
        }

        container(details)
            .width(Length::Fill)
            .padding(6.0 * scale)
            .style(theme::container_subtle)
            .into()
    }

    /// Build audio track selector
    fn build_audio_track_selector(
        &self,
        scale: f32,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        if self.available_audio_tracks.is_empty() {
            text("No audio tracks available")
                .size(14.0 * scale)
                .style(theme::text_dim)
                .into()
        } else {
            column![
                text("Audio Track:").size(14.0 * scale),
                Space::new().width(Length::Fill),
                playback_menu_picker(
                    pick_list(
                        self.available_audio_tracks
                            .iter()
                            .map(|track| TrackOption {
                                id: track.id.clone(),
                                label: self.format_audio_track(&track.id),
                            })
                            .collect::<Vec<_>>(),
                        self.current_audio_track.as_ref().and_then(
                            |selected| {
                                self.available_audio_tracks
                                    .iter()
                                    .find(|track| &track.id == selected)
                                    .map(|track| TrackOption {
                                        id: track.id.clone(),
                                        label: self
                                            .format_audio_track(&track.id),
                                    })
                            }
                        ),
                        |track| PlayerMessage::AudioTrackSelected(track.id)
                    )
                    .width(Length::Fill)
                    .style(theme::pick_list_dark::<TrackOption>)
                    .menu_style(theme::pick_list_menu)
                    .text_size(14.0 * scale)
                    .padding(5.0 * scale)
                ),
            ]
            .align_x(Alignment::Start)
            .into()
        }
    }

    /// Build subtitle controls for settings panel
    fn build_subtitle_controls(
        &self,
        scale: f32,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        if self.available_subtitle_tracks.is_empty() {
            text("No subtitle tracks available")
                .size(14.0 * scale)
                .style(theme::text_dim)
                .into()
        } else {
            // Create options list with "Disabled" as first option
            let mut subtitle_options = vec![SubtitleOption::Disabled];
            for track in &self.available_subtitle_tracks {
                subtitle_options.push(SubtitleOption::Track(TrackOption {
                    id: track.id.clone(),
                    label: self.format_subtitle_track(&track.id),
                }));
            }

            // Determine current selection
            let current_selection = if !self.subtitles_enabled {
                Some(SubtitleOption::Disabled)
            } else {
                self.current_subtitle_track.as_ref().and_then(|selected| {
                    self.available_subtitle_tracks
                        .iter()
                        .find(|track| &track.id == selected)
                        .map(|track| {
                            SubtitleOption::Track(TrackOption {
                                id: track.id.clone(),
                                label: self.format_subtitle_track(&track.id),
                            })
                        })
                })
            };

            column![
                text("Subtitles:").size(14.0 * scale),
                Space::new().width(Length::Fill),
                playback_menu_picker(
                    pick_list(subtitle_options, current_selection, |option| {
                        match option {
                            SubtitleOption::Disabled => {
                                PlayerMessage::SubtitleTrackSelected(None)
                            }
                            SubtitleOption::Track(track) => {
                                PlayerMessage::SubtitleTrackSelected(Some(
                                    track.id,
                                ))
                            }
                        }
                    })
                    .width(Length::Fill)
                    .style(theme::pick_list_dark::<SubtitleOption>)
                    .menu_style(theme::pick_list_menu)
                    .text_size(14.0 * scale)
                    .padding(5.0 * scale)
                ),
            ]
            .align_x(Alignment::Start)
            .into()
        }
    }

    /// Build chapter and edition selectors when the active backend advertises
    /// the corresponding capability.
    fn build_media_structure_controls(
        &self,
        scale: f32,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        if matches!(
            self.playback_context,
            crate::channel_mode::PlaybackContext::Channel(_)
        ) {
            return Space::new().height(Length::Fixed(0.0)).into();
        }
        let Some(snapshot) = self.playback_snapshot() else {
            return Space::new().height(Length::Fixed(0.0)).into();
        };
        let show_chapters = snapshot.capabilities.chapter_selection
            && !snapshot.chapters.is_empty();
        let show_editions = snapshot.capabilities.edition_selection
            && snapshot.editions.len() > 1;
        if !show_chapters && !show_editions {
            return Space::new().height(Length::Fixed(0.0)).into();
        }

        let mut controls = column![
            text("Media Structure")
                .size(15.0 * scale)
                .style(theme::text_muted),
            Space::new().height(Length::Fixed(8.0 * scale)),
        ]
        .spacing(5.0 * scale);

        if show_chapters {
            let options = snapshot
                .chapters
                .iter()
                .enumerate()
                .map(|(index, chapter)| ChapterOption {
                    id: chapter.id.clone(),
                    label: format_chapter(chapter, index),
                })
                .collect::<Vec<_>>();
            let current_id = snapshot.current_chapter.as_ref().or_else(|| {
                chapter_at_position(&snapshot.chapters, snapshot.position)
                    .map(|chapter| &chapter.id)
            });
            let selected = current_id.and_then(|current| {
                options.iter().find(|option| &option.id == current).cloned()
            });
            controls = controls.push(
                column![
                    text("Chapter:").size(14.0 * scale),
                    Space::new().width(Length::Fill),
                    playback_menu_picker(
                        pick_list(options, selected, |option| {
                            PlayerMessage::ChapterSelected(option.id)
                        })
                        .width(Length::Fill)
                        .placeholder("Choose chapter")
                        .style(theme::pick_list_dark::<ChapterOption>)
                        .menu_style(theme::pick_list_menu)
                        .text_size(14.0 * scale)
                        .padding(5.0 * scale)
                    ),
                ]
                .align_x(Alignment::Start),
            );
        }

        if show_editions {
            let options = snapshot
                .editions
                .iter()
                .enumerate()
                .map(|(index, edition)| EditionOption {
                    id: edition.id.clone(),
                    label: format_edition(edition, index),
                })
                .collect::<Vec<_>>();
            let current_id = snapshot.current_edition.as_ref().or_else(|| {
                snapshot
                    .editions
                    .iter()
                    .find(|edition| edition.is_default)
                    .map(|edition| &edition.id)
            });
            let selected = current_id.and_then(|current| {
                options.iter().find(|option| &option.id == current).cloned()
            });
            controls = controls.push(
                column![
                    text("Edition:").size(14.0 * scale),
                    Space::new().width(Length::Fill),
                    playback_menu_picker(
                        pick_list(options, selected, |option| {
                            PlayerMessage::EditionSelected(option.id)
                        })
                        .width(Length::Fill)
                        .placeholder("Choose edition")
                        .style(theme::pick_list_dark::<EditionOption>)
                        .menu_style(theme::pick_list_menu)
                        .text_size(14.0 * scale)
                        .padding(5.0 * scale)
                    ),
                ]
                .align_x(Alignment::Start),
            );
        }

        controls.into()
    }

    /// Both layouts replace the ordinary controls and timeline during a
    /// replay. This strip leaves the picture visible even on short windows.
    pub fn story_strip(
        &self,
        scale: f32,
        focus: Option<usize>,
    ) -> Element<'_, PlayerMessage> {
        let Some(replay) = &self.story.replay else {
            return Space::new().into();
        };
        let remaining = replay.duration_ms.saturating_sub(replay.elapsed_ms);
        let seconds = remaining.div_ceil(1_000);
        let label = if self.story.exchange {
            if self.story.busy {
                "Starting captions…".into()
            } else {
                format!("Replay  ·  {} s left", seconds)
            }
        } else if self.story.shared {
            if replay.paused {
                "Waiting for all screens…".to_owned()
            } else {
                format!("Together  ·  {}:{:02}", seconds / 60, seconds % 60)
            }
        } else if let Some((base, total)) = self.story.edits.clock {
            let position = (base + replay.elapsed_ms) / 1000;
            let total = total.div_ceil(1000);
            format!(
                "Edit  ·  {}:{:02} / {}:{:02}",
                position / 60,
                position % 60,
                total / 60,
                total % 60
            )
        } else if let Some(origin) = replay.origin() {
            format!("{origin}  ·  {}:{:02} left", seconds / 60, seconds % 60)
        } else {
            format!(
                "Story  ·  {} {}  ·  {}:{:02}",
                replay.clips,
                if replay.clips == 1 { "scene" } else { "scenes" },
                seconds / 60,
                seconds % 60,
            )
        };
        let couch = focus.is_some();
        let font_size = (if couch { 17.0 } else { 14.0 }) * scale;
        let pad = (if couch { 9.0 } else { 6.0 }) * scale;
        let mut strip =
            row![text(label).size(font_size).color(theme::accent())]
                .spacing(pad)
                .align_y(Alignment::Center);
        if focus.is_none() {
            strip = strip.push(
                button(
                    text(if self.is_muted { "Unmute" } else { "Mute" })
                        .size(font_size),
                )
                .padding(pad)
                .style(theme::button_raised)
                .on_press(PlayerMessage::ToggleMute),
            );
        }
        for (i, (action, label)) in self.story.choices().into_iter().enumerate()
        {
            strip = strip.push(
                button(text(label).size(font_size))
                    .padding(pad)
                    .style(move |theme, status| {
                        let style = theme::button_raised(theme, status);
                        with_remote(style, focus == Some(i), scale)
                    })
                    .on_press(PlayerMessage::Story(action)),
            );
        }
        container(
            container(strip.wrap())
                .padding(pad + scale)
                .style(theme::container_settings_panel),
        )
        .center_x(Length::Fill)
        .height(Length::Fill)
        // The decoder draws its subtitle track at the foot of the picture.
        .align_y(Alignment::Start)
        .padding(pad + 2.0 * scale)
        .into()
    }

    /// What the server makes of the film that plays, and why.
    pub(crate) fn build_film_details_at_scale(
        &self,
        scale: f32,
    ) -> Element<'_, PlayerMessage, Theme> {
        let close = button(icon_text(Icon::X).size(16.0 * scale))
            .on_press(PlayerMessage::ToggleFilmDetails)
            .style(theme::button_ghost)
            .padding(2.0 * scale);
        container(
            row![film_details(self.film_details(), scale), close]
                .spacing(10.0 * scale)
                .padding(16.0 * scale),
        )
        .width(Length::Fixed(400.0 * scale))
        .into()
    }

    /// Build the subtitle menu popup
    pub(crate) fn build_subtitle_menu_at_scale(
        &self,
        scale: f32,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
        container(
            column![
                // Header
                row![
                    text("Subtitles")
                        .size(16.0 * scale)
                        .style(theme::text_bright),
                    Space::new().width(Length::Fill),
                    button(
                        text(Icon::X.unicode())
                            .font(lucide_font())
                            .size(16.0 * scale)
                    )
                    .on_press(PlayerMessage::ToggleSubtitleMenu)
                    .style(theme::button_ghost)
                    .padding(2.0 * scale),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(15.0 * scale)),
                // Disabled option
                button({
                    let check_icon: Element<PlayerMessage> = if !self
                        .subtitles_enabled
                    {
                        text(Icon::Check.unicode())
                            .font(lucide_font())
                            .size(14.0 * scale)
                            .into()
                    } else {
                        Space::new().width(Length::Fixed(14.0 * scale)).into()
                    };

                    row![
                        check_icon,
                        Space::new().width(Length::Fixed(8.0 * scale)),
                        text("Disabled").size(14.0 * scale),
                    ]
                    .align_y(Alignment::Center)
                })
                .on_press(PlayerMessage::SubtitleTrackSelected(None))
                .width(Length::Fill)
                .style(theme::button_menu_item)
                .padding([6.0 * scale, 10.0 * scale]),
                Space::new().height(Length::Fixed(5.0 * scale)),
                // All subtitle tracks (text + PGS bitmap)
                column(
                    self.available_subtitle_tracks
                        .iter()
                        .map(|track| {
                            let is_selected = self.subtitles_enabled
                                && self.current_subtitle_track.as_ref()
                                    == Some(&track.id);

                            button({
                                let check_icon: Element<PlayerMessage> =
                                    if is_selected {
                                        text(Icon::Check.unicode())
                                            .font(lucide_font())
                                            .size(14.0 * scale)
                                            .into()
                                    } else {
                                        Space::new()
                                            .width(Length::Fixed(14.0 * scale))
                                            .into()
                                    };

                                row![
                                    check_icon,
                                    Space::new()
                                        .width(Length::Fixed(8.0 * scale)),
                                    text(self.format_subtitle_track(&track.id))
                                        .size(14.0 * scale),
                                ]
                                .align_y(Alignment::Center)
                            })
                            .on_press(PlayerMessage::SubtitleTrackSelected(
                                Some(track.id.clone()),
                            ))
                            .width(Length::Fill)
                            .style(theme::button_menu_item)
                            .padding([6.0 * scale, 10.0 * scale])
                            .into()
                        })
                        .collect::<Vec<_>>()
                )
                .spacing(2.0 * scale),
            ]
            .spacing(5.0 * scale)
            .padding(15.0 * scale),
        )
        .width(Length::Fixed(280.0 * scale))
        .into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChapterOption {
    id: ChapterId,
    label: String,
}

impl std::fmt::Display for ChapterOption {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EditionOption {
    id: EditionId,
    label: String,
}

impl std::fmt::Display for EditionOption {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackOption {
    id: TrackId,
    label: String,
}
impl std::fmt::Display for TrackOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// How the picture lies in the player, as Player Settings says it.
#[derive(Clone, Copy, PartialEq)]
struct Fit(ContentFit);

const FITS: [Fit; 5] = [
    Fit(ContentFit::Contain),
    Fit(ContentFit::Cover),
    Fit(ContentFit::Fill),
    Fit(ContentFit::None),
    Fit(ContentFit::ScaleDown),
];

impl std::fmt::Display for Fit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            ContentFit::Contain => "Whole picture",
            // Cuts off the edges that do not fit in.
            ContentFit::Cover => "Fill the screen",
            ContentFit::Fill => "Stretch",
            ContentFit::None => "Original size",
            ContentFit::ScaleDown => "Original size or smaller",
        })
    }
}

// SubtitleOption for pick_list in settings
#[derive(Debug, Clone, PartialEq, Eq)]
enum SubtitleOption {
    Disabled,
    Track(TrackOption),
}

impl std::fmt::Display for SubtitleOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubtitleOption::Disabled => write!(f, "Disabled"),
            SubtitleOption::Track(track) => {
                write!(f, "{}", track.label)
            }
        }
    }
}
