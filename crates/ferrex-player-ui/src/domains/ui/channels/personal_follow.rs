//! Standard desktop series-detail control. Roots bind FollowContext on entry
//! and clear it on exit; membership is read from the designated channel.
use super::{Message, PersonalState, model::*, visual::Context};
use ferrex_model::SeriesID;
use iced::{
    Element,
    widget::{column, row},
};

pub fn follow_control(
    state: &PersonalState,
    root: &crate::state::State,
    series: SeriesID,
) -> Element<'static, Message> {
    let c = Context::new(root);
    if let Some(attempt) = state.pending_follow(series) {
        return match attempt.phase {
            WritePhase::Pending => c.muted("Following…", 15.0).into(),
            _ => row![
                c.muted("Follow isn’t confirmed.", 15.0),
                c.action(
                    "Retry Follow",
                    Message::RetryWrite(attempt.command_id),
                    true,
                    true
                )
            ]
            .spacing(c.scale(12.0))
            .into(),
        };
    }
    if let Some(error) = &state.following.error {
        return column![
            c.muted(error.clone(), 12.0),
            c.action(
                "Check Follow status",
                Message::RefreshFollowing,
                true,
                false
            )
        ]
        .spacing(c.scale(8.0))
        .into();
    }
    if !state.capability_checked
        || (!state.following.loaded && state.following.get(series).is_none())
    {
        return c.muted("Checking Follow status…", 15.0).into();
    }
    if !state.limits.as_ref().is_some_and(|l| l.follow) {
        return c
            .muted("Follow isn’t available on this server.", 15.0)
            .into();
    }
    if state.following.get(series).is_some() {
        return c.action(
            "Following · Open channel",
            Message::OpenFollowing(series),
            true,
            false,
        );
    }
    let mut content =
        column![c.action("Follow", Message::Follow(series), true, true)]
            .spacing(c.scale(8.0));
    if let Some(attempt) = state.writes.values().find(|a| {
        a.phase == WritePhase::Rejected
            && state.follow_attempt_matches(a, series)
    }) {
        if let Some(error) = &attempt.failure {
            content = content.push(c.muted(error.to_string(), 12.0));
        }
    }
    content.into()
}
