//! One title's watch record, beside the channel that uses it. The page binds
//! WatchContext; reads and actions stay in the feature reducer and never
//! navigate or play. A title's own page has the watch bar instead.
use super::{Message, PersonalState, model::*, visual::Context};
use ferrex_model::MediaID;
use ferrex_player_kit::Icon;
use iced::{
    Element,
    widget::{column, row},
};

pub(super) fn controls(
    state: &PersonalState,
    c: Context<'_>,
    media: MediaID,
) -> Element<'static, Message> {
    let mut content = column![].spacing(c.scale(10.0));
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
        content = content.push(c.helper(
            Icon::Undo2,
            "Undo last action",
            Message::Undo(media),
            can_start,
        ));
    }
    if pending.is_some_and(|attempt| attempt.phase == WritePhase::Pending) {
        content = content.push(c.muted("Saving watch action…", 15.0));
    }
    content.into()
}
