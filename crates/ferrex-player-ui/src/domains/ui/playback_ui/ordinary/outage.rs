//! A server that restarts is away for a moment. It knows every command that it
//! has already carried out, and answers it the same way again. So a request
//! without a decision is sent once more until there is one, and the viewer
//! hears of it only if that takes too long.
use super::*;
pub(crate) use ferrex_player_playback::PATIENCE;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub(super) struct Outage {
    /// When the first request got no decision.
    pub(super) since: Instant,
    tries: usize,
    /// The pause before the next attempt. Without one, it is on its way.
    pub(super) pause: Option<Uuid>,
    /// The report of a connected receiver is among those that wait.
    boundary: bool,
}

/// Nobody decided about the request. The server was away or is starting, or it
/// could not take the request just now.
pub(super) fn undecided(error: &PersonalChannelError) -> bool {
    if error.delivery == PersonalDelivery::NotDispatched {
        return false;
    }
    match error.status {
        // The connection renews the login. If it cannot, the session ends and
        // takes all of this with it.
        Some(401 | 408 | 425 | 429) => true,
        Some(status) if status >= 500 => status != 501,
        _ => error.code == PersonalChannelCode::Transport,
    }
}

/// Keep what got no decision, and ask again after a pause.
pub(super) fn wait(
    state: &mut State,
    error: PersonalChannelError,
    boundary: bool,
) -> Task<DomainMessage> {
    let away = state.connection.away();
    let ctl = &mut state.ordinary_playback;
    // A place can be saved late behind a film that goes on. Only a server
    // that is there and still does not take it is worth a word.
    let matters = ctl.starting() || !away;
    let outage = ctl.outage.get_or_insert_with(|| Outage {
        since: Instant::now(),
        tries: 0,
        pause: None,
        boundary: false,
    });
    outage.boundary |= boundary;
    let late = outage.since.elapsed() >= PATIENCE;
    if late && matters {
        ctl.error = Some(error);
    }
    if outage.pause.is_some() {
        return Task::none();
    }
    let seconds = match outage.tries {
        _ if late => 20,
        0 => 1,
        1 => 2,
        2 => 4,
        _ => 5,
    };
    let pause = Uuid::new_v4();
    outage.tries += 1;
    outage.pause = Some(pause);
    Task::perform(
        async move { tokio::time::sleep(Duration::from_secs(seconds)).await },
        move |()| message(Message::Again(pause)),
    )
}

/// A pause is over.
pub(super) fn again(state: &mut State, pause: Uuid) -> Task<DomainMessage> {
    let ctl = &state.ordinary_playback;
    if ctl.outage.is_none_or(|outage| outage.pause != Some(pause)) {
        return Task::none();
    }
    resend(state)
}

/// Ask for every decision that is still open.
pub(super) fn resend(state: &mut State) -> Task<DomainMessage> {
    Task::batch([release(state), drain(state)])
}

/// The server answers. Whatever else waits need not sit out its pause. Take
/// the answered request out first, or a refusal would repeat itself.
pub(super) fn answered(state: &mut State) -> Task<DomainMessage> {
    if state.ordinary_playback.outage.is_none() {
        return Task::none();
    }
    Task::batch([crate::connection::hurry(state), release(state)])
}

/// Send the reports that wait. A start follows with the next `drain`.
fn release(state: &mut State) -> Task<DomainMessage> {
    let ctl = &mut state.ordinary_playback;
    let boundary = ctl.outage.as_mut().is_some_and(|outage| {
        outage.pause = None;
        std::mem::take(&mut outage.boundary)
    });
    if boundary && let Some(connected) = &mut ctl.connected {
        connected.submit = true;
    }
    if let Some(begin) = &mut ctl.begin {
        begin.held = false;
    }
    let deliveries: Vec<_> = ctl.writes.keys().copied().collect();
    Task::batch(
        deliveries
            .into_iter()
            .map(|delivery| submit_sample(state, delivery)),
    )
}

/// Once nothing waits or is on its way, the next failure is a new one.
pub(super) fn settle(ctl: &mut Controller) {
    let asking = ctl.begin.as_ref().is_some_and(|begin| begin.sending)
        || ctl.writes.values().any(|write| write.sending);
    if !asking && ctl.outage.is_some_and(|outage| outage.pause.is_none()) {
        ctl.outage = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use ferrex_player_playback::channel_mode::{
        OrdinaryEngineObservation, OrdinaryObservationQueue,
    };
    use ferrex_presentation::connection_lifecycle::ConnectionFailure;

    fn error(
        code: PersonalChannelCode,
        status: Option<u16>,
    ) -> PersonalChannelError {
        PersonalChannelError {
            code,
            delivery: PersonalDelivery::Uncertain,
            status,
            message: None,
        }
    }

    fn lost() -> PersonalChannelError {
        error(PersonalChannelCode::Transport, None)
    }

    /// The film reported a place, and the report is on its way.
    fn reported(
        state: &mut State,
        binding: &OrdinaryViewingBinding,
        terminal: OrdinaryViewingTerminal,
    ) -> OrdinaryViewingObservationRequest {
        let mut queue = OrdinaryObservationQueue::new(binding.clone());
        assert!(queue.capture(OrdinaryEngineObservation {
            local_engine_generation: 3,
            event_sequence: 7,
            position_ms: 95_000,
            duration_ms: Some(100_000),
            terminal,
        }));
        let request = queue.dispatch().unwrap();
        state
            .domains
            .player
            .state
            .ordinary_observations
            .insert(binding.delivery_id, queue);
        drop(observe(state, request.clone()));
        request
    }

    fn receipt(
        request: &OrdinaryViewingObservationRequest,
    ) -> OrdinaryViewingReceipt {
        OrdinaryViewingReceipt {
            command_id: request.command_id,
            viewing_id: request.binding.viewing_id,
            accepted_event_sequence: request.event_sequence,
            viewing_revision: 2,
            ordinary_watch_revision: 2,
            global_watch_revision: 1,
            completion_applied: false,
            playback_closed: request.terminal
                != OrdinaryViewingTerminal::Heartbeat,
        }
    }

    fn pause(state: &State) -> Uuid {
        state.ordinary_playback.outage.unwrap().pause.unwrap()
    }

    #[tokio::test]
    async fn the_next_title_starts_by_itself_after_a_lost_report() {
        let (mut state, mut begin, binding) = fixture().await;
        let request =
            reported(&mut state, &binding, OrdinaryViewingTerminal::Eof);
        begin.sending = false;
        state.ordinary_playback.begin = Some(begin);
        let delivery = binding.delivery_id;
        drop(update(&mut state, Message::Observed(delivery, Err(lost()))));
        // Nothing to see and nothing to do for the viewer.
        assert!(!state.ordinary_playback.retry_available());
        assert!(state.ordinary_playback.server_away());
        // A pause that is no longer the current one sends nothing.
        drop(update(&mut state, Message::Again(Uuid::new_v4())));
        assert!(!state.ordinary_playback.writes[&delivery].sending);

        let over = pause(&state);
        drop(update(&mut state, Message::Again(over)));
        let write = &state.ordinary_playback.writes[&delivery];
        assert!(write.sending);
        assert_eq!(write.prepared.command_id(), request.command_id);
        assert!(!state.ordinary_playback.begin.as_ref().unwrap().sending);

        drop(update(
            &mut state,
            Message::Observed(delivery, Ok(receipt(&request))),
        ));
        assert!(state.ordinary_playback.writes.is_empty());
        assert!(state.ordinary_playback.begin.as_ref().unwrap().sending);
        cancel_pending(&mut state);
        drop(synchronize(&mut state));
        assert!(!state.ordinary_playback.server_away());
    }

    #[tokio::test]
    async fn a_start_without_an_answer_repeats_its_own_command() {
        let (mut state, begin, _) = fixture().await;
        let command = begin.request.command_id;
        state.ordinary_playback.begin = Some(begin);
        for _ in 0..3 {
            drop(update(&mut state, Message::Began(command, Err(lost()))));
            assert!(!state.ordinary_playback.retry_available());
            // Other messages do not cut the pause short.
            drop(synchronize(&mut state));
            assert!(!state.ordinary_playback.begin.as_ref().unwrap().sending);

            let over = pause(&state);
            drop(update(&mut state, Message::Again(over)));
            let begin = state.ordinary_playback.begin.as_ref().unwrap();
            assert!(begin.sending);
            assert_eq!(begin.prepared.as_ref().unwrap().command_id(), command);
        }
        // The connection is back before the pause is over.
        drop(update(&mut state, Message::Began(command, Err(lost()))));
        let over = pause(&state);
        drop(server_answers(&mut state));
        assert!(state.ordinary_playback.begin.as_ref().unwrap().sending);
        drop(update(&mut state, Message::Began(command, Err(lost()))));
        assert_ne!(pause(&state), over);
    }

    #[tokio::test]
    async fn the_viewer_hears_of_it_only_when_it_takes_too_long() {
        let (mut state, begin, _) = fixture().await;
        let command = begin.request.command_id;
        state.ordinary_playback.begin = Some(begin);
        drop(update(&mut state, Message::Began(command, Err(lost()))));
        assert!(!state.ordinary_playback.retry_available());
        let over = pause(&state);
        drop(update(&mut state, Message::Again(over)));
        state.ordinary_playback.outage.as_mut().unwrap().since =
            Instant::now().checked_sub(PATIENCE).unwrap();
        drop(update(&mut state, Message::Began(command, Err(lost()))));
        assert!(state.ordinary_playback.retry_available());
        // It goes on by itself all the same.
        let over = pause(&state);
        drop(update(&mut state, Message::Again(over)));
        assert!(state.ordinary_playback.begin.as_ref().unwrap().sending);
    }

    #[tokio::test]
    async fn a_place_saved_late_is_news_only_while_the_server_is_there() {
        for away in [true, false] {
            let (mut state, _, binding) = fixture().await;
            let delivery = binding.delivery_id;
            reported(&mut state, &binding, OrdinaryViewingTerminal::Heartbeat);
            if away {
                let gone = Err(ConnectionFailure::Network);
                drop(crate::connection::testing::reverify(&mut state, gone));
            }
            assert_eq!(state.connection.away(), away);
            drop(update(&mut state, Message::Observed(delivery, Err(lost()))));
            let over = pause(&state);
            drop(update(&mut state, Message::Again(over)));
            state.ordinary_playback.outage.as_mut().unwrap().since =
                Instant::now().checked_sub(PATIENCE).unwrap();
            drop(update(&mut state, Message::Observed(delivery, Err(lost()))));
            assert_eq!(state.ordinary_playback.retry_available(), !away);
            // Heard of or not, it goes on by itself.
            let over = pause(&state);
            drop(update(&mut state, Message::Again(over)));
            assert!(state.ordinary_playback.writes[&delivery].sending);
        }
    }

    #[tokio::test]
    async fn a_refusal_shows_at_once_and_is_not_repeated() {
        let (mut state, begin, binding) = fixture().await;
        let command = begin.request.command_id;
        state.ordinary_playback.begin = Some(begin);
        drop(update(&mut state, Message::Began(command, Err(lost()))));
        let over = pause(&state);
        drop(update(&mut state, Message::Again(over)));
        drop(update(
            &mut state,
            Message::Began(
                command,
                Err(error(PersonalChannelCode::Protocol, Some(404))),
            ),
        ));
        assert!(state.ordinary_playback.retry_available());
        for _ in 0..3 {
            drop(synchronize(&mut state));
            assert!(!state.ordinary_playback.begin.as_ref().unwrap().sending);
        }
        assert!(!state.ordinary_playback.server_away());

        cancel_pending(&mut state);
        reported(&mut state, &binding, OrdinaryViewingTerminal::Stop);
        drop(update(
            &mut state,
            Message::Observed(
                binding.delivery_id,
                Err(invalid(PersonalDelivery::Uncertain)),
            ),
        ));
        assert!(state.ordinary_playback.retry_available());
        assert!(!state.ordinary_playback.server_away());
    }

    #[test]
    fn only_a_missing_decision_is_asked_for_again() {
        use PersonalChannelCode::*;
        for (code, status, again) in [
            (Transport, None, true),
            (Transport, Some(200), true),
            (Protocol, Some(502), true),
            (Protocol, Some(503), true),
            (OtherServer("watch_retry".into()), Some(503), true),
            (Protocol, Some(429), true),
            (Authentication, Some(401), true),
            (Protocol, None, false),
            (Protocol, Some(404), false),
            (Unsupported, Some(501), false),
            (AccessDenied, Some(403), false),
            (
                OtherServer("watch_stale_observation".into()),
                Some(409),
                false,
            ),
        ] {
            let mut error = error(code, status);
            assert_eq!(undecided(&error), again, "{error:?}");
            // What was never sent waits for no answer.
            error.delivery = PersonalDelivery::NotDispatched;
            assert!(!undecided(&error), "{error:?}");
        }
    }
}
