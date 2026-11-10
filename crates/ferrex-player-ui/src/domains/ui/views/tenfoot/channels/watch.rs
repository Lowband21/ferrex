use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        Message, PersonalState, PresentationContext,
        model::{GlobalItem, ReadTarget, WritePhase},
    },
    domains::ui::views::detail::page,
    state::State,
};
use ferrex_model::MediaID;
use ferrex_presentation::{
    Availability,
    detail_page::{
        self, ActionGroup, DetailEffect, DetailFacts, DetailKind,
        PlaybackFacts, WatchCommand,
    },
    play_intent::Readiness,
};
use iced::{
    Element, Length,
    widget::{column, container, row, scrollable},
};

/// One watch action of the shared detail page (D11), as the ten-foot shows
/// it: Rust's label, and either the message it sends or why it is disabled.
#[derive(Debug, Clone)]
pub(super) struct WatchAction {
    pub(super) label: String,
    pub(super) message: Message,
    pub(super) reason: Option<String>,
}

/// The Rust watch actions for the record `verified` (when every fence
/// holds), with their Availability and copy (D5, D11). No watch mutation.
pub(super) fn actions(
    state: &PersonalState,
    id: MediaID,
    verified: Option<&GlobalItem>,
    readiness: Readiness,
) -> Vec<WatchAction> {
    // The ten-foot record's controls are keyed by personal-channel messages;
    // Clear progress is a playback write, so it is not offered here.
    let Some(watch) = page::personal_watch_facts(state, id, verified, false)
    else {
        return Vec::new();
    };
    let view = detail_page::project(&DetailFacts {
        kind: match id {
            MediaID::Episode(_) => DetailKind::Episode,
            _ => DetailKind::Movie,
        },
        playback: PlaybackFacts::NoPlayback,
        watch: Some(watch.facts),
        save: None,
        readiness,
        policy: crate::domains::ui::playback_ui::start::RESUME_POLICY,
        mpv: false,
        recovery: Vec::new(),
        sections: Vec::new(),
    });
    let retry = state.pending_manual(id).map(|attempt| attempt.command_id);
    view.actions
        .into_iter()
        .filter(|action| action.group == ActionGroup::Watch)
        .filter_map(|action| {
            let DetailEffect::Watch { command } = action.effect else {
                return None;
            };
            let message = match command {
                WatchCommand::MarkWatched => Message::Mark(id, true),
                WatchCommand::MarkUnwatched => Message::Mark(id, false),
                WatchCommand::Undo => Message::Undo(id),
                WatchCommand::Reload => Message::RefreshWatch(id),
                WatchCommand::RetryWrite => Message::RetryWrite(retry?),
                // The ten-foot record carries no saved progress to clear.
                WatchCommand::ClearProgress => return None,
            };
            let reason = match action.availability {
                Availability::Enabled => None,
                Availability::Disabled { reason } => Some(reason.en),
            };
            Some(WatchAction {
                label: action.label.en,
                message,
                reason,
            })
        })
        .collect()
}

/// The detail owner binds the authorized Movie/Episode WatchContext lifetime.
/// Rendering only projects canonical watch state and existing action identities.
pub fn watch_control(
    root: &State,
    media: MediaID,
) -> Element<'_, DomainMessage> {
    content(
        root,
        &root.domains.ui.state.channels.personal,
        PresentationContext::new(root),
        media,
    )
}

fn content<'a>(
    root: &'a State,
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    id: MediaID,
) -> Element<'a, DomainMessage> {
    let pending = state.pending_manual(id);
    let mut content = column![].spacing(c.scale(24.0));
    if let Some(error) = &state.watch_error {
        content = content.push(c.muted(error, 24.0));
    }
    // D11: the shared action set, with Updating… while a write is pending and
    // the Rust reason under any disabled action.
    let shared = actions(
        state,
        id,
        page::verified_watch_item(root, id),
        page::readiness(root),
    );
    let mut controls = row![].spacing(c.scale(16.0));
    let mut reasons = Vec::new();
    for action in shared {
        controls = controls.push(super::controls::action(
            c,
            action.label,
            action.message,
            action.reason.is_none(),
            false,
        ));
        reasons.extend(action.reason);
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
    content = content.push(controls.wrap());
    reasons.dedup();
    for reason in reasons {
        content = content.push(c.muted(reason, 24.0));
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
    if pending.is_some_and(|attempt| attempt.phase != WritePhase::Pending) {
        content = content.push(c.muted("Watch update unconfirmed", 24.0));
    } else if pending.is_none() {
        for attempt in state.writes.values().filter(|attempt| {
            attempt.phase == WritePhase::Rejected
                && state.manual_attempt_matches(attempt, id)
        }) {
            if let Some(error) = &attempt.failure {
                content = content.push(c.muted(error.to_string(), 24.0));
            }
        }
    }
    content.into()
}

pub(super) fn view<'a>(
    root: &'a State,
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
        .push(self::content(root, state, c, id))
        .push(controls::errors(state, c))
        .push(controls::action(c, "Back", Message::Back, true, false));
    container(scrollable(content))
        .padding(c.scale(32.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.background))
        .into()
}
