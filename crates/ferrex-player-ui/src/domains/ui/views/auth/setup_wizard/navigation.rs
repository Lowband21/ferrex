//! Navigation components for the setup wizard

use crate::common::messages::DomainMessage;
use crate::domains::auth::messages as auth;
use crate::domains::auth::types::SetupStep;
use crate::domains::ui::views::auth::components::form_action;
use crate::infra::design_tokens::FontTokens;
use iced::widget::{Space, container, row};
use iced::{Alignment, Element, Length, Theme};

/// Progress indicator showing current step
pub fn view_progress_indicator<'a>(
    current_step: &SetupStep,
    setup_token_required: bool,
    fonts: &FontTokens,
    desktop: bool,
) -> Element<'a, DomainMessage> {
    let total = SetupStep::total_steps(setup_token_required);
    let current_idx = current_step.index(setup_token_required);

    if desktop {
        let scale = fonts.body / FontTokens::BASE.body;
        let mut marks = row![].spacing(6. * scale).align_y(Alignment::Center);
        for i in 0..total {
            let active = i == current_idx;
            let mark = container(
                Space::new()
                    .width(if active { 24. * scale } else { 7. * scale })
                    .height(7. * scale),
            )
            .style(move |theme: &Theme| {
                let color = theme.palette().primary;
                let track = if i < current_idx {
                    color.scale_alpha(0.75)
                } else if active {
                    color
                } else {
                    theme.palette().text.scale_alpha(0.28)
                };
                container::Style {
                    background: Some(track.into()),
                    border: iced::border::rounded(4. * scale),
                    ..Default::default()
                }
            });
            marks = marks.push(mark);
        }
        let label =
            iced::widget::text(format!("Step {} of {total}", current_idx + 1))
                .size(fonts.caption)
                .color(
                    crate::domains::ui::theme::MediaServerTheme::TEXT_SECONDARY,
                );
        return container(
            row![label, marks]
                .align_y(Alignment::Center)
                .spacing(14. * scale),
        )
        .center_x(Length::Fill)
        .into();
    }

    let mut dots = row![].spacing(12).align_y(Alignment::Center);

    for i in 0..total {
        let is_current = i == current_idx;
        let is_done = i < current_idx;

        // Create dot with connecting line
        if i > 0 {
            // Add connecting line before each dot (except first)
            dots =
                dots.push(container(Space::new().width(20).height(2)).style(
                    move |theme: &Theme| {
                        let palette = theme.extended_palette();
                        container::Style {
                            background: Some(
                                if is_done || is_current {
                                    palette.primary.weak.color
                                } else {
                                    palette.background.strong.color
                                }
                                .into(),
                            ),
                            ..Default::default()
                        }
                    },
                ));
        }

        // Create the dot
        let dot = container(Space::new().width(10).height(10)).style(
            move |theme: &Theme| {
                let palette = theme.extended_palette();
                container::Style {
                    background: Some(
                        if is_current {
                            palette.primary.base.color
                        } else if is_done {
                            palette.primary.weak.color
                        } else {
                            palette.background.strong.color
                        }
                        .into(),
                    ),
                    border: iced::Border {
                        radius: 5.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            },
        );

        dots = dots.push(dot);
    }

    container(dots)
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .into()
}

/// Navigation buttons (Back, Next/Submit/Skip)
pub fn view_navigation_buttons<'a>(
    current_step: &SetupStep,
    setup_token_required: bool,
    loading: bool,
    pin_can_submit: bool,
    state: &crate::state::State,
) -> Element<'a, DomainMessage> {
    use crate::domains::ui::views::components::primitives::ControlRole::{
        Primary, Secondary,
    };
    use auth::AuthMessage;
    let tv = state.interface_mode.is_tenfoot();
    let scale = state.domains.ui.state.size_provider.scale;
    let action = |label, command: AuthMessage, role, enabled: bool, id| {
        form_action(state, label, enabled.then_some(command), role, id)
    };
    let mut nav = row![]
        .spacing(if tv { 16. } else { 12. * scale })
        .width(Length::Fill);
    if current_step.previous(setup_token_required).is_some() {
        nav = nav.push(action(
            "Back",
            AuthMessage::SetupPreviousStep,
            Secondary,
            !loading,
            "setup-back",
        ));
    } else if tv {
        nav = nav.push(Space::new().width(Length::Fill));
    }
    let next = match current_step {
        SetupStep::Welcome => {
            let start = action(
                "Get Started",
                AuthMessage::SetupNextStep,
                Primary,
                tv || !loading,
                "setup-start",
            );
            if !tv {
                return container(container(start).max_width(280. * scale))
                    .center_x(Length::Fill)
                    .into();
            }
            start
        }
        SetupStep::Pin => {
            nav = nav.push(action(
                "Skip",
                AuthMessage::SkipPinSetup,
                Secondary,
                tv || !loading,
                "setup-skip-pin",
            ));
            action(
                "Set PIN",
                AuthMessage::SetupNextStep,
                Primary,
                (tv || !loading) && pin_can_submit,
                "setup-pin",
            )
        }
        SetupStep::Complete => action(
            if loading {
                "Creating..."
            } else {
                "Get Started"
            },
            AuthMessage::SubmitSetup,
            Primary,
            !loading,
            "setup-submit",
        ),
        _ => action(
            "Continue",
            AuthMessage::SetupNextStep,
            Primary,
            tv || !loading,
            "setup-next",
        ),
    };
    nav.push(next).into()
}
