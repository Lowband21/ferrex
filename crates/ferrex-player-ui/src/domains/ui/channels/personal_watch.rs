//! Reusable Movie/Episode watch controls. The detail owner binds WatchContext;
//! reads and actions stay in the feature reducer and never navigate or play.
use super::{Message, PersonalState, model::*, visual::Context};
use ferrex_model::MediaID;
use iced::{
    Element,
    widget::{column, row},
};

pub fn watch_control(
    state: &PersonalState,
    root: &crate::state::State,
    media: MediaID,
) -> Element<'static, Message> {
    controls(state, Context::new(root), media)
}

pub(super) fn controls(
    state: &PersonalState,
    c: Context<'_>,
    media: MediaID,
) -> Element<'static, Message> {
    let mut content = column![].spacing(c.scale(10.0));
    if let Some(error) = &state.watch_error {
        content = content.push(c.muted(error.clone(), 15.0)).push(c.action(
            "Reload watch record",
            Message::RefreshWatch(media),
            true,
            false,
        ));
    }
    let Some(item) = state.global.get(&media) else {
        return content
            .push(c.muted(
                if state.watch_error.is_some() {
                    "Watch record unavailable."
                } else {
                    "Loading watch record…"
                },
                15.0,
            ))
            .into();
    };
    content = content
        .push(c.label(if item.watched { "Watched" } else { "Unwatched" }, 22.0))
        .push(c.label(
            format!("{} completed viewings", item.completion_count),
            18.0,
        ));
    let pending = state.pending_manual(media);
    let can_start = pending.is_none() && !state.manual_needs_refresh(media);
    let supported = state
        .limits
        .as_ref()
        .is_some_and(|limits| limits.manual_watch);
    content = content.push(
        row![
            c.action(
                "Mark watched",
                Message::Mark(media, true),
                supported && can_start,
                true
            ),
            c.action(
                "Mark unwatched",
                Message::Mark(media, false),
                supported && can_start,
                false
            ),
        ]
        .spacing(c.scale(12.0))
        .wrap(),
    );
    if !supported {
        content = content.push(
            c.muted("Watch actions aren’t available on this server.", 12.0),
        );
    }
    if state.manual_receipt(media).is_some()
        && state
            .limits
            .as_ref()
            .is_some_and(|limits| limits.manual_watch && limits.undo)
    {
        content = content.push(c.action(
            "Undo last action",
            Message::Undo(media),
            can_start,
            false,
        ));
    }
    if let Some(attempt) = pending {
        let status: Element<'static, Message> = if attempt.phase
            == WritePhase::Pending
        {
            c.muted("Saving watch action…", 15.0).into()
        } else {
            row![
                c.muted("This watch action isn’t confirmed. Retry uses the same request.", 15.0),
                c.action("Retry watch action", Message::RetryWrite(attempt.command_id), true, true),
            ].spacing(c.scale(12.0)).into()
        };
        content = content.push(status);
    } else {
        let mut rejected = false;
        for attempt in state.writes.values().filter(|attempt| {
            attempt.phase == WritePhase::Rejected
                && state.manual_attempt_matches(attempt, media)
        }) {
            rejected = true;
            if let Some(error) = &attempt.failure {
                content = content.push(c.muted(error.to_string(), 15.0));
            }
        }
        if rejected {
            content = content.push(c.action(
                "Reload watch record",
                Message::RefreshWatch(media),
                true,
                false,
            ));
        }
    }
    content.into()
}
