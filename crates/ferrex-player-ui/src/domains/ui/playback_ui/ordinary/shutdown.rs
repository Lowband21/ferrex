//! App quit stops normal message delivery before native teardown. Only drain
//! the current, already-authorized local writer, without replaying UI effects.
use super::*;
use ferrex_player_playback::{
    channel_mode::OrdinaryObservationQueue, update::ordinary_shutdown_queue,
};

/// Freeze the decoder observation synchronously. The app supplies a single
/// wall-clock budget for the returned future and can drop it at any point.
pub fn prepare_shutdown(
    state: &mut State,
) -> Option<impl Future<Output = ()> + Send + 'static + use<>> {
    let ctl = &state.ordinary_playback;
    let binding = ctl.connected_issued.as_ref()?;
    if !ctl.finish.owns(binding.delivery_id)
        || !ctl.scope.as_ref()?.is_current(state)
        || !cues::local(state)
        || ctl.connected.is_some()
        || ctl.connected_eof.is_some()
    {
        return None;
    }
    let api = ctl.api.clone()?;
    api.check_current().ok()?;
    let queue =
        ordinary_shutdown_queue(&mut state.domains.player.state, binding)?;
    let mut pending = None;
    let away = ctl.server_away();
    for write in ctl
        .writes
        .values()
        .filter(|write| write.request.binding.viewing_id == binding.viewing_id)
    {
        // A refused write still requires explicit Retry. One that waits for
        // the server gets another chance here. A running HTTP call can race
        // us, so replay exactly its prepared command for the receipt.
        if !write.sending && !away || queue.pending() != Some(&write.request) {
            return None;
        }
        pending = Some(write.prepared.clone());
    }
    Some(drain(queue, move |request| {
        let prepared = pending
            .take()
            .map_or_else(|| api.prepare_ordinary_observation(request), Ok);
        let api = api.clone();
        async move { api.execute(&prepared?).await }
    }))
}

async fn drain<F>(
    mut queue: OrdinaryObservationQueue,
    mut submit: impl FnMut(&OrdinaryViewingObservationRequest) -> F,
) where
    F: Future<Output = PersonalResult<OrdinaryViewingReceipt>>,
{
    while let Some(request) = queue.dispatch() {
        let Ok(receipt) = submit(&request).await else {
            break;
        };
        if !queue.acknowledge(&request, &receipt) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use ferrex_player_playback::channel_mode::OrdinaryEngineObservation;

    fn pending(binding: &OrdinaryViewingBinding) -> OrdinaryObservationQueue {
        let mut queue = OrdinaryObservationQueue::new(binding.clone());
        let sample = OrdinaryEngineObservation {
            local_engine_generation: 7,
            event_sequence: 3,
            position_ms: 95_000,
            duration_ms: Some(100_000),
            terminal: OrdinaryViewingTerminal::Heartbeat,
        };
        assert!(queue.capture(sample.clone()));
        queue.dispatch().unwrap();
        assert!(queue.capture(OrdinaryEngineObservation {
            terminal: OrdinaryViewingTerminal::Stop,
            ..sample
        }));
        queue
    }

    #[tokio::test]
    async fn shutdown_advances_only_after_the_pending_receipt() {
        let (_, _, binding) = fixture().await;
        let queue = pending(&binding);
        for valid in [false, true] {
            let mut sent = vec![];
            drain(queue.clone(), |request| {
                sent.push(request.clone());
                std::future::ready(Ok(OrdinaryViewingReceipt {
                    command_id: if valid {
                        request.command_id
                    } else {
                        Uuid::new_v4()
                    },
                    viewing_id: binding.viewing_id,
                    accepted_event_sequence: request.event_sequence,
                    viewing_revision: request.expected_viewing_revision + 1,
                    ordinary_watch_revision: 2,
                    global_watch_revision: 1,
                    completion_applied: false,
                    playback_closed: request.terminal
                        == OrdinaryViewingTerminal::Stop,
                }))
            })
            .await;
            assert_eq!(sent.first(), queue.pending());
            assert_eq!(sent.len(), if valid { 2 } else { 1 });
            if valid {
                assert_eq!(sent[1].terminal, OrdinaryViewingTerminal::Stop);
                assert_eq!(sent[1].expected_viewing_revision, 2);
            }
        }
    }

    #[tokio::test]
    async fn shutdown_respects_account_fences_and_explicit_retry() {
        let (mut state, begin, binding) = fixture().await;
        let queue = pending(&binding);
        let request = queue.pending().unwrap().clone();
        state
            .domains
            .player
            .state
            .ordinary_observations
            .insert(binding.delivery_id, queue);
        state.ordinary_playback.connected_issued = Some(binding.clone());
        assert!(prepare_shutdown(&mut state).is_none());
        finish::opened(&mut state, &binding, 1, false);
        assert!(prepare_shutdown(&mut state).is_some());
        state.ordinary_playback.writes.insert(
            binding.delivery_id,
            Write {
                prepared: begin
                    .api
                    .prepare_ordinary_observation(&request)
                    .unwrap(),
                api: begin.api,
                request,
                sending: false,
            },
        );
        assert!(prepare_shutdown(&mut state).is_none());
        let lost = PersonalChannelError {
            code: PersonalChannelCode::Transport,
            delivery: PersonalDelivery::Uncertain,
            status: None,
            message: None,
        };
        drop(outage::wait(&mut state, lost, false));
        assert!(prepare_shutdown(&mut state).is_some());
        state.ordinary_playback.outage = None;
        state
            .ordinary_playback
            .writes
            .get_mut(&binding.delivery_id)
            .unwrap()
            .sending = true;
        assert!(prepare_shutdown(&mut state).is_some());
        state.domains.auth.state.is_authenticated = false;
        assert!(prepare_shutdown(&mut state).is_none());
    }
}
