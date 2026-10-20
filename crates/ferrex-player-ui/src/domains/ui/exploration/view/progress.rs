//! The approved three-stage strip shows only versioned server observations.
use super::{MUTED, WHITE};
use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryProgressOutcome as Outcome, DiscoveryProgressStage as Stage,
};
use iced::{
    Color, Element, Length,
    widget::{column, container, responsive, row, sensor, text},
};
use std::time::Instant;

fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    if ms > 0 && seconds == 0 {
        "<1s".into()
    } else if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

fn outcome(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Finished => "Finished",
        Outcome::Failed => "Failed",
        Outcome::Cancelled => "Cancelled",
        Outcome::Interrupted => "Interrupted",
    }
}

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
        "Timing is incomplete; this may include downtime."
    } else if progress.interpolating() {
        "Estimated from the last server observation; includes queued time and provider waits."
    } else {
        "Measured as of the last server observation."
    };
    let label = format!(
        "Total {}{}",
        duration(progress.elapsed_ms(Instant::now())),
        if !progress.snapshot.timing_complete {
            " · incomplete"
        } else if progress.interpolating() {
            " elapsed"
        } else {
            " measured"
        }
    );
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
    for (stage, label) in [
        (Stage::Interpretation, "Interpretation"),
        (Stage::Evidence, "Evidence"),
        (Stage::Picks, "Picks"),
    ] {
        let observed = progress.and_then(|p| p.stage(stage));
        let active = observed.is_some_and(|s| !s.active.is_empty());
        let color = if active {
            Color::from_rgb8(133, 198, 200)
        } else if observed.is_some() {
            WHITE
        } else {
            MUTED
        };
        let status = observed.map_or("Not reported", |s| {
            if active {
                if s.active.iter().any(|a| a.waiting_for_provider) {
                    "Waiting for provider"
                } else {
                    "Active"
                }
            } else {
                s.last_outcome.map_or("Reported", outcome)
            }
        });
        let marker = container(
            text(if active {
                "•"
            } else if observed
                .is_some_and(|s| s.last_outcome == Some(Outcome::Finished))
            {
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
        let status = if let (Some(progress), Some(stage)) = (progress, observed)
        {
            format!(
                "{status} · {}{}",
                duration(progress.stage_elapsed_ms(stage, now)),
                if stage.timing_complete {
                    ""
                } else {
                    " · incomplete"
                }
            )
        } else {
            status.into()
        };
        let mut details = column![
            text(label).size(14.0 * scale).color(color),
            text(status).size(12.0 * scale).color(MUTED)
        ]
        .spacing(3.0 * scale);
        if let Some(stage) = observed {
            let mut facts = Vec::new();
            if stage.reported_retries > 0 {
                facts.push(format!("Retries: {}", stage.reported_retries));
            }
            if stage.failed_activities > 0 {
                facts.push(format!("Failed: {}", stage.failed_activities));
            }
            if stage.cancelled_activities > 0
                && stage.last_outcome != Some(Outcome::Cancelled)
            {
                facts
                    .push(format!("Cancelled: {}", stage.cancelled_activities));
            }
            if stage.interrupted_activities > 0
                && stage.last_outcome != Some(Outcome::Interrupted)
            {
                facts.push(format!(
                    "Interrupted: {}",
                    stage.interrupted_activities
                ));
            }
            if !facts.is_empty() {
                details = details.push(
                    text(facts.join(" · ")).size(12.0 * scale).color(MUTED),
                );
            }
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
