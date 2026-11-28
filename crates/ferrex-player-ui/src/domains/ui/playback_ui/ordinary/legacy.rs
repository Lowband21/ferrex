//! Provenance for the existing compatibility reporter. The playback port has no
//! state parameter, so its returned task is stamped by the root player adapter
//! before it can be queued. No current state is substituted when it later runs.
use super::*;
use crate::domains::media::messages::MediaMessage;
use ferrex_model::MediaID;
use ferrex_player_playback::contract::BackendKind;
use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct Stamp {
    scope: Scope,
    delivery: Uuid,
    media: MediaID,
    attempt: u64,
    generation: u64,
}
#[derive(Debug, Clone)]
pub enum Message {
    Emit {
        stamp: Option<Stamp>,
        media: MediaID,
        position: f64,
        duration: f64,
    },
    Completed {
        stamp: Stamp,
        value: MediaMessage,
    },
}
#[derive(Debug)]
struct Delivery {
    media: MediaID,
    attempt: u64,
    generations: HashSet<u64>,
}
#[derive(Debug, Default)]
pub(super) struct Registry {
    current: Option<Uuid>,
    deliveries: HashMap<Uuid, Delivery>,
    order: VecDeque<Uuid>,
}
impl Registry {
    pub(super) fn revoke(&mut self, media: MediaID) {
        self.deliveries
            .retain(|_, delivery| delivery.media != media);
        self.order.retain(|id| self.deliveries.contains_key(id));
        if self
            .current
            .is_some_and(|id| !self.deliveries.contains_key(&id))
        {
            self.current = None;
        }
    }
    fn permits(&self, stamp: &Stamp, media: MediaID) -> bool {
        stamp.media == media
            && self
                .deliveries
                .get(&stamp.delivery)
                .is_some_and(|delivery| {
                    delivery.media == media
                        && delivery.attempt == stamp.attempt
                        && delivery.generations.contains(&stamp.generation)
                })
    }
}

/// Capture before invoking playback: Stop changes its attempt and resets the
/// decoder while constructing the final progress task.
pub(crate) fn capture(state: &mut State) -> Option<Stamp> {
    let scope = Scope::capture(state)?;
    let player = &state.domains.player.state;
    if player.identified_playback.is_some()
        || player.pending_identified_playback.is_some()
    {
        return None;
    }
    let media = player.current_media_id?;
    let attempt = player.playback_attempt;
    let generation = player.playback_generation.get();
    let registry = &mut state.ordinary_playback.legacy;
    let delivery = registry.current?;
    let admitted = registry.deliveries.get_mut(&delivery)?;
    if admitted.media != media || admitted.attempt != attempt {
        return None;
    }
    admitted.generations.insert(generation);
    Some(Stamp {
        scope,
        delivery,
        media,
        attempt,
        generation,
    })
}

/// Only a real accepted compatibility start/load establishes a fresh delivery.
/// Stopped/reset state cannot mint a token from an incremented attempt.
/// External mpv stays live from process exit, which drops the handle but keeps
/// the final snapshot, until ExternalPlaybackEnded reports it and clears both.
pub(crate) fn after_player_update(state: &mut State) {
    let player = &state.domains.player.state;
    if player.identified_playback.is_some()
        || player.pending_identified_playback.is_some()
        || !(player.is_loading_video
            || player.is_resolving_stream_url
            || player.video_opt.is_some()
            || player.external_mpv_handle.is_some()
            || player.external_mpv_snapshot.as_ref().is_some_and(|s| {
                s.target.backend == BackendKind::ExternalMpv
                    && s.generation == player.playback_generation
            }))
    {
        state.ordinary_playback.legacy.current = None;
        return;
    }
    let Some(media) = player.current_media_id else {
        return;
    };
    let attempt = player.playback_attempt;
    let Some(scope) = Scope::capture(state) else {
        return;
    };
    let registry = &mut state.ordinary_playback.legacy;
    if registry
        .current
        .and_then(|id| registry.deliveries.get(&id))
        .is_some_and(|delivery| {
            delivery.media == media && delivery.attempt == attempt
        })
    {
        return;
    }
    registry.revoke(media);
    let delivery = Uuid::new_v4();
    registry.deliveries.insert(
        delivery,
        Delivery {
            media,
            attempt,
            generations: HashSet::new(),
        },
    );
    registry.order.push_back(delivery);
    registry.current = Some(delivery);
    while registry.order.len() > 64 {
        if let Some(old) = registry.order.pop_front() {
            registry.deliveries.remove(&old);
        }
    }
    if state.ordinary_playback.scope.is_none() {
        state.ordinary_playback.scope = Some(scope);
    }
}

pub(crate) fn wrap(
    stamp: Option<Stamp>,
    value: DomainMessage,
) -> DomainMessage {
    match value {
        DomainMessage::Media(MediaMessage::SendProgressUpdateWithData(
            media,
            position,
            duration,
        )) => super::message(super::Message::Legacy(Message::Emit {
            stamp,
            media,
            position,
            duration,
        })),
        value => value,
    }
}
fn media(state: &mut State, value: MediaMessage) -> DomainUpdateResult {
    crate::domains::media::update::update_media(
        &mut state.domains.media.state,
        value,
    )
}
pub(super) fn update(state: &mut State, value: Message) -> DomainUpdateResult {
    match value {
        Message::Emit {
            stamp: Some(stamp),
            media: target,
            position,
            duration,
        } if stamp.scope.is_current(state)
            && state.ordinary_playback.legacy.permits(&stamp, target) =>
        {
            let mut update = media(
                state,
                MediaMessage::SendProgressUpdateWithData(
                    target, position, duration,
                ),
            );
            update.task = update.task.map(move |value| match value {
                DomainMessage::Media(
                    value @ (MediaMessage::ProgressUpdateSent(..)
                    | MediaMessage::ProgressUpdateFailed),
                ) => {
                    super::message(super::Message::Legacy(Message::Completed {
                        stamp: stamp.clone(),
                        value,
                    }))
                }
                value => value,
            });
            update
        }
        Message::Completed { stamp, value }
            if stamp.scope.is_current(state)
                && state
                    .ordinary_playback
                    .legacy
                    .permits(&stamp, stamp.media) =>
        {
            let successful =
                matches!(value, MediaMessage::ProgressUpdateSent(..));
            let mut update = media(state, value);
            if successful {
                crate::domains::ui::library_ui::all_libraries::invalidate(
                    state,
                );
                update.task = Task::batch([
                    update.task,
                    channels::personal_root::invalidate(state),
                ]);
            }
            update
        }
        _ => DomainUpdateResult::task(Task::none()),
    }
}

#[cfg(test)]
mod tests;
