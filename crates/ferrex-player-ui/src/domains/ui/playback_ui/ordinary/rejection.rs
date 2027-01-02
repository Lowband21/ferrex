//! A stamped rejection can be final for a delivery. An uncertain response
//! always keeps the immutable command and every sample behind it, until it is
//! repeated by itself (see `outage`) or by Retry.
use super::*;
use crate::domains::ui::{feedback_ui::ToastNotification, types::ViewState};

pub(super) enum Stage {
    Begin,
    Observation,
}

pub(super) fn terminal(error: &PersonalChannelError, stage: Stage) -> bool {
    let PersonalChannelCode::OtherServer(code) = &error.code else {
        return false;
    };
    error.delivery == PersonalDelivery::Rejected
        && matches!(
            (error.status, code.as_str(), stage),
            (Some(404), "channel_target_unavailable", _)
                | (
                    Some(409),
                    "watch_viewing_unavailable" | "watch_counter_exhausted",
                    _
                )
                | (Some(400), "watch_observation_bounds", Stage::Observation)
                | (
                    Some(409),
                    "watch_stale_observation"
                        | "watch_viewing_binding_changed"
                        | "watch_engine_generation_changed"
                        | "watch_duplicate_observation"
                        | "watch_identity_changed",
                    Stage::Observation,
                )
                | (
                    Some(409),
                    "watch_viewing_resume_unavailable"
                        | "watch_receipt_reconcile_required"
                        | "watch_ending_changed"
                        | "watch_playback_owned_by_another_device",
                    Stage::Begin,
                )
        )
}

fn notice(state: &mut State, text: &'static str) {
    state.domains.ui.state.toast_manager.push(
        ToastNotification::warning(text),
        std::time::Duration::from_secs(8),
    );
}

fn retire(state: &mut State, binding: &OrdinaryViewingBinding) -> bool {
    // Removing just the HTTP write lets synchronize recreate it from the
    // decoder queue. Keep the identified binding as a fence against legacy
    // progress while this decoder is still playing.
    retain_identified_item(state, binding.media_id);
    let id = binding.delivery_id;
    state.ordinary_playback.finish.retire(id);
    if state
        .ordinary_playback
        .connected_issued
        .as_ref()
        .is_some_and(|b| b.delivery_id == id)
    {
        state.ordinary_playback.connected_issued = None;
    }
    let player = &mut state.domains.player.state;
    player.ordinary_observations.remove(&id);
    matches!(&player.identified_playback,
        Some(IdentifiedPlaybackBinding::Ordinary(b)) if b.delivery_id == id)
}

fn refresh(state: &mut State) -> Task<DomainMessage> {
    if state.ordinary_playback.writes.values().all(|w| w.sending)
        && state
            .ordinary_playback
            .begin
            .as_ref()
            .is_none_or(|b| b.sending || b.prepared.is_none())
    {
        state.ordinary_playback.error = None;
    }
    Task::batch([refresh_projection(state), drain(state)])
}

/// An explicit recovery has already closed its decoder. Return through the
/// regular attempt-checked navigation path, with no guessed restart position.
pub(super) fn abandon_recovery(state: &mut State) -> Task<DomainMessage> {
    super::super::intent::back(state);
    state.domains.media.state.pending_resume_position = None;
    let reset = update_player(state, PlayerMessage::ResetAfterStop);
    Task::batch([reset, super::super::update::nothing_follows(state)])
}

pub(super) fn begin(
    state: &mut State,
    begin: Begin,
    error: PersonalChannelError,
) -> Task<DomainMessage> {
    let recovering = begin.previous.as_ref().is_some_and(|b| retire(state, b))
        && state.domains.player.state.ordinary_recovery_pending;
    let mut exit = Task::none();
    if recovering || begin.deliver && begin.fence.is_current(state) {
        if !recovering {
            super::super::orders::refused_video(
                state,
                begin.start.attempt,
                begin.request.media_id,
            );
        }
        notice(
            state,
            match &error.code {
                PersonalChannelCode::OtherServer(code)
                    if code == "watch_playback_owned_by_another_device" =>
                {
                    "Playing on another device. Stop there before reopening this video."
                }
                PersonalChannelCode::OtherServer(code)
                    if code == "channel_target_unavailable" =>
                {
                    "This video is no longer available."
                }
                _ => {
                    "Watch history changed. Open the title again to use your latest position."
                }
            },
        );
        if recovering
            || matches!(
                state.domains.ui.state.view,
                ViewState::LoadingVideo { .. } | ViewState::Player
            )
        {
            exit = abandon_recovery(state);
        } else {
            super::super::intent::back(state);
            state.domains.media.state.pending_resume_position = None;
            let p = &mut state.domains.player.state;
            p.pending_resume_position = None;
            p.last_valid_position = 0.0;
            p.last_valid_duration = 0.0;
        }
    }
    Task::batch([exit, refresh(state)])
}

pub(super) fn observation(
    state: &mut State,
    binding: &OrdinaryViewingBinding,
) -> Task<DomainMessage> {
    let current = retire(state, binding);
    // A recovery may be waiting for the last sample to drain. Only cancel
    // the recovery for this delivery. A new user Play can still proceed.
    if state
        .ordinary_playback
        .begin
        .as_ref()
        .and_then(|b| b.previous.as_ref())
        .is_some_and(|b| b.delivery_id == binding.delivery_id)
    {
        state.ordinary_playback.begin = None;
    }
    let mut exit = Task::none();
    if current && state.domains.player.state.ordinary_recovery_pending {
        exit = abandon_recovery(state);
        notice(
            state,
            "Watch history changed. Open the title again to resume.",
        );
    } else if current {
        notice(
            state,
            "Watch history changed. Reopen this video to save your place.",
        );
        exit = cues::synchronize(state);
    } else {
        notice(
            state,
            "Your last position could not be saved. Refreshing watch history.",
        );
    }
    Task::batch([exit, refresh(state)])
}
