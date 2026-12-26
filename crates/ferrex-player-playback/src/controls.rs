//! Playback control view helpers for the optional UI feature.
//!
//! Controls render playback buttons, seek bars, track menus, and related overlay
//! affordances using the state owned by this crate.

use super::film_panel::{
    NOTE_HEIGHT, SCALE_HEIGHT, film_details, film_note, quality_scale,
};
use super::theme;
use super::track_selection::{
    chapter_at_position, format_chapter, format_edition,
};
use super::view::{playback_menu_picker, playback_part};
use crate::{
    constants::player_controls,
    contract::{ChapterId, EditionId, TrackId},
    messages::PlayerMessage,
    state::PlayerDomainState,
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

/// Keep the player menu recognizable when switching from mouse to remote.
pub fn story_choice<'a>(
    action: &StoryAction,
    title: String,
    size: f32,
    single_line: bool,
) -> Element<'a, PlayerMessage> {
    let label = text(title).size(size);
    let label = if single_line {
        label.wrapping(iced::widget::text::Wrapping::None)
    } else {
        label
    };
    let icon = match action {
        StoryAction::Callback => Icon::Rewind,
        StoryAction::Recap => Icon::History,
        StoryAction::Thread => Icon::Waypoints,
        StoryAction::BrowseThreads => Icon::ListVideo,
        StoryAction::Edit(crate::story::EditAction::Open) => Icon::Clapperboard,
        StoryAction::Back => Icon::ArrowLeft,
        StoryAction::Disable => Icon::Settings,
        StoryAction::Enable => Icon::Play,
        _ => return label.into(),
    };
    row![icon_text(icon).size(size), label]
        .align_y(Alignment::Center)
        .spacing(size * 0.75)
        .into()
}

fn story_button(
    emphasis: bool,
    quiet: bool,
    status: button::Status,
) -> button::Style {
    use iced::Color;
    let ink = Color::from_rgb8(11, 21, 26);
    let background = match (emphasis, status) {
        (true, button::Status::Hovered) => theme::accent_hover(),
        (true, button::Status::Pressed) => Color::from_rgb8(104, 172, 175),
        (true, _) => theme::accent(),
        (_, button::Status::Hovered) => Color::from_rgb8(42, 65, 77),
        (_, button::Status::Pressed) => Color::from_rgb8(50, 79, 92),
        _ if quiet => Color::TRANSPARENT,
        _ => Color::from_rgb8(24, 40, 50),
    };
    button::Style {
        background: Some(background.into()),
        text_color: if emphasis {
            ink
        } else if quiet {
            Color::from_rgb8(191, 210, 218)
        } else {
            Color::WHITE
        },
        border: iced::Border::default().rounded(5),
        ..Default::default()
    }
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

/// Shared read-only row for the local player and a followed device.
pub fn lineup_entry<'a, Message: 'a>(
    entry: &QueueEntry,
    ordinal: u32,
    rotation: bool,
    scale: f32,
) -> Element<'a, Message, Theme> {
    use iced::{Border, Color};
    let muted = Color::from_rgb8(184, 201, 206);
    let current = entry.is_current;
    let accent = theme::accent();
    let mut caption = vec![lineup_status(entry, rotation).to_owned()];
    if !entry.item.subtitle.trim().is_empty() {
        caption.push(entry.item.subtitle.clone());
    }
    if current {
        caption.push(super::view::format_time(
            entry.item.position_ms as f64 / 1000.,
        ));
    }
    if let Some(ms) = entry.item.duration_ms {
        caption.push(super::view::format_time(ms as f64 / 1000.));
    }
    let mut details = column![
        text(entry.item.title.clone())
            .size(18. * scale)
            .color(Color::WHITE),
        text(caption.join("  ·  "))
            .size(14. * scale)
            .color(if current { accent } else { muted }),
    ]
    .spacing(5. * scale)
    .width(Length::Fill);
    if current && let Some(progress) = entry.progress_bp {
        details = details.push(
            progress_bar(0.0..=10_000.0, progress as f32).girth(3. * scale),
        );
    }
    container(
        row![
            text(format!("{ordinal:02}"))
                .size(15. * scale)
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
                Color::from_rgb8(31, 54, 60)
            } else {
                Color::from_rgb8(20, 35, 42)
            }
            .into(),
        ),
        border: Border {
            radius: (8. * scale).into(),
            width: if current { 1.5 * scale } else { 0. },
            color: accent,
        },
        ..Default::default()
    })
    .into()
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
    label: impl Into<std::borrow::Cow<'static, str>>,
) -> Element<'static, PlayerMessage, Theme, iced::Renderer> {
    let label: std::borrow::Cow<'static, str> = label.into();
    let btn: iced::widget::Button<
        'static,
        PlayerMessage,
        Theme,
        iced::Renderer,
    > = button(
        container(icon_text(icon).size(20.0 * scale)).center(40. * scale),
    )
    .style(
        theme::button_transparent
            as fn(&iced::Theme, button::Status) -> button::Style,
    );

    tooltip(
        btn.on_press_maybe(message).padding(0),
        text(label).size(16.0 * scale),
        tooltip::Position::Top,
    )
    .into()
}

fn scale_slider(mut style: slider::Style, scale: f32) -> slider::Style {
    style.rail.width *= scale;
    style.handle.border_width *= scale;
    style.rail.border.radius.top_left *= scale;
    style.rail.border.radius.top_right *= scale;
    style.rail.border.radius.bottom_left *= scale;
    style.rail.border.radius.bottom_right *= scale;
    if let slider::HandleShape::Circle { radius } = &mut style.handle.shape {
        *radius *= scale;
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
            let font = iced::Font {
                weight: iced::font::Weight::Semibold,
                ..iced::Font::with_name("Inter")
            };
            container(
                text(fit_title(label, width, size, font))
                    .font(font)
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
            )
        })
        .into()
    }
    pub fn build_settings_panel(&self) -> Element<'_, PlayerMessage> {
        container(self.build_settings_panel_at_scale(1.0))
            .style(theme::container_settings_panel)
            .into()
    }
    pub fn build_subtitle_menu(&self) -> Element<'_, PlayerMessage> {
        container(self.build_subtitle_menu_at_scale(1.0))
            .style(theme::container_subtitle_menu)
            .into()
    }

    /// Build the full controls overlay
    pub(crate) fn build_controls_at_scale(
        &self,
        bounds: iced::Size,
        scale: f32,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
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
        let fade = if short { 20. } else { 72. } * scale;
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
        let badge = if self.is_hdr_content { 56. * scale } else { 0. };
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
        if self.is_hdr_content {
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
        let title_inset =
            inset.min(((bounds.width - 126. * scale) / 2.).max(0.));
        let seek_gap = player_controls::SEEK_BAR_SPACING * scale;
        let qualities = self.build_quality_scale(available, scale);
        let qualities_height = qualities
            .as_ref()
            .map_or(0., |_| SCALE_HEIGHT * scale + seek_gap);
        let mut lower =
            column![].push(qualities).push(self.build_seek_bar(scale));
        if !self.seek_controls_enabled() {
            let hint = if self.channel_suspended {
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
            self.build_control_buttons(available, scale);
        let transport_height = qualities_height
            + button_height
            + inset
            + seek_gap
            + player_controls::SEEK_BAR_HIT_ZONE_HEIGHT * scale;
        let top = player_controls::TOP_BAR_PADDING * scale;
        let title_height =
            top + (if stacked { 88. } else { 44. } + note_height) * scale;
        let controls = column![
            container(header)
                .padding(
                    iced::Padding::ZERO
                        .left(title_inset)
                        .right(title_inset)
                        .top(top)
                        .bottom(fade)
                )
                .width(Length::Fill)
                .style(move |_| theme::title_shade(
                    title_height / (title_height + fade)
                )),
            Space::new().height(Length::Fill),
            // Bottom controls
            container(
                lower.push(buttons).spacing(seek_gap).width(Length::Fill)
            )
            .padding(
                iced::Padding::ZERO
                    .left(inset)
                    .right(inset)
                    .bottom(inset)
                    .top(fade)
            )
            .width(Length::Fill)
            .style(move |_| theme::transport_shade(
                fade / (fade + transport_height)
            )),
        ];
        controls.into()
    }

    fn build_quality_scale(
        &self,
        width: f32,
        scale: f32,
    ) -> Option<Element<'_, PlayerMessage, Theme>> {
        let film = self.open_quality_scale()?;
        Some(playback_part(
            quality_scale(&film, None, width, scale),
            PlayerMessage::ToggleQualityScale,
        ))
    }

    /// Let the native widget own hit testing and drag coordinates, so seeking
    /// follows the actual laid-out bar at every viewport and application scale.
    fn build_seek_bar(&self, scale: f32) -> Element<'_, PlayerMessage, Theme> {
        let duration = self
            .source_duration
            .unwrap_or(self.last_valid_duration)
            .max(0.0);
        if duration.is_finite()
            && duration > 0.0
            && !self.seek_controls_enabled()
        {
            let fraction =
                (self.last_valid_position / duration).clamp(0., 1.) as f32;
            return progress_bar(0.0..=1.0, fraction).girth(4. * scale).into();
        }
        if !duration.is_finite() || duration <= 0.0 {
            return container(Space::new().height(4.0 * scale))
                .width(Length::Fill)
                .style(|theme| {
                    theme::container_seek_bar_background(theme, false)
                })
                .padding([13.0 * scale, 0.0])
                .into();
        }
        slider(
            0.0..=duration,
            self.last_valid_position.clamp(0.0, duration),
            PlayerMessage::Seek,
        )
        .step(0.1)
        .height(player_controls::SEEK_BAR_HIT_ZONE_HEIGHT * scale)
        .on_release(PlayerMessage::SeekRelease)
        .style(move |theme, status| {
            scale_slider(theme::slider_seek(theme, status), scale)
        })
        .into()
    }

    /// Reusable bounded queue panel; native shells retain focus/scroll ownership.
    pub fn queue_panel(&self, scale: f32) -> Element<'_, PlayerMessage, Theme> {
        if let Some(token) = self.reviewing_lineup_end() {
            let actions = row![
                button(text("Cancel").size(16. * scale))
                    .padding([10. * scale, 18. * scale])
                    .on_press(PlayerMessage::CancelLineupEnd(token)),
                button(text("Skip last title").size(16. * scale))
                    .style(theme::button_player)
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
            return container(scrollable(question))
                .padding(20. * scale)
                .width(Length::Fixed(520. * scale))
                .height(Length::Fill)
                .style(theme::container_settings_panel)
                .into();
        }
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
                self.skip_turn_id().map(|id| button(text("Next turn"))
                    .on_press(PlayerMessage::SkipChannelTurn(id))),
                self.last_title_id().map(|id| button(
                    text("Skip last title").size(16. * scale)
                )
                .padding([8. * scale, 12. * scale])
                .style(theme::button_player)
                .on_press(PlayerMessage::ReviewLineupEnd(id))),
                button(text("Close")).on_press(PlayerMessage::ToggleQueue)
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
                            .girth(3.0 * scale),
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
                            theme::button_transparent
                        })
                        .padding(12.0 * scale)
                        .width(Length::Fill),
                );
            }
            content = content.push(scrollable(entries).height(Length::Fill));
            if queue.offset > 0
                || queue.offset + (queue.entries.len() as u32)
                    < queue.facts.total_entries
            {
                content = content.push(row![
                    button(text("Earlier")).on_press_maybe(
                        (queue.offset > 0).then(|| PlayerMessage::QueuePage(
                            queue.offset.saturating_sub(256)
                        ))
                    ),
                    Space::new().width(Length::Fill),
                    button(text("Later")).on_press_maybe(
                        (queue.offset + (queue.entries.len() as u32)
                            < queue.facts.total_entries)
                            .then(|| PlayerMessage::QueuePage(
                                queue.offset + 256
                            ))
                    ),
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
    ) -> (Element<'_, PlayerMessage, Theme>, f32) {
        let time = text(if self.last_valid_duration > 0.0 {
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
        })
        .size(14.0 * scale)
        .color(iced::Color::WHITE);
        // Match the server-backed action. Older rotations advance a whole turn.
        let channel = self
            .queue
            .as_ref()
            .filter(|queue| queue.facts.source == QueueSource::Channel);
        // A movie also has a queue containing its one current entry.
        // Keep that entry accessible without disabled episode arrows.
        let neighbors = self
            .queue
            .as_ref()
            .is_some_and(|q| q.facts.source != QueueSource::OneOff);
        let play_size = player_controls::CONTROL_BUTTONS_HEIGHT * scale;
        let transport = row![
            if neighbors {
                labelled_icon_button(
                    Icon::SkipBack,
                    self.queue
                        .as_ref()
                        .is_some_and(|queue| queue.can_previous)
                        .then_some(PlayerMessage::PreviousEpisode),
                    scale,
                    channel.map_or_else(
                        || "Previous episode".to_owned(),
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
                self.seek_controls_enabled().then_some(
                    PlayerMessage::SeekRelative(
                        -self.seek_amounts.backward_coarse
                    )
                ),
                scale
            ),
            tooltip(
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
                .on_press(PlayerMessage::PlayPause)
                .style(move |theme, status| {
                    let mut style = theme::button_play(theme, status);
                    style.border.radius = (play_size / 2.).into();
                    style
                })
                .padding(0),
                text(if self.is_playing() {
                    "Pause (Space)"
                } else {
                    "Play (Space)"
                })
                .size(16.0 * scale),
                tooltip::Position::Top,
            ),
            icon_button(
                Icon::FastForward,
                self.seek_controls_enabled().then_some(
                    PlayerMessage::SeekRelative(
                        self.seek_amounts.forward_coarse
                    )
                ),
                scale
            ),
            if neighbors {
                labelled_icon_button(
                    Icon::SkipForward,
                    self.queue
                        .as_ref()
                        .is_some_and(|queue| queue.can_next)
                        .then_some(PlayerMessage::NextEpisode),
                    scale,
                    channel.map_or_else(
                        || "Next episode".to_owned(),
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
        let volume = slider(0.0..=1.0, self.volume, PlayerMessage::SetVolume)
            .step(0.01)
            .width(Length::Fixed(if width < 1_020.0 * scale {
                60.0 * scale
            } else {
                80.0 * scale
            }))
            .height(22.0 * scale)
            .style(move |theme, status| {
                scale_slider(theme::slider_volume(theme, status), scale)
            });
        let shown = self.show_quality_scale;
        let quality = self.quality_scale().map(|_| {
            tooltip(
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
                text("Quality").size(16.0 * scale),
                tooltip::Position::Top,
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
            icon_button(
                Icon::Cast,
                Some(PlayerMessage::OpenOutputPicker),
                scale
            ),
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
            tooltip(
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
                text(if self.available_subtitle_tracks.is_empty() {
                    "No subtitles"
                } else {
                    "Subtitles (Shift+S)"
                })
                .size(16.0 * scale),
                tooltip::Position::Top,
            ),
        ]
        .push(quality)
        .push(about)
        .push(self.story.available.then(|| {
            tooltip(
                button(text("Story").size(15.0 * scale))
                    .style(theme::button_player)
                    .on_press(PlayerMessage::Story(StoryAction::Open))
                    .padding(8.0 * scale),
                text("Story replay (R)").size(16.0 * scale),
                tooltip::Position::Top,
            )
        }))
        .push(icon_button(
            Icon::Settings,
            Some(PlayerMessage::ToggleSettings),
            scale,
        ))
        .spacing(6.0 * scale)
        .align_y(Alignment::Center);
        let timing = row![
            icon_button(Icon::Square, Some(PlayerMessage::Stop), scale),
            time
        ]
        .spacing(6. * scale)
        .align_y(Alignment::Center);
        // Give timing and options equal space either side of Play.
        let single_row = 2. * more
            + if self.story.available { 140. } else { 0. }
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
            let tools: Element<'_, PlayerMessage> =
                if width < (580. + more) * scale {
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
        (buttons, height)
    }

    /// Build the settings panel content
    pub(crate) fn build_settings_panel_at_scale(
        &self,
        scale: f32,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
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
                    ),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(10.0 * scale)),
                // Aspect ratio
                row![
                    text("Aspect Ratio:").size(14.0 * scale),
                    Space::new().width(Length::Fill),
                    playback_menu_picker(
                        pick_list(
                            &[
                                ContentFit::Contain,
                                ContentFit::Cover,
                                ContentFit::Fill,
                                ContentFit::None,
                                ContentFit::ScaleDown,
                            ][..],
                            Some(self.content_fit),
                            PlayerMessage::SetContentFit
                        )
                        .width(Length::Fixed(120.0 * scale))
                        .text_size(14.0 * scale)
                        .padding(5.0 * scale)
                        .style(theme::pick_list_dark::<ContentFit>)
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
                if self.is_hdr_content {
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
                    .padding(6.0 * scale)
                    .style(theme::container_subtle)
                } else {
                    container(Space::new().height(0.0))
                },
                Space::new().height(Length::Fixed(10.0 * scale)),
                // Keyboard shortcuts info (more compact)
                container(
                    column![
                        text("Shortcuts")
                            .size(13.0 * scale)
                            .style(theme::text_muted),
                        Space::new().height(Length::Fixed(4.0 * scale)),
                        text("Space: Play/Pause")
                            .size(11.0 * scale)
                            .style(theme::text_dim),
                        text("A/S: Audio/Subtitle cycle")
                            .size(11.0 * scale)
                            .style(theme::text_dim),
                        text("Shift+S: Subtitle menu")
                            .size(11.0 * scale)
                            .style(theme::text_dim),
                        text("M: Mute • F: Fullscreen")
                            .size(11.0 * scale)
                            .style(theme::text_dim),
                        text(if self.seek_controls_enabled() {
                            "←→: Seek • Shift: Fine seek"
                        } else {
                            "Channel seek unavailable"
                        })
                        .size(11.0 * scale)
                        .style(theme::text_dim),
                    ]
                    .spacing(2.0 * scale)
                )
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

        if let Some(media) = &self.current_media {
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
                        .text_size(14.0 * scale)
                        .padding(5.0 * scale)
                    ),
                ]
                .align_x(Alignment::Start),
            );
        }

        controls.into()
    }

    pub(crate) fn story_panel(&self, scale: f32) -> Element<'_, PlayerMessage> {
        let story = &self.story;
        let title = story.edits.selection().map_or_else(
            || {
                if story.edits.open {
                    "My story edits"
                } else {
                    "Story"
                }
            },
            |saved| saved.name.as_str(),
        );
        let mut body =
            column![text(title).size(24.0 * scale)].spacing(10.0 * scale);
        if story.threads.is_empty() || story.status.is_none() {
            body = body.push(text(story.description()).size(15.0 * scale));
        }
        if let Some(status) = story.status {
            body = body.push(text(status).size(15.0 * scale));
        }
        if !story.busy
            && story.edits.open
            && story.edits.cuts.is_none()
            && (story.edits.composing || story.edits.review.is_some())
        {
            body = body.push(
                iced::widget::text_input("Edit name", &story.edits.name)
                    .on_input(|name| {
                        PlayerMessage::Story(StoryAction::Edit(
                            crate::story::EditAction::Name(name),
                        ))
                    })
                    .size(16.0 * scale)
                    .padding(10.0 * scale),
            );
        }
        if let Some(pair) =
            story.edits.adjustments.get(story.edits.review_index)
        {
            body = body.push(text(pair.as_str()).size(14.0 * scale));
        }
        for (action, label) in story.choices() {
            if action == StoryAction::Thread {
                body = body.push(
                    iced::widget::text_input(
                        "Name or phrase (optional)",
                        &story.query,
                    )
                    .on_input(|query| {
                        PlayerMessage::Story(StoryAction::Query(query))
                    })
                    .on_submit(PlayerMessage::Story(StoryAction::Thread))
                    .size(16.0 * scale)
                    .padding(10.0 * scale),
                );
            }
            let primary =
                matches!(action, StoryAction::Callback | StoryAction::Enable);
            let quiet =
                matches!(action, StoryAction::Back | StoryAction::Disable)
                    && !story.confirm_erase;
            body = body.push(
                button(story_choice(
                    &action,
                    story.label(&action, label),
                    16.0 * scale,
                    false,
                ))
                .style(move |_, status| story_button(primary, quiet, status))
                .padding(10.0 * scale)
                .width(Length::Fill)
                .on_press(PlayerMessage::Story(action)),
            );
        }
        container(iced::widget::scrollable(body))
            .width(Length::Fixed(380.0 * scale))
            .max_height(620.0 * scale)
            .padding(18.0 * scale)
            .into()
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
        let label = if self.story.shared {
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
                .style(|_, status| story_button(false, false, status))
                .on_press(PlayerMessage::ToggleMute),
            );
        }
        for (i, (action, label)) in self.story.choices().into_iter().enumerate()
        {
            strip = strip.push(
                button(text(label).size(font_size))
                    .padding(pad)
                    .style(move |_, status| {
                        story_button(focus == Some(i), false, status)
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
