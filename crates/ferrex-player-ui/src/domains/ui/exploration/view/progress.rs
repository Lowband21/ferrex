//! Responsive collection progress for desktop and ten-foot layouts.
use super::super::presentation::progress::ProgressObservation;
use super::{MUTED, WHITE};
use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{common::messages::DomainMessage, state::State};
use iced::{
    Color, Element, Length,
    widget::{column, container, responsive, row, sensor, text},
};
use std::time::Instant;

pub(super) fn total(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let progress = state
        .domains
        .ui
        .state
        .exploration
        .activity(state)?
        .progress
        .as_ref()?;
    let note = if !progress.snapshot.timing_complete {
        "Timing is incomplete and may include downtime."
    } else if progress.interpolating() {
        "Includes time in the queue and time waiting for the provider."
    } else {
        "Measured as of the last server observation."
    };
    let label = progress.total(Instant::now());
    Some(
        hint_tooltip(
            text(label).size(14.0 * scale).color(MUTED),
            text(note).size(13.0 * scale),
            iced::widget::tooltip::Position::Bottom,
            scale,
        )
        .into(),
    )
}

pub(super) fn strip(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    if !super::progress_visible(state) {
        return None;
    }
    let activity = e.activity(state);
    let progress = activity.and_then(|a| a.progress.as_ref());
    if progress.is_none() && e.pending().is_none() {
        return None;
    }
    if e.pending()
        .is_some_and(|p| matches!(p.command, super::Command::Create(_)))
    {
        return None;
    }
    Some(
        responsive(move |size| body(state, scale, size.width < 640.0 * scale))
            .height(Length::Shrink)
            .into(),
    )
}

fn body(
    state: &State,
    scale: f32,
    compact: bool,
) -> Element<'_, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let activity = e.activity(state);
    let progress = activity.and_then(|a| a.progress.as_ref());
    let now = Instant::now();
    let mut stages: Vec<Element<'_, DomainMessage>> = Vec::new();
    for stage in ProgressObservation::stages(progress, now) {
        let active = stage.active;
        let color = if active {
            Color::from_rgb8(133, 198, 200)
        } else if stage.reported {
            WHITE
        } else {
            MUTED
        };
        let marker = container(
            text(if active {
                "•"
            } else if stage.finished {
                "✓"
            } else {
                ""
            })
            .size(16.0 * scale)
            .color(color),
        )
        .width(24.0 * scale)
        .height(24.0 * scale)
        .center_x(24.0 * scale)
        .center_y(24.0 * scale)
        .style(move |_| container::Style {
            border: iced::Border {
                color: if active {
                    color
                } else {
                    Color::from_rgb8(56, 80, 90)
                },
                width: 1.0,
                radius: (12.0 * scale).into(),
            },
            ..Default::default()
        });
        let mut details = column![
            text(stage.title).size(14.0 * scale).color(color),
            text(stage.status).size(12.0 * scale).color(MUTED)
        ]
        .spacing(3.0 * scale);
        if let Some(facts) = stage.details {
            details = details.push(text(facts).size(12.0 * scale).color(MUTED));
        }
        stages.push(
            container(row![marker, details].spacing(10.0 * scale))
                .width(if compact {
                    Length::Fill
                } else {
                    Length::FillPortion(1)
                })
                .into(),
        );
    }
    let stages: Element<'_, DomainMessage> = if compact {
        iced::widget::Column::with_children(stages)
            .spacing(14.0 * scale)
            .into()
    } else {
        iced::widget::Row::with_children(stages)
            .spacing(32.0 * scale)
            .into()
    };
    let mut content = column![].spacing(20.0 * scale);
    if let Some(heading) = super::pending_heading(state, scale) {
        content = content.push(heading);
    } else if let Some(total) = total(state, scale) {
        content = content.push(total);
    }
    content = content.push(stages);
    if let Some(progress) = progress {
        if progress.snapshot.cancel_requested_at_epoch_ms.is_some()
            && !progress.snapshot.state.is_terminal()
        {
            content = content.push(
                text("Waiting for cancellation confirmation.")
                    .size(13.0 * scale)
                    .color(MUTED),
            );
        }
    } else {
        content = content.push(
            text("Waiting for activity details.")
                .size(14.0 * scale)
                .color(MUTED),
        );
    }
    if activity.is_some_and(|a| a.connection_uncertain) {
        content = content.push(
            text("Connection uncertain · showing the last reported activity.")
                .size(13.0 * scale)
                .color(MUTED),
        );
    }
    if activity.is_some_and(|a| a.replay_unavailable && !a.connection_uncertain)
    {
        content = content.push(
            text("Activity stream unavailable · showing the latest status.")
                .size(13.0 * scale)
                .color(MUTED),
        );
    }
    if e.pending().is_some() && e.current.is_some() {
        content = content.push(
            text("Current results and Keeps remain.")
                .size(13.0 * scale)
                .color(MUTED),
        );
    }
    let content: Element<'_, DomainMessage> = container(content)
        .padding(16.0 * scale)
        .width(Length::Fill)
        .id("discovery-progress")
        .style(|_| container::Style {
            background: Some(Color::from_rgb8(19, 33, 40).into()),
            border: iced::Border {
                color: Color::from_rgb8(56, 80, 90),
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        })
        .into();
    if progress.is_some_and(|p| p.interpolating()) {
        let binding = activity.unwrap().binding.as_ref().unwrap().clone();
        let key = binding.clone();
        let hide = binding.clone();
        sensor(content)
            .key(key)
            .on_hide(super::message(super::super::Message::Presentation(
                super::super::presentation::Message::StopDisplayClock {
                    binding: hide,
                },
            )))
            .on_show(move |_| {
                super::message(super::super::Message::Presentation(
                    super::super::presentation::Message::StartDisplayClock {
                        binding: binding.clone(),
                    },
                ))
            })
            .into()
    } else {
        content
    }
}
