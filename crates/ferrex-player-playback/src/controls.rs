//! Playback control view helpers for the optional UI feature.
//!
//! Controls render playback buttons, seek bars, track menus, and related overlay
//! affordances using the state owned by this crate.

use super::theme;
use super::track_selection::{
    chapter_at_position, format_chapter, format_edition, format_subtitle_track,
};
use crate::{
    constants::seeking::*,
    contract::{AudioTrack, ChapterId, EditionId, SubtitleTrack},
    messages::PlayerMessage,
    state::PlayerDomainState,
    ui_support::{icon_text, lucide_font},
};
use iced::ContentFit;
use iced::Theme;
use iced::{
    Alignment, Element, Length,
    widget::{
        Space, button, column, container, mouse_area, pick_list, row, slider,
        stack, text,
    },
};
use lucide_icons::Icon;

/// Helper function to create a control button with icon
fn icon_button(
    icon: Icon,
    message: Option<PlayerMessage>,
) -> Element<'static, PlayerMessage, Theme, iced::Renderer> {
    let btn: iced::widget::Button<
        'static,
        PlayerMessage,
        Theme,
        iced::Renderer,
    > = button(icon_text(icon)).style(
        theme::button_transparent
            as fn(&iced::Theme, button::Status) -> button::Style,
    );

    if let Some(msg) = message {
        btn.on_press(msg)
    } else {
        btn
    }
    .padding(8)
    .into()
}

impl PlayerDomainState {
    /// Build the full controls overlay
    pub fn build_controls(
        &self,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
        let controls = column![
            // Top bar with title and buttons
            container(
                row![
                    // Left side - navigation buttons with spacing
                    row![
                        icon_button(Icon::ArrowLeft, Some(PlayerMessage::NavigateBack)),
                        Space::new().width(Length::Fixed(5.0)),
                        icon_button(Icon::House, Some(PlayerMessage::NavigateHome)),
                    ]
                    .align_y(Alignment::Center),
                    // Center - Title with HDR indicator
                    container(
                        row![
                            text(
                                self.current_media
                                    .as_ref()
                                    .map(|m| m.filename.clone())
                                    .or_else(|| self.current_source.as_ref()?.title().map(str::to_owned))
                                    .unwrap_or_else(|| "Unknown".to_string())
                            )
                            .size(18)
                            .color([1.0, 1.0, 1.0, 1.0]),
                            // HDR indicator
                            if self.is_hdr_content {
                                row![
                                    Space::new().width(Length::Fixed(10.0)),
                                    container(text("HDR").size(12).color([1.0, 0.8, 0.0, 1.0]))
                                        .padding([2, 6])
                                        .style(theme::container_hdr_badge),
                                ]
                            } else {
                                row![]
                            }
                        ]
                        .align_y(Alignment::Center)
                    )
                    .width(Length::Fill)
                    .center_x(Length::Fill),
                    // Right side - fullscreen button in top
                    icon_button(
                        if self.is_fullscreen {
                            Icon::Minimize2
                        } else {
                            Icon::Maximize2
                        },
                        Some(PlayerMessage::ToggleFullscreen)
                    ),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
                .padding(15)
            )
            .width(Length::Fill),
            // Spacer to push controls to bottom
            Space::new().height(Length::Fill),
            // Bottom controls
            column![
                // Seek bar - no padding so it reaches edges
                self.build_seek_bar(),
                if self.seek_controls_enabled() {
                    Element::from(Space::new().height(0))
                } else {
                    Element::from(text(if self.channel_suspended {
                        "Channel playback is paused while its control request is resolved."
                    } else {
                        "Channel seeking is unavailable with this playback backend."
                    }).size(12).style(theme::text_dim))
                },
                // Spacer between seek bar and controls (40px to match bottom padding)
                //Space::new().height(Length::Fixed(15.0)),
                // Control buttons - with padding
                container(self.build_control_buttons())
                    .padding(
                        crate::constants::player_controls::CONTROL_BUTTONS_PADDING
                    )
                    .width(Length::Fill),
            ]
            .spacing(0)
            .width(Length::Fill),
        ];
        controls.into()
    }

    /// Build the custom seek bar
    ///
    /// The seek bar has a visual height of 4px but a hit zone of 30px for easier interaction.
    /// Mouse clicks are validated to be within 7x the visual bar height (28px) vertically to prevent
    /// accidental seeks when clicking elsewhere on the screen.
    fn build_seek_bar(
        &self,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        let bar_height = super::state::SEEK_BAR_VISUAL_HEIGHT;
        let hit_area_height =
            crate::constants::player_controls::SEEK_BAR_HIT_ZONE_HEIGHT;

        // Calculate percentages
        // Use source duration if available (for HLS this is the full media duration)
        let duration = self.source_duration.unwrap_or(self.last_valid_duration);
        let played_percentage = if duration > 0.0 {
            (self.last_valid_position / duration).clamp(0.0, 1.0)
        } else {
            log::debug!(
                "Seek bar: No duration available (source: {:?}, duration: {})",
                self.source_duration,
                self.last_valid_duration
            );
            0.0
        };

        // Calculate buffered percentage - streaming domain should update this value
        let buffered_percentage =
            self.buffered_percentage.clamp(played_percentage, 1.0); // Buffered can't be less than played

        // Use FillPortion for dynamic resizing based on percentages
        let played_portion = (played_percentage * 1000.0).max(1.0) as u16;
        let _buffered_portion = ((buffered_percentage - played_percentage)
            * 1000.0)
            .clamp(0.0, 50.0) as u16;
        let unplayed_portion = (1000u16)
            .saturating_sub(played_portion)
            //.saturating_sub(buffered_portion)
            .max(1);

        // Build the visual seek bar (4px height)
        let seek_bar_visual = container(row![
            container(Space::new().height(bar_height))
                .width(Length::FillPortion(played_portion))
                .style(theme::container_seek_bar_progress),
            //container(Space::new().height(bar_height))
            //    .width(Length::FillPortion(buffered_portion))
            //    .style(theme::container_seek_bar_buffered),
            container(Space::new().height(bar_height))
                .width(Length::FillPortion(unplayed_portion))
                .style(move |theme| theme::container_seek_bar_background(
                    theme,
                    self.seek_bar_hovered
                )),
        ])
        .width(Length::Fill)
        .height(bar_height);

        // Create interactive area using mouse_area
        // Note: ideally we'd have the seek bar's bounds.
        let area = mouse_area(
            // Stack: transparent hit area with visual bar centered
            container(stack![
                // Transparent hit area
                container(
                    Space::new().width(Length::Fill).height(hit_area_height),
                ),
                // Visual bar centered vertically
                container(seek_bar_visual)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_y(Length::Fill),
            ])
            .width(Length::Fill)
            .height(hit_area_height),
        );
        if self.seek_controls_enabled() {
            area.on_press(PlayerMessage::SeekBarPressed).into()
        } else {
            area.into()
        }
    }

    /// Build the main control buttons
    fn build_control_buttons(
        &self,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        //// Use source duration if available (for HLS this is the full media duration)
        //let duration = self.source_duration.unwrap_or(self.last_valid_duration);
        // HLS not currently functional
        let duration = self.last_valid_duration;
        {
            // Build a Wayland-only backend toggle element
            let backend_toggle: Element<PlayerMessage, Theme> =
                if std::env::var("WAYLAND_DISPLAY").is_ok() {
                    let label = if self
                        .video_opt
                        .as_ref()
                        .is_some_and(|video| video.is_appsink())
                    {
                        "Use Wayland"
                    } else {
                        "Use AppSink"
                    };
                    button(text(label).size(14))
                        .on_press(PlayerMessage::ToggleAppsinkBackend)
                        .style(theme::button_transparent)
                        .padding(8)
                        .into()
                } else {
                    Space::new().width(Length::Shrink).into()
                };

            row![
                // Left section (1/3 width) - Time display
                container(
                    text(if duration > 0.0 {
                        format!(
                            "{} / {}",
                            super::view::format_time(self.last_valid_position),
                            super::view::format_time(duration)
                        )
                    } else {
                        format!("{} / --:--", super::view::format_time(self.last_valid_position))
                    })
                    .size(14)
                    .color([1.0, 1.0, 1.0, 1.0])
                )
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Left),
                // Center section (1/3 width) - Playback controls
                container(
                    row![
                        // Previous episode
                        icon_button(Icon::SkipBack, Some(PlayerMessage::PreviousEpisode)),
                        // Seek backward
                        icon_button(Icon::Rewind, self.seek_controls_enabled().then_some(PlayerMessage::SeekRelative(SEEK_BACKWARD_COURSE))),
                        // Play/Pause
                        button(
                            text(if self.is_playing() {
                                Icon::Pause.unicode()
                            } else {
                                Icon::Play.unicode()
                            })
                            .font(lucide_font())
                            .size(24)
                        )
                        .on_press(PlayerMessage::PlayPause)
                        .style(theme::button_transparent)
                        .padding(8),
                        // Seek forward
                        icon_button(Icon::FastForward, self.seek_controls_enabled().then_some(PlayerMessage::SeekRelative(SEEK_FORWARD_COURSE))),
                        // Next episode
                        icon_button(Icon::SkipForward, Some(PlayerMessage::NextEpisode)),
                        // Stop - navigates back
                        icon_button(Icon::Square, Some(PlayerMessage::Stop)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center)
                )
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center),
                // Right section (1/3 width) - Volume and settings controls
                container(
                    row![
                        // Volume controls
                        button(
                            text(if self.is_muted {
                                Icon::VolumeX.unicode()
                            } else {
                                Icon::Volume2.unicode()
                            })
                            .font(lucide_font())
                            .size(20)
                        )
                        .on_press(PlayerMessage::ToggleMute)
                        .style(theme::button_transparent)
                        .padding(8),
                        container(
                            slider(0.0..=1.0, self.volume, PlayerMessage::SetVolume)
                                .step(0.01)
                                .width(Length::Fixed(80.0))
                                .style(theme::slider_volume)
                        )
                        .height(
                            crate::constants::player_controls::CONTROL_BUTTONS_HEIGHT
                        )
                        .align_y(iced::alignment::Vertical::Center),
                        Space::new().width(Length::Fixed(20.0)),
                        // Subtitle button (with indicator if subtitles are available)
                        if !self.available_subtitle_tracks.is_empty()
                        {
                            button(
                                text(Icon::MessageSquare.unicode())
                                    .font(lucide_font())
                                    .size(20),
                            )
                            .on_press(PlayerMessage::CycleSubtitleSimple)
                            .style(if self.subtitles_enabled {
                                theme::button_player_active
                            } else {
                                theme::button_transparent
                            })
                            .padding(8)
                        } else {
                            // No subtitles available - show disabled button
                            button(
                                text(Icon::MessageSquare.unicode())
                                    .font(lucide_font())
                                    .size(20)
                                    .style(theme::text_dim),
                            )
                            .style(theme::button_player_disabled)
                            .padding(8)
                        },
                        // Backend toggle element
                        backend_toggle,
                        // Video settings button (kept minimal)
                        button(text(Icon::Gauge.unicode()).font(lucide_font()).size(20))
                            .on_press(PlayerMessage::ToggleQualityMenu)
                            .style(if self.show_quality_menu {
                                theme::button_player_active
                            } else {
                                theme::button_transparent
                            })
                            .padding(8),
                        // Settings button
                        button(text(Icon::Settings.unicode()).font(lucide_font()).size(20))
                            .on_press(PlayerMessage::ToggleSettings)
                            .style(theme::button_transparent)
                            .padding(8),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center)
                )
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Right),
            ]
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .into()
        }
    }

    /// Build the settings panel content
    pub fn build_settings_panel(
        &self,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
        container(
            column![
                // Header
                row![
                    text("Player Settings").size(20).style(theme::text_bright),
                    Space::new().width(Length::Fill),
                    button(
                        text(Icon::X.unicode()).font(lucide_font()).size(20)
                    )
                    .on_press(PlayerMessage::ToggleSettings)
                    .style(theme::button_ghost)
                    .padding(4),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(10.0)),
                // Playback section
                text("Playback").size(15).style(theme::text_muted),
                Space::new().height(Length::Fixed(8.0)),
                // Playback speed
                row![
                    text("Speed:").size(14),
                    Space::new().width(Length::Fill),
                    pick_list(
                        &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0][..],
                        Some(self.playback_speed),
                        PlayerMessage::SetPlaybackSpeed
                    )
                    .width(Length::Fixed(100.0))
                    .style(theme::pick_list_dark::<f64>),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(10.0)),
                // Aspect ratio
                row![
                    text("Aspect Ratio:").size(14),
                    Space::new().width(Length::Fill),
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
                    .width(Length::Fixed(120.0))
                    .style(theme::pick_list_dark::<ContentFit>),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(15.0)),
                // Evidence-qualified active backend diagnostics
                text("Playback Diagnostics")
                    .size(15)
                    .style(theme::text_muted),
                Space::new().height(Length::Fixed(8.0)),
                self.build_playback_diagnostic_summary(),
                Space::new().height(Length::Fixed(15.0)),
                // Audio & Subtitles section
                text("Audio & Subtitles").size(15).style(theme::text_muted),
                Space::new().height(Length::Fixed(8.0)),
                // Audio track selection
                self.build_audio_track_selector(),
                Space::new().height(Length::Fixed(10.0)),
                // Subtitle controls
                self.build_subtitle_controls(),
                Space::new().height(Length::Fixed(10.0)),
                // Chapters and editions exposed by the active backend
                self.build_media_structure_controls(),
                Space::new().height(Length::Fixed(10.0)),
                // HDR information
                if self.is_hdr_content {
                    container(
                        column![
                            text("HDR Information")
                                .size(13)
                                .style(theme::text_muted),
                            Space::new().height(Length::Fixed(4.0)),
                            text("HDR content detected")
                                .size(11)
                                .style(theme::text_bright),
                            if let Some(media) = &self.current_media {
                                if let Some(metadata) =
                                    &media.media_file_metadata
                                {
                                    let mut metadata_column =
                                        column![].spacing(2);

                                    if let Some(bit_depth) = metadata.bit_depth
                                    {
                                        metadata_column = metadata_column.push(
                                            text(format!(
                                                "Bit depth: {}",
                                                bit_depth
                                            ))
                                            .size(11)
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
                                            .size(11)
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
                                            .size(11)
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
                        .spacing(2),
                    )
                    .padding(6)
                    .style(theme::container_subtle)
                } else {
                    container(Space::new().height(0))
                },
                Space::new().height(Length::Fixed(10.0)),
                // External playback
                row![
                    text("External:").size(14),
                    Space::new().width(Length::Fill),
                    button(text("Play Externally").size(14))
                        .on_press(PlayerMessage::PlayExternal)
                        .style(theme::button_transparent)
                        .padding(6),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(10.0)),
                // Keyboard shortcuts info (more compact)
                container(
                    column![
                        text("Shortcuts").size(13).style(theme::text_muted),
                        Space::new().height(Length::Fixed(4.0)),
                        text("Space: Play/Pause")
                            .size(11)
                            .style(theme::text_dim),
                        text("A/S: Audio/Subtitle cycle")
                            .size(11)
                            .style(theme::text_dim),
                        text("Shift+S: Subtitle menu")
                            .size(11)
                            .style(theme::text_dim),
                        text("M: Mute • F: Fullscreen")
                            .size(11)
                            .style(theme::text_dim),
                        text(if self.seek_controls_enabled() {
                            "←→: Seek ±15s"
                        } else {
                            "Channel seek unavailable"
                        })
                        .size(11)
                        .style(theme::text_dim),
                    ]
                    .spacing(2)
                )
                .padding(6)
                .style(theme::container_subtle),
            ]
            .spacing(5)
            .padding(12),
        )
        .width(Length::Fixed(300.0))
        .height(Length::Shrink)
        .style(theme::container_settings_panel)
        .into()
    }

    /// Build a concise, redacted session summary. Hardware decoding and HDR
    /// are described only as configured policy or observed evidence.
    fn build_playback_diagnostic_summary(
        &self,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        let Some(diagnostics) = self.playback_diagnostics() else {
            return container(
                text("No active playback session")
                    .size(11)
                    .style(theme::text_dim),
            )
            .padding(6)
            .style(theme::container_subtle)
            .into();
        };
        let summary = diagnostics.summary();
        let mut details = column![
            text(format!("Requested: {}", summary.requested_backend))
                .size(11)
                .style(theme::text_dim),
            text(format!("Backend: {}", summary.selected_backend))
                .size(11)
                .style(theme::text_bright),
            text(format!("Presentation: {}", summary.presentation_mode))
                .size(11)
                .style(theme::text_dim),
            text(format!("Integrated: {}", summary.integrated_presentation))
                .size(11)
                .width(Length::Fill)
                .style(theme::text_dim),
            text(format!("HDR content: {}", summary.hdr_content_evidence))
                .size(11)
                .style(theme::text_dim),
            text(format!(
                "Native HDR evidence: {}",
                summary.native_hdr_evidence
            ))
            .size(11)
            .style(theme::text_dim),
            text(format!(
                "Hardware decode policy: {}",
                summary.hardware_decode_expectation
            ))
            .size(11)
            .style(theme::text_dim),
            text(format!(
                "Hardware decoder observed: {}",
                summary.observed_hardware_decoder
            ))
            .size(11)
            .style(theme::text_dim),
        ]
        .spacing(2);

        if let Some(reason) = summary.fallback_reason {
            details = details.push(
                text(format!("Fallback: {reason}"))
                    .size(11)
                    .width(Length::Fill)
                    .style(theme::text_bright),
            );
        }

        container(details)
            .width(Length::Fill)
            .padding(6)
            .style(theme::container_subtle)
            .into()
    }

    /// Build audio track selector
    fn build_audio_track_selector(
        &self,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        if self.available_audio_tracks.is_empty() {
            text("No audio tracks available")
                .size(14)
                .style(theme::text_dim)
                .into()
        } else {
            row![
                text("Audio Track:").size(14),
                Space::new().width(Length::Fill),
                pick_list(
                    self.available_audio_tracks.clone(),
                    self.current_audio_track.as_ref().and_then(|selected| {
                        self.available_audio_tracks
                            .iter()
                            .find(|track| &track.id == selected)
                            .cloned()
                    }),
                    |track| PlayerMessage::AudioTrackSelected(track.id)
                )
                .width(Length::Fixed(200.0))
                .style(theme::pick_list_dark::<AudioTrack>)
                .text_size(14),
            ]
            .align_y(Alignment::Center)
            .into()
        }
    }

    /// Build subtitle controls for settings panel
    fn build_subtitle_controls(
        &self,
    ) -> Element<'_, PlayerMessage, Theme, iced::Renderer> {
        if self.available_subtitle_tracks.is_empty() {
            text("No subtitle tracks available")
                .size(14)
                .style(theme::text_dim)
                .into()
        } else {
            // Create options list with "Disabled" as first option
            let mut subtitle_options = vec![SubtitleOption::Disabled];
            for track in &self.available_subtitle_tracks {
                subtitle_options.push(SubtitleOption::Track(track.clone()));
            }

            // Determine current selection
            let current_selection = if !self.subtitles_enabled {
                Some(SubtitleOption::Disabled)
            } else {
                self.current_subtitle_track.as_ref().and_then(|selected| {
                    self.available_subtitle_tracks
                        .iter()
                        .find(|track| &track.id == selected)
                        .cloned()
                        .map(SubtitleOption::Track)
                })
            };

            row![
                text("Subtitles:").size(14),
                Space::new().width(Length::Fill),
                pick_list(subtitle_options, current_selection, |option| {
                    match option {
                        SubtitleOption::Disabled => {
                            PlayerMessage::SubtitleTrackSelected(None)
                        }
                        SubtitleOption::Track(track) => {
                            PlayerMessage::SubtitleTrackSelected(Some(track.id))
                        }
                    }
                })
                .width(Length::Fixed(200.0))
                .style(theme::pick_list_dark::<SubtitleOption>)
                .text_size(14),
            ]
            .align_y(Alignment::Center)
            .into()
        }
    }

    /// Build chapter and edition selectors when the active backend advertises
    /// the corresponding capability.
    fn build_media_structure_controls(
        &self,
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
            && !snapshot.editions.is_empty();
        if !show_chapters && !show_editions {
            return Space::new().height(Length::Fixed(0.0)).into();
        }

        let mut controls = column![
            text("Media Structure").size(15).style(theme::text_muted),
            Space::new().height(Length::Fixed(8.0)),
        ]
        .spacing(5);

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
                row![
                    text("Chapter:").size(14),
                    Space::new().width(Length::Fill),
                    pick_list(options, selected, |option| {
                        PlayerMessage::ChapterSelected(option.id)
                    })
                    .width(Length::Fixed(200.0))
                    .style(theme::pick_list_dark::<ChapterOption>)
                    .text_size(14),
                ]
                .align_y(Alignment::Center),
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
                row![
                    text("Edition:").size(14),
                    Space::new().width(Length::Fill),
                    pick_list(options, selected, |option| {
                        PlayerMessage::EditionSelected(option.id)
                    })
                    .width(Length::Fixed(200.0))
                    .style(theme::pick_list_dark::<EditionOption>)
                    .text_size(14),
                ]
                .align_y(Alignment::Center),
            );
        }

        controls.into()
    }

    /// Build the quality/tone mapping menu popup
    pub fn build_quality_menu(
        &self,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
        let mut content = column![
            // Header
            row![
                text("Video Settings").size(16).style(theme::text_bright),
                Space::new().width(Length::Fill),
                button(text(Icon::X.unicode()).font(lucide_font()).size(16))
                    .on_press(PlayerMessage::ToggleQualityMenu)
                    .style(theme::button_ghost)
                    .padding(2),
            ]
            .align_y(Alignment::Center),
            Space::new().height(Length::Fixed(15.0)),
        ]
        .spacing(5);

        for profile in ["1080p", "720p", "480p", "360p"] {
            let selected =
                self.current_quality_profile.as_deref() == Some(profile);
            let check: Element<'_, PlayerMessage> = if selected {
                text(Icon::Check.unicode())
                    .font(lucide_font())
                    .size(14)
                    .into()
            } else {
                Space::new().width(Length::Fixed(14.0)).into()
            };
            content = content.push(
                button(
                    row![
                        check,
                        Space::new().width(Length::Fixed(8.0)),
                        text(profile).size(14),
                    ]
                    .align_y(Alignment::Center),
                )
                .on_press(PlayerMessage::QualityProfileSelected(
                    profile.to_owned(),
                ))
                .width(Length::Fill)
                .style(theme::button_menu_item)
                .padding([6, 10]),
            );
        }

        container(content.padding(20))
            .style(theme::container_subtitle_menu)
            .width(Length::Fixed(350.0))
            .into()
    }

    /// Build the subtitle menu popup
    pub fn build_subtitle_menu(
        &self,
    ) -> iced::Element<'_, PlayerMessage, Theme, iced::Renderer> {
        container(
            column![
                // Header
                row![
                    text("Subtitles").size(16).style(theme::text_bright),
                    Space::new().width(Length::Fill),
                    button(
                        text(Icon::X.unicode()).font(lucide_font()).size(16)
                    )
                    .on_press(PlayerMessage::ToggleSubtitleMenu)
                    .style(theme::button_ghost)
                    .padding(2),
                ]
                .align_y(Alignment::Center),
                Space::new().height(Length::Fixed(15.0)),
                // Disabled option
                button({
                    let check_icon: Element<PlayerMessage> =
                        if !self.subtitles_enabled {
                            text(Icon::Check.unicode())
                                .font(lucide_font())
                                .size(14)
                                .into()
                        } else {
                            Space::new().width(Length::Fixed(14.0)).into()
                        };

                    row![
                        check_icon,
                        Space::new().width(Length::Fixed(8.0)),
                        text("Disabled").size(14),
                    ]
                    .align_y(Alignment::Center)
                })
                .on_press(PlayerMessage::SubtitleTrackSelected(None))
                .width(Length::Fill)
                .style(theme::button_menu_item)
                .padding([6, 10]),
                Space::new().height(Length::Fixed(5.0)),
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
                                            .size(14)
                                            .into()
                                    } else {
                                        Space::new()
                                            .width(Length::Fixed(14.0))
                                            .into()
                                    };

                                row![
                                    check_icon,
                                    Space::new().width(Length::Fixed(8.0)),
                                    text(format_subtitle_track(track)).size(14),
                                ]
                                .align_y(Alignment::Center)
                            })
                            .on_press(PlayerMessage::SubtitleTrackSelected(
                                Some(track.id.clone()),
                            ))
                            .width(Length::Fill)
                            .style(theme::button_menu_item)
                            .padding([6, 10])
                            .into()
                        })
                        .collect::<Vec<_>>()
                )
                .spacing(2),
            ]
            .spacing(5)
            .padding(15),
        )
        .width(Length::Fixed(280.0))
        .style(theme::container_subtitle_menu)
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

// SubtitleOption for pick_list in settings
#[derive(Debug, Clone, PartialEq, Eq)]
enum SubtitleOption {
    Disabled,
    Track(SubtitleTrack),
}

impl std::fmt::Display for SubtitleOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubtitleOption::Disabled => write!(f, "Disabled"),
            SubtitleOption::Track(track) => {
                write!(f, "{}", format_subtitle_track(track))
            }
        }
    }
}
