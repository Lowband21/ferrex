use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        Message, PersonalState, PresentationContext,
        model::{ReadTarget, WritePhase},
    },
    state::State,
};
use ferrex_model::MediaID;
use iced::{
    Element, Length,
    widget::{column, container, row, scrollable},
};

/// Capability and current receipt admission for manual actions. No watch mutation.
pub(super) fn actions(
    state: &PersonalState,
    id: MediaID,
) -> Vec<(&'static str, Message)> {
    if state.authority.is_none()
        || state.global.get(&id).is_none()
        || state.pending_manual(id).is_some()
        || state.manual_needs_refresh(id)
    {
        return Vec::new();
    }
    let Some(limits) = &state.limits else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    if limits.manual_watch {
        actions.extend([
            ("Mark watched", Message::Mark(id, true)),
            ("Mark unwatched", Message::Mark(id, false)),
        ]);
    }
    if limits.manual_watch && limits.undo && state.manual_receipt(id).is_some()
    {
        actions.push(("Undo last action", Message::Undo(id)));
    }
    actions
}

/// The detail owner binds the authorized Movie/Episode WatchContext lifetime.
/// Rendering only projects canonical watch state and existing action identities.
pub fn watch_control(
    root: &State,
    media: MediaID,
) -> Element<'_, DomainMessage> {
    content(
        &root.domains.ui.state.channels.personal,
        PresentationContext::new(root),
        media,
    )
}

fn content<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    id: MediaID,
) -> Element<'a, DomainMessage> {
    let pending = state.pending_manual(id);
    let mut content = column![].spacing(c.scale(24.0));
    let mut reload = state.watch_error.is_some();
    if let Some(error) = &state.watch_error {
        content = content.push(c.muted(error, 24.0));
    }
    if let Some(item) = state.global.get(&id) {
        content = content
            .push(c.label(
                if item.watched { "Watched" } else { "Unwatched" },
                30.0,
            ))
            .push(c.muted(
                format!("{} completed viewings", item.completion_count),
                26.0,
            ));
        let mut controls = row![].spacing(c.scale(16.0));
        for (label, action) in actions(state, id) {
            controls = controls
                .push(super::controls::action(c, label, action, true, false));
        }
        content = content.push(controls.wrap());
    } else {
        content = content.push(c.muted(
            if state.reads.in_flight(&ReadTarget::Watch(id)) {
                "Loading watch record…"
            } else {
                "Watch record is unavailable."
            },
            26.0,
        ));
    }
    if !state
        .limits
        .as_ref()
        .is_some_and(|limits| limits.manual_watch)
    {
        content = content.push(
            c.muted("Manual watch actions unavailable on this server", 24.0),
        );
    }
    if let Some(attempt) = pending {
        content = content.push(c.muted(
            if attempt.phase == WritePhase::Pending {
                "Saving watch action…"
            } else {
                "Watch update unconfirmed"
            },
            24.0,
        ));
        if attempt.phase != WritePhase::Pending {
            content = content.push(controls::action(
                c,
                "Retry watch action",
                Message::RetryWrite(attempt.command_id),
                true,
                false,
            ));
        }
    } else {
        for attempt in state.writes.values().filter(|attempt| {
            attempt.phase == WritePhase::Rejected
                && state.manual_attempt_matches(attempt, id)
        }) {
            reload = true;
            if let Some(error) = &attempt.failure {
                content = content.push(c.muted(error.to_string(), 24.0));
            }
        }
    }
    if reload {
        content = content.push(controls::action(
            c,
            "Reload",
            Message::RefreshWatch(id),
            true,
            false,
        ));
    }
    content.into()
}

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    id: MediaID,
) -> Element<'a, DomainMessage> {
    let mut content =
        column![c.label("Watch record", 40.0)].spacing(c.scale(24.0));
    // Never use an unrelated retained ordinary Browse selection for this target.
    if let Some(item) = state
        .boards
        .values()
        .filter_map(|board| board.current.as_ref())
        .flat_map(|turn| &turn.items)
        .find(|item| item.media_id == id)
    {
        content = content.push(c.label(&item.title, 32.0));
        if let Some(subtitle) = c.item_subtitle(item) {
            content = content.push(c.muted(subtitle, 26.0));
        }
    }
    content = content
        .push(self::content(state, c, id))
        .push(controls::errors(state, c))
        .push(controls::action(c, "Back", Message::Back, true, false));
    container(scrollable(content))
        .padding(c.scale(32.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.background))
        .into()
}
