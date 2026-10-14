//! Follow membership stays in the canonical cache and owner-bound detail context.
use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        Message, PersonalState, PresentationContext, model::WritePhase,
    },
    state::State,
};
use ferrex_model::SeriesID;
use iced::{Element, widget::column};

pub(super) fn available_action(
    state: &PersonalState,
    series: SeriesID,
) -> Option<Message> {
    if !state.capability_checked
        || !state.limits.as_ref().is_some_and(|l| l.follow)
        || state.pending_follow(series).is_some()
        || state
            .follow_context
            .as_ref()
            .is_none_or(|context| context.series_id != series)
        || state.following.error.is_some()
    {
        return None;
    }
    if state.following.get(series).is_some() {
        Some(Message::OpenFollowing(series))
    } else if state.following.loaded {
        Some(Message::Follow(series))
    } else {
        None
    }
}

pub fn follow_control(
    root: &State,
    series: SeriesID,
) -> Element<'_, DomainMessage> {
    let state = &root.domains.ui.state.channels.personal;
    let c = PresentationContext::new(root);
    if let Some(attempt) = state.pending_follow(series) {
        return if attempt.phase == WritePhase::Pending {
            c.muted("Following…", 24.0).into()
        } else {
            column![
                c.muted("Follow isn’t confirmed.", 24.0),
                controls::action(
                    c,
                    "Retry Follow",
                    Message::RetryWrite(attempt.command_id),
                    true,
                    false
                )
            ]
            .spacing(c.scale(12.0))
            .into()
        };
    }
    if state.capability_checked
        && !state.limits.as_ref().is_some_and(|l| l.follow)
    {
        return c
            .muted("Follow isn’t available on this server.", 24.0)
            .into();
    }
    if let Some(error) = &state.following.error {
        return column![
            c.muted(error, 24.0),
            controls::action(
                c,
                "Check Follow status",
                Message::RefreshFollowing,
                true,
                false
            )
        ]
        .spacing(c.scale(12.0))
        .into();
    }
    let Some(action) = available_action(state, series) else {
        return c.muted("Checking Follow status…", 24.0).into();
    };
    let following = matches!(action, Message::OpenFollowing(_));
    let mut content = column![controls::action(
        c,
        if following {
            "Following · Open channel"
        } else {
            "Follow"
        },
        action,
        true,
        following
    )]
    .spacing(c.scale(12.0));
    if let Some(failure) = state
        .writes
        .values()
        .find(|attempt| {
            attempt.phase == WritePhase::Rejected
                && state.follow_attempt_matches(attempt, series)
        })
        .and_then(|attempt| attempt.failure.as_ref())
    {
        content = content.push(c.muted(failure.to_string(), 22.0));
    }
    content.into()
}
