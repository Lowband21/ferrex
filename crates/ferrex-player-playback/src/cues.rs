//! Desktop presentation of ordinary video cues. Input carries the identity
//! of the read which produced it. The shell checks authority and time again.

use ferrex_client_core::playback::cues::{
    CueKind, Mode, Preferences, Prompt, TimingIssue,
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Input {
    pub visit: Uuid,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Activate(Uuid),
    Dismiss(Uuid),
    Undo(Uuid),
    Replay(Uuid),
    Opening(Mode),
    Recaps,
    Endings,
    Credits,
    Hints,
    Scenes,
    Scene(Uuid, bool),
    WrongTiming(Uuid),
    Report(Uuid, TimingIssue),
    Back,
    Finish,
}

/// The token belongs to one visible choice, not to the underlying offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timing {
    Ready(Uuid),
    Choosing(Uuid, CueKind),
    Sending,
    Sent,
    Failed,
}

#[derive(Debug, Default)]
pub struct Controls {
    pub visit: Option<Uuid>,
    pub prefs: Preferences,
    pub prompt: Option<Prompt>,
    pub undo: Option<(Uuid, &'static str)>,
    pub replay: Option<Uuid>,
    pub hint: bool,
    pub can_finish: bool,
    pub scenes: Vec<(Uuid, bool, String)>,
    pub scene_status: Option<&'static str>,
    pub timing: Option<Timing>,
    pub replaying: bool,
    pub replay_paused: bool,
}

impl Controls {
    pub fn input(&self, action: Action) -> Option<Input> {
        Some(Input {
            visit: self.visit?,
            action,
        })
    }

    pub fn shortcut(&self) -> Option<Input> {
        let action = if let Some((id, _)) = self.undo {
            Action::Undo(id)
        } else {
            Action::Activate(self.prompt?.id)
        };
        self.input(action)
    }
}

#[cfg(feature = "ui")]
mod view {
    use super::*;
    use crate::{PlayerDomainState, PlayerMessage, theme};
    use iced::{
        Alignment, Element, Length,
        widget::{Space, button, column, container, row, text},
    };

    const STRONG: iced::Font = iced::Font {
        weight: iced::font::Weight::Semibold,
        ..iced::Font::with_name("Inter")
    };

    impl Controls {
        fn press(&self, action: Action) -> Option<PlayerMessage> {
            self.input(action).map(PlayerMessage::Cue)
        }

        pub(crate) fn settings(
            &self,
            scale: f32,
        ) -> Element<'_, PlayerMessage> {
            if self.visit.is_none() {
                return Space::new().into();
            }
            let muted = |label: &'static str| {
                text(label).size(13.0 * scale).style(theme::text_muted)
            };
            let option = |label: String, action, selected| {
                button(text(label).size(14.0 * scale))
                    .padding([7.0 * scale, 10.0 * scale])
                    .style(if selected {
                        theme::button_player_active
                    } else {
                        theme::button_raised
                    })
                    .on_press_maybe(self.press(action))
            };
            let mut modes = row![].spacing(4.0 * scale);
            for (mode, label) in [
                (Mode::Off, "Off"),
                (Mode::Ask, "Ask"),
                (Mode::AfterFirst, "Watch once"),
                (Mode::Automatic, "Auto"),
            ] {
                modes = modes.push(option(
                    label.into(),
                    Action::Opening(mode),
                    self.prefs.opening == mode,
                ));
            }
            let mut panel = column![
                text("Skips & scenes").size(16.0 * scale).font(STRONG),
                muted("Opening"),
                modes.wrap(),
                muted(match self.prefs.opening {
                    Mode::AfterFirst => "Ask until you watch this theme through during this sign-in.",
                    Mode::Automatic => "Skip verified openings after 5 seconds. Choose Stay to cancel.",
                    _ => "Press J to skip or undo while the button is visible.",
                })
            ].spacing(7.0 * scale);
            let mut options = row![].spacing(4.0 * scale);
            for (label, action, on) in [
                ("Recaps", Action::Recaps, self.prefs.recap),
                ("Endings", Action::Endings, self.prefs.ending),
                ("Credits", Action::Credits, self.prefs.credits),
                ("Scene hints", Action::Hints, self.prefs.hints),
            ] {
                options = options.push(option(
                    format!("{label} · {}", if on { "On" } else { "Off" }),
                    action,
                    on,
                ));
            }
            panel = panel.push(options.wrap());
            if self.timing != Some(Timing::Sending) {
                panel = panel.push(
                    option("Extra scenes".into(), Action::Scenes, false)
                        .width(Length::Fill),
                );
            }
            if let Some(status) = self.scene_status {
                panel = panel.push(muted(status));
            }
            for (id, preview, label) in &self.scenes {
                panel = panel.push(
                    option(label.clone(), Action::Scene(*id, *preview), false)
                        .width(Length::Fill),
                );
            }
            if let Some(timing) = self.timing {
                panel = match timing {
                    Timing::Ready(token) => panel.push(
                        option(
                            "Wrong timing".into(),
                            Action::WrongTiming(token),
                            false,
                        )
                        .width(Length::Fill),
                    ),
                    Timing::Choosing(token, kind) => {
                        let prompt = match kind {
                            CueKind::Opening => {
                                "Report the last opening skip to this server."
                            }
                            CueKind::Recap => {
                                "Report the last recap skip to this server."
                            }
                            CueKind::Ending => {
                                "Report the last ending skip to this server."
                            }
                            CueKind::Credits => {
                                "Report the last credits skip to this server."
                            }
                        };
                        let mut choices = row![].spacing(4.0 * scale);
                        for (label, issue) in [
                            ("Too early", TimingIssue::TooEarly),
                            ("Too late", TimingIssue::TooLate),
                            ("Missed scene", TimingIssue::MissedScene),
                        ] {
                            choices = choices.push(option(
                                label.into(),
                                Action::Report(token, issue),
                                false,
                            ));
                        }
                        panel.push(muted(prompt)).push(
                            choices
                                .push(option(
                                    "Cancel".into(),
                                    Action::WrongTiming(token),
                                    false,
                                ))
                                .wrap(),
                        )
                    }
                    Timing::Sending => {
                        panel.push(muted("Sending timing report…"))
                    }
                    Timing::Sent => panel.push(muted("Timing report sent.")),
                    Timing::Failed => panel.push(muted(
                        "Couldn’t confirm delivery of your timing report.",
                    )),
                };
            }
            if self.can_finish {
                panel = panel.push(
                    option("Finish & exit".into(), Action::Finish, false)
                        .width(Length::Fill),
                );
            }
            container(panel)
                .padding(10.0 * scale)
                .style(theme::container_subtle)
                .into()
        }
    }

    impl PlayerDomainState {
        /// Upper edge, away from subtitles and the seek rail. No focus grab,
        /// even when the rest of the overlay is hidden.
        pub(crate) fn cue_overlay(
            &self,
            size: iced::Size,
            scale: f32,
            in_header: bool,
        ) -> Option<Element<'_, PlayerMessage>> {
            let cues = &self.cues;
            cues.visit?;
            // Leave room between the title and the three-row transport on a
            // short window. The compact player has only 36 logical px there.
            let compact =
                size.width < 720.0 * scale || size.height < 520.0 * scale;
            let size = if compact { 13.0 } else { 15.0 };
            let padding = if compact { 5.0 } else { 10.0 };
            let button_for = |label: String, message| {
                button(text(label).font(STRONG).size(size * scale))
                    .padding([padding * scale, 15.0 * scale])
                    .style(theme::button_play)
                    .on_press_maybe(message)
            };
            let mut bar =
                row![].align_y(Alignment::Center).spacing(5.0 * scale);
            if cues.replaying {
                if !self.controls && !cues.replay_paused {
                    return None;
                }
                bar = bar
                    .push(button_for(
                        if cues.replay_paused { "Play" } else { "Pause" }
                            .to_owned(),
                        Some(PlayerMessage::PlayPause),
                    ))
                    .push(button_for(
                        "Return to video".into(),
                        cues.press(Action::Back),
                    ));
            } else if let Some((id, label)) = cues.undo {
                if let Some(replay) = cues.replay {
                    bar = bar.push(button_for(
                        "Replay start".into(),
                        cues.press(Action::Replay(replay)),
                    ));
                }
                bar = bar.push(button_for(
                    format!("{label}   J"),
                    cues.press(Action::Undo(id)),
                ));
            } else if let Some(prompt) = cues.prompt {
                let label = match prompt.countdown {
                    Some(seconds) => format!("{} in {seconds} s", prompt.label),
                    None => format!("{}   J", prompt.label),
                };
                bar = bar
                    .push(button_for(
                        label,
                        cues.press(Action::Activate(prompt.id)),
                    ))
                    .push(
                        button(
                            text(if prompt.countdown.is_some() {
                                "Stay"
                            } else {
                                "Dismiss"
                            })
                            .size(size * scale),
                        )
                        .padding([padding * scale, 12.0 * scale])
                        .style(theme::button_menu_item)
                        .on_press_maybe(cues.press(Action::Dismiss(prompt.id))),
                    );
            } else if cues.hint && self.controls {
                bar = bar.push(
                    text("There may be more after the credits")
                        .size(14.0 * scale),
                );
            } else {
                return None;
            }
            let top = if self.controls && !cues.replaying {
                if compact { 55.0 } else { 80.0 }
            } else {
                20.0
            };
            Some(
                container(
                    container(bar.wrap())
                        .padding(if compact {
                            2.0 * scale
                        } else {
                            4.0 * scale
                        })
                        .style(theme::container_settings_panel),
                )
                .width(Length::Fill)
                .align_x(Alignment::End)
                .padding(if in_header {
                    iced::Padding::ZERO
                } else {
                    iced::Padding::new(20.0 * scale).top(top * scale)
                })
                .into(),
            )
        }
    }
}
