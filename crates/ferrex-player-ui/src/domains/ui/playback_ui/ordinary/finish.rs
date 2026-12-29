//! Finish is an ordinary manual watch command. Never infer it from a jump,
//! Next, a heartbeat, or an unacknowledged Stop. Keep the global item revision
//! from Begin or preflight, including across retries of the same command.
use super::*;
use crate::domains::ui::{feedback_ui::ToastNotification, messages::UiMessage};
use std::time::Duration;

#[derive(Debug, Default)]
pub(super) struct Controller {
    current: Option<Delivery>,
    operation: Option<Operation>,
    offer: Option<Offer>,
}

#[derive(Debug)]
struct Delivery {
    id: Uuid,
    viewing_id: Uuid,
    completion_recorded: bool,
    revision: u64,
    requested: bool,
    exit: bool,
}

#[derive(Debug, Clone, Copy)]
struct Offer {
    token: Uuid,
    media: MediaID,
    revision: u64,
    undo: Option<Uuid>,
}

#[derive(Debug)]
struct Operation {
    command_id: Uuid,
    media: MediaID,
    undo: Option<Uuid>,
    sending: bool,
    prepared: Option<PreparedPersonal<WatchCommandResponse>>,
}

#[derive(Debug, Clone)]
pub struct Event(Kind);
#[derive(Debug, Clone)]
enum Kind {
    Accept(Uuid),
    Revision(Uuid, Option<u64>),
    Completed(Uuid, PersonalResult<WatchCommandResponse>),
    Retry(Uuid),
}

impl Controller {
    pub(super) fn available(&self) -> bool {
        self.operation.is_none()
            && self
                .current
                .as_ref()
                .is_some_and(|c| !c.completion_recorded)
    }

    pub(super) fn retire(&mut self, delivery: Uuid) {
        if self.owns(delivery) {
            self.current = None;
        }
    }

    pub(super) fn owns(&self, delivery: Uuid) -> bool {
        self.current.as_ref().is_some_and(|c| c.id == delivery)
    }
}

fn request(kind: Kind) -> Message {
    Message::Finish(Box::new(Event(kind)))
}

fn press(kind: Kind) -> UiMessage {
    super::super::PlaybackMessage::Ordinary(request(kind)).into()
}

fn notice(state: &mut State, toast: ToastNotification) {
    state
        .domains
        .ui
        .state
        .toast_manager
        .push(toast, Duration::from_secs(12));
}

pub(super) fn opened(
    state: &mut State,
    binding: &OrdinaryViewingBinding,
    revision: u64,
    completion_recorded: bool,
) {
    let controller = &mut state.ordinary_playback.finish;
    // Rotating a delivery does not start a new viewing. Carry a receipt
    // through local recovery even when an older server omits the fact.
    let counted = controller.current.as_ref().is_some_and(|previous| {
        previous.viewing_id == binding.viewing_id
            && previous.completion_recorded
    });
    controller.current = Some(Delivery {
        id: binding.delivery_id,
        viewing_id: binding.viewing_id,
        completion_recorded: completion_recorded || counted,
        revision,
        requested: false,
        exit: false,
    });
    controller.offer = None;
}

pub(super) fn exiting(state: &mut State) {
    if !cues::local(state) {
        return;
    }
    if let Some(IdentifiedPlaybackBinding::Ordinary(b)) =
        &state.domains.player.state.identified_playback
        && let Some(current) = &mut state.ordinary_playback.finish.current
        && b.delivery_id == current.id
    {
        current.exit = true;
    }
}

pub(super) fn exit(state: &mut State, delivery: Uuid) -> Task<DomainMessage> {
    let controller = &mut state.ordinary_playback.finish;
    let Some(current) = &mut controller.current else {
        return Task::none();
    };
    if current.id != delivery
        || current.completion_recorded
        || current.requested
        || controller.operation.is_some()
    {
        return Task::none();
    }
    current.requested = true;
    update_player(state, PlayerMessage::Stop)
}

pub(super) fn observed(
    state: &mut State,
    observation: &OrdinaryViewingObservationRequest,
    receipt: &OrdinaryViewingReceipt,
) -> Task<DomainMessage> {
    let ctl = &mut state.ordinary_playback.finish;
    let Some(current) = ctl.current.as_mut().filter(|current| {
        current.id == observation.binding.delivery_id
            && current.viewing_id == receipt.viewing_id
    }) else {
        return Task::none();
    };
    // Unmapped viewings can earn their watch on an earlier heartbeat.
    // A subsequent Stop only reports a contribution made by that Stop.
    current.completion_recorded |= receipt.completion_applied;
    if !receipt.playback_closed {
        return Task::none();
    }
    let current = ctl.current.take().unwrap();
    if current.completion_recorded
        || observation.terminal != OrdinaryViewingTerminal::Stop
    {
        return Task::none();
    }
    let offer = Offer {
        token: Uuid::new_v4(),
        media: observation.binding.media_id,
        revision: current.revision,
        undo: None,
    };
    if current.requested {
        return prepare(state, offer);
    }
    // Keep early stops quiet. Even without a marker, near-end viewers may
    // explicitly finish from the exit notice or Continue Watching.
    if current.exit
        && observation.duration_ms.is_some_and(|d| {
            d > 0 && observation.position_ms >= d.saturating_mul(4) / 5
        })
    {
        ctl.offer = Some(offer);
        let title = catalog_title(state, offer.media)
            .unwrap_or_else(|| "this video".into());
        notice(
            state,
            ToastNotification::info(format!("Place saved · Finish {title}"))
                .on_press(press(Kind::Accept(offer.token))),
        );
    }
    Task::none()
}

pub(crate) fn can_offer(state: &State) -> bool {
    state.domains.player.state.idle()
        && !state.ordinary_playback.starting()
        && !pending_samples(state)
        && cues::local(state)
        && state
            .ordinary_playback
            .finish
            .operation
            .as_ref()
            .is_none_or(|op| !op.sending)
}

/// The shelf rounds down to seconds. Prefer the cache's precise sample
/// within that second and conservatively refuse a tie with a completion.
fn home_sample_ms(disclosed: Option<i64>, precise: Option<i64>) -> Option<i64> {
    match disclosed {
        Some(second) => precise
            .filter(|ms| ms.div_euclid(1000) == second)
            .or_else(|| second.checked_mul(1000)),
        None => precise,
    }
}

pub(crate) fn from_home(
    state: &mut State,
    media: MediaID,
    position: Option<f32>,
    disclosed: Option<i64>,
) -> Task<DomainMessage> {
    if !can_offer(state) {
        return Task::none();
    }
    if let Some(op) = &state.ordinary_playback.finish.operation {
        let id = op.command_id;
        if op.media == media && op.undo.is_none() {
            return send(state, id);
        }
        notice(
            state,
            ToastNotification::warning("Confirm previous watch change · Retry")
                .on_press(press(Kind::Retry(id))),
        );
        return Task::none();
    }
    let watch = state.domains.media.state.user_watch_state.as_ref();
    if watch.is_some_and(|w| w.completed.contains(media.as_uuid()))
        || watch
            .and_then(|w| w.get_by_media_id(media.as_uuid()))
            .is_some_and(|item| {
                item.ending_file_id.is_some_and(|cut| {
                    Some(cut) != super::super::start::file_id(state, media)
                        || position
                            .is_none_or(|p| (p - item.position).abs() > 0.01)
                })
            })
    {
        notice(
            state,
            ToastNotification::info("Your place changed. Refreshing…"),
        );
        return refresh_projection(state);
    }
    let Ok(api) = capture_api(state) else {
        return Task::none();
    };
    let sample_ms = home_sample_ms(
        disclosed,
        state
            .domains
            .media
            .state
            .user_watch_state
            .as_ref()
            .and_then(|w| w.get_by_media_id(media.as_uuid()))
            .filter(|item| {
                position.is_some_and(|p| (p - item.position).abs() < 0.01)
            })
            .map(|item| item.last_watched),
    );
    let id = Uuid::new_v4();
    state.ordinary_playback.finish.operation = Some(Operation {
        command_id: id,
        media,
        undo: None,
        sending: true,
        prepared: None,
    });
    Task::perform(
        async move {
            let global = api.global_watch(vec![media]).await.ok()?;
            let item = global.items.first()?;
            (global.version == GLOBAL_WATCH_VERSION
                && global.items.len() == 1
                && item.media_id == media
                && item.canonical_media_key.is_valid()
                && item.last_completed_at.is_none_or(|watched| {
                    sample_ms.is_some_and(|at| watched < at)
                }))
            .then_some(item.revision)
        },
        move |rev| message(request(Kind::Revision(id, rev))),
    )
}

fn prepare(state: &mut State, offer: Offer) -> Task<DomainMessage> {
    let Ok(api) = capture_api(state) else {
        return Task::none();
    };
    let command = offer.undo.map_or(
        WatchCommand::MarkWatched {
            media_id: offer.media,
            expected_revision: offer.revision,
        },
        |action_id| WatchCommand::Undo { action_id },
    );
    let command_id = Uuid::new_v4();
    let Ok(prepared) = api.prepare_watch(&WatchCommandRequest {
        version: 1,
        command_id,
        command,
    }) else {
        return Task::none();
    };
    state.ordinary_playback.finish.offer = None;
    state.ordinary_playback.finish.operation = Some(Operation {
        command_id,
        media: offer.media,
        undo: offer.undo,
        sending: false,
        prepared: Some(prepared),
    });
    send(state, command_id)
}

fn send(state: &mut State, id: Uuid) -> Task<DomainMessage> {
    let Ok(api) = capture_api(state) else {
        return Task::none();
    };
    let Some(op) = state
        .ordinary_playback
        .finish
        .operation
        .as_mut()
        .filter(|op| op.command_id == id && !op.sending)
    else {
        return Task::none();
    };
    let Some(prepared) = op.prepared.clone() else {
        return Task::none();
    };
    op.sending = true;
    Task::perform(
        async move { api.execute(&prepared).await },
        move |response| message(request(Kind::Completed(id, response))),
    )
}

pub(super) fn update(
    state: &mut State,
    Event(kind): Event,
) -> Task<DomainMessage> {
    let ctl = &mut state.ordinary_playback.finish;
    match kind {
        Kind::Accept(token) if ctl.operation.is_none() => {
            if let Some(offer) = ctl.offer.filter(|o| o.token == token)
                && can_offer(state)
            {
                return prepare(state, offer);
            }
        }
        Kind::Revision(id, revision)
            if ctl.operation.as_ref().is_some_and(|op| {
                op.command_id == id && op.prepared.is_none()
            }) =>
        {
            let op = ctl.operation.take().unwrap();
            if let Some(revision) = revision
                && can_offer(state)
            {
                return prepare(
                    state,
                    Offer {
                        media: op.media,
                        token: id,
                        revision,
                        undo: None,
                    },
                );
            }
            notice(
                state,
                ToastNotification::warning(
                    "Couldn’t verify watch status. Try again.",
                ),
            );
        }
        Kind::Retry(id) => {
            if can_offer(state) {
                return send(state, id);
            }
        }
        Kind::Completed(id, value)
            if ctl
                .operation
                .as_ref()
                .is_some_and(|op| op.command_id == id && op.sending) =>
        {
            let op = ctl.operation.as_mut().unwrap();
            op.sending = false;
            if let Ok(response) = &value
                && response.command_id == id
                && response.committed
                && response.undone_action_id == op.undo
                && !response.action_id.is_nil()
                && response.items.iter().any(|i| {
                    i.media_id == op.media && i.canonical_media_key.is_valid()
                })
            {
                let op = ctl.operation.take().unwrap();
                state.ordinary_playback.watch_revision = state
                    .ordinary_playback
                    .watch_revision
                    .max(response.ordinary_watch_revision);
                let toast = if op.undo.is_some() {
                    ToastNotification::success("Restored your place")
                } else if response.count_delta == 1 {
                    let token = Uuid::new_v4();
                    ctl.offer = Some(Offer {
                        token,
                        media: op.media,
                        revision: 0,
                        undo: Some(response.action_id),
                    });
                    ToastNotification::success("Finished · Undo")
                        .on_press(press(Kind::Accept(token)))
                } else {
                    ToastNotification::success("Finished")
                };
                notice(state, toast);
                return refresh_projection(state);
            }
            if value.as_ref().is_err_and(|e| {
                matches!(
                    e.delivery,
                    PersonalDelivery::Rejected
                        | PersonalDelivery::NotDispatched
                )
            }) {
                ctl.operation = None;
                notice(
                    state,
                    ToastNotification::warning(
                        "Watch history changed. Refreshing…",
                    ),
                );
                return refresh_projection(state);
            }
            notice(
                state,
                ToastNotification::warning(
                    "Couldn’t confirm watch status · Retry",
                )
                .on_press(press(Kind::Retry(id))),
            );
        }
        _ => {}
    }
    Task::none()
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn stop(
        binding: OrdinaryViewingBinding,
    ) -> (OrdinaryViewingObservationRequest, OrdinaryViewingReceipt) {
        let command_id = Uuid::new_v4();
        let receipt = OrdinaryViewingReceipt {
            command_id,
            viewing_id: binding.viewing_id,
            accepted_event_sequence: 4,
            viewing_revision: 3,
            ordinary_watch_revision: 21,
            global_watch_revision: 75,
            completion_applied: false,
            playback_closed: true,
        };
        let stop = OrdinaryViewingObservationRequest {
            command_id,
            binding,
            local_engine_generation: 8,
            event_sequence: 4,
            position_ms: 7_150_000,
            duration_ms: Some(7_200_000),
            terminal: OrdinaryViewingTerminal::Stop,
            expected_viewing_revision: 2,
        };
        (stop, receipt)
    }

    #[tokio::test]
    async fn finishing_waits_for_this_stop_and_never_repeats_automatic_completion()
     {
        let (mut state, _, binding) = fixture().await;
        let (stop, mut receipt) = stop(binding.clone());
        opened(&mut state, &binding, 17, false);
        state
            .ordinary_playback
            .finish
            .current
            .as_mut()
            .unwrap()
            .requested = true;
        let mut stale = stop.clone();
        stale.binding.delivery_id = Uuid::new_v4();
        let _ = observed(&mut state, &stale, &receipt);
        assert!(state.ordinary_playback.finish.owns(binding.delivery_id));
        receipt.playback_closed = false;
        let _ = observed(&mut state, &stop, &receipt);
        assert!(state.ordinary_playback.finish.owns(binding.delivery_id));
        receipt.playback_closed = true;
        receipt.completion_applied = true;
        let _ = observed(&mut state, &stop, &receipt);
        assert!(!state.ordinary_playback.finish.owns(binding.delivery_id));
        assert!(state.ordinary_playback.finish.offer.is_none());
        assert!(state.ordinary_playback.finish.operation.is_none());
    }

    #[tokio::test]
    async fn heartbeat_completion_survives_rotation_and_blocks_both_finish_paths()
     {
        for rotate in [false, true] {
            let (mut state, _, mut binding) = Box::pin(fixture()).await;
            opened(&mut state, &binding, 17, false);
            let (mut heartbeat, mut receipt) = stop(binding.clone());
            heartbeat.terminal = OrdinaryViewingTerminal::Heartbeat;
            receipt.playback_closed = false;
            receipt.completion_applied = true;
            let _ = observed(&mut state, &heartbeat, &receipt);
            assert!(!state.ordinary_playback.finish.available());
            if rotate {
                binding.delivery_id = Uuid::new_v4();
                binding.revision += 2;
                binding.server_generation += 1;
                opened(&mut state, &binding, 18, false);
                assert!(!state.ordinary_playback.finish.available());
            }
            // A stale click cannot start a second manual watch. A normal
            // exit cannot offer the same action in a toast either.
            let _ = exit(&mut state, binding.delivery_id);
            let current =
                state.ordinary_playback.finish.current.as_mut().unwrap();
            assert!(!current.requested);
            current.exit = true;
            let (stop, receipt) = stop(binding.clone());
            let _ = observed(&mut state, &stop, &receipt);
            assert!(state.ordinary_playback.finish.offer.is_none());
            assert!(state.ordinary_playback.finish.operation.is_none());
        }
    }

    #[tokio::test]
    async fn fresh_begin_uses_server_watch_facts_without_leaking_them_to_replay()
     {
        let (mut state, mut begin, mut binding) = Box::pin(fixture()).await;
        let id = begin.request.command_id;
        begin.start.replay = false;
        begin.request.intent = OrdinaryViewingStartIntent::Resume;
        begin.item_revision = Some(17);
        state.ordinary_playback.begin = Some(begin);
        let confirmed = ViewingConfirmation {
            completion_recorded: true,
            item_revision: Some(18),
            cue_resume_ms: None,
            cue_last_ms: None,
        };
        drop(super::super::update(
            &mut state,
            Message::Began(id, Ok((binding.clone(), Some(confirmed)))),
        ));
        let current = state.ordinary_playback.finish.current.as_mut().unwrap();
        assert_eq!(current.revision, 18);
        assert!(current.completion_recorded);
        current.requested = true;
        let (stop, receipt) = stop(binding.clone());
        let _ = observed(&mut state, &stop, &receipt);
        assert!(state.ordinary_playback.finish.operation.is_none());
        assert!(state.ordinary_playback.finish.offer.is_none());
        // The account already watched this title, but this is a new viewing.
        binding.viewing_id = Uuid::new_v4();
        binding.delivery_id = Uuid::new_v4();
        opened(&mut state, &binding, 18, false);
        assert!(state.ordinary_playback.finish.available());
    }

    #[tokio::test]
    async fn manual_finish_preserves_pre_stop_revision_retries_once_and_offers_undo_for_a_new_count_only()
     {
        for delta in [0, 1] {
            let (mut state, _, binding) = fixture().await;
            let (stop, receipt) = stop(binding.clone());
            opened(&mut state, &binding, 17, false);
            state
                .ordinary_playback
                .finish
                .current
                .as_mut()
                .unwrap()
                .requested = true;
            let _ = observed(&mut state, &stop, &receipt);
            let _ = observed(&mut state, &stop, &receipt);
            let prepared = state
                .ordinary_playback
                .finish
                .operation
                .as_ref()
                .unwrap()
                .prepared
                .as_ref()
                .unwrap()
                .clone();
            let command: WatchCommandRequest =
                serde_json::from_slice(prepared.body()).unwrap();
            assert_eq!(
                command.command,
                WatchCommand::MarkWatched {
                    media_id: binding.media_id,
                    expected_revision: 17,
                }
            );
            let id = command.command_id;
            let _ = update(
                &mut state,
                Event(Kind::Completed(
                    id,
                    Err(invalid(PersonalDelivery::Uncertain)),
                )),
            );
            let _ = update(&mut state, Event(Kind::Retry(id)));
            let retry =
                state.ordinary_playback.finish.operation.as_ref().unwrap();
            assert_eq!(
                retry.prepared.as_ref().unwrap().body(),
                prepared.body()
            );
            assert!(retry.sending);
            let action_id = Uuid::new_v4();
            let reply = WatchCommandResponse {
                command_id: id,
                action_id,
                undone_action_id: None,
                committed: true,
                ordinary_watch_revision: 22,
                count_delta: delta,
                items: vec![GlobalWatchItem {
                    media_id: binding.media_id,
                    canonical_media_key: binding.canonical_media_key,
                    revision: 18,
                    completion_count: 2,
                    is_watched: true,
                    last_completed_at: Some(99),
                }],
            };
            let _ = update(&mut state, Event(Kind::Completed(id, Ok(reply))));
            let ctl = &state.ordinary_playback.finish;
            assert!(ctl.operation.is_none());
            assert_eq!(
                ctl.offer.and_then(|o| o.undo),
                (delta == 1).then_some(action_id)
            );
        }
    }

    #[test]
    fn a_card_cannot_claim_a_newer_sample_from_another_viewing() {
        assert_eq!(home_sample_ms(Some(123), Some(123_456)), Some(123_456));
        assert_eq!(home_sample_ms(Some(123), Some(124_456)), Some(123_000));
        assert_eq!(home_sample_ms(Some(123), None), Some(123_000));
    }

    #[tokio::test]
    async fn a_late_exit_only_offers_a_choice() {
        let (mut state, _, binding) = fixture().await;
        let (stop, receipt) = stop(binding.clone());
        opened(&mut state, &binding, 19, false);
        state
            .ordinary_playback
            .finish
            .current
            .as_mut()
            .unwrap()
            .exit = true;
        let _ = observed(&mut state, &stop, &receipt);
        let ctl = &state.ordinary_playback.finish;
        assert!(ctl.operation.is_none());
        assert_eq!(ctl.offer.unwrap().revision, 19);
        assert_eq!(ctl.offer.unwrap().undo, None);
    }
}
