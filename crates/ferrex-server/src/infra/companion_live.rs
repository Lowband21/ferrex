//! Account-scoped, bounded relay. This owns neither a player nor command history.
use ferrex_core::api::types::companion::live::*;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

#[derive(Default)]
pub struct LiveHub(Mutex<Hub>);
#[derive(Default)]
struct Hub {
    peers: HashMap<Uuid, Peer>,
    runs: HashMap<TargetKey, (Uuid, Uuid, Instant)>,
    pending: HashMap<Uuid, Pending>,
}
struct Peer {
    run: Uuid,
    protocol_version: u16,
    target: Target,
    selected: Option<TargetKey>,
    state: Option<PlaybackState>,
    tx: mpsc::Sender<ServerMessage>,
    close: watch::Sender<Option<Disconnect>>,
    seen: std::collections::VecDeque<Uuid>,
    admitted: u64,
    /// Canonical DB ordering is distinct from native publisher delivery IDs.
    canonical_sequence: Option<u64>,
    publisher: Option<PlaybackState>,
    publication_receipts: std::collections::VecDeque<PublicationReceipt>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disconnect {
    Unavailable,
    Replaced,
}
#[derive(Clone)]
struct PublicationReceipt {
    publisher_sequence: u64,
    generation: u64,
    control_epoch: u64,
    session: Option<
        ferrex_core::api::types::companion::connected::PlaybackSessionFence,
    >,
    native_revision: Option<u64>,
    subscriber_sequence: Option<u64>,
}
struct Pending {
    session: Option<
        ferrex_core::api::types::companion::connected::PlaybackSessionFence,
    >,
    control_epoch: u64,
    generation: Option<u64>,
    enforce_scope: bool,
    controller: Uuid,
    receiver: Uuid,
    deadline: Instant,
    stop_epoch: Option<u64>,
}
impl Peer {
    fn send(&self, mut message: ServerMessage) {
        if self.protocol_version < NATIVE_OBSERVATION_PROTOCOL_VERSION {
            if let ServerMessage::State { state, .. } = &mut message {
                state.native_observation_revision = None;
            }
        }
        if self.protocol_version == VERSION {
            match &mut message {
                ServerMessage::State { state, .. } => {
                    state.session = None;
                    state.control_epoch = 0;
                }
                ServerMessage::Execute {
                    session,
                    control_epoch,
                    ..
                } => {
                    *session = None;
                    *control_epoch = 0;
                }
                _ => {}
            }
        }
        if self.tx.try_send(message).is_err() {
            let _ = self.close.send(Some(Disconnect::Unavailable));
        }
    }
}
impl LiveHub {
    pub fn receiver_run(&self, owner: Uuid, incarnation: Uuid) -> Option<Uuid> {
        self.0
            .lock()
            .unwrap()
            .peers
            .values()
            .find(|p| {
                p.target.key.account_id == owner
                    && p.target.receiver.incarnation == incarnation
                    && p.protocol_version >= 2
                    && p.close.borrow().is_none()
            })
            .map(|p| p.run)
    }
    pub fn remembered(
        &self,
        key: &TargetKey,
        run: Uuid,
        incarnation: Uuid,
    ) -> bool {
        let hub = self.0.lock().unwrap();
        hub.peers.values().any(|p| {
            p.target.key == *key
                && p.run == run
                && p.target.receiver.incarnation == incarnation
        }) || hub.runs.get(key).is_some_and(|(r, i, seen)| {
            *r == run
                && *i == incarnation
                && seen.elapsed() < Duration::from_secs(30)
        })
    }
    pub fn attach(
        &self,
        id: Uuid,
        run: Uuid,
        target: Target,
    ) -> (
        mpsc::Receiver<ServerMessage>,
        watch::Receiver<Option<Disconnect>>,
    ) {
        self.attach_versioned(id, run, target, VERSION)
    }
    pub fn attach_versioned(
        &self,
        id: Uuid,
        run: Uuid,
        target: Target,
        protocol_version: u16,
    ) -> (
        mpsc::Receiver<ServerMessage>,
        watch::Receiver<Option<Disconnect>>,
    ) {
        let (tx, rx) = mpsc::channel(128);
        let (close, stopped) = watch::channel(None);
        let mut hub = self.0.lock().unwrap();
        for peer in hub.peers.values().filter(|p| p.target.key == target.key) {
            let _ = peer.close.send(Some(Disconnect::Replaced));
        }
        let active: std::collections::HashSet<_> =
            hub.peers.values().map(|p| p.target.key.clone()).collect();
        hub.runs.retain(|key, (_, _, seen)| {
            active.contains(key) || seen.elapsed() < Duration::from_secs(30)
        });
        hub.runs.insert(
            target.key.clone(),
            (run, target.receiver.incarnation, Instant::now()),
        );
        tx.try_send(ServerMessage::Welcome {
            version: protocol_version,
            connection_id: id,
            target: target.clone(),
            server_time: chrono::Utc::now(),
        })
        .ok();
        tx.try_send(ServerMessage::DurableChanged).ok();
        let owner = target.key.account_id;
        hub.peers.insert(
            id,
            Peer {
                run,
                protocol_version,
                target,
                selected: None,
                state: None,
                tx,
                close,
                seen: Default::default(),
                admitted: 0,
                canonical_sequence: None,
                publisher: None,
                publication_receipts: Default::default(),
            },
        );
        hub.directory(owner);
        (rx, stopped)
    }
    pub fn detach(&self, id: Uuid) {
        let mut hub = self.0.lock().unwrap();
        let Some(peer) = hub.peers.remove(&id) else {
            return;
        };
        if !hub.peers.values().any(|p| {
            p.target.key == peer.target.key && p.close.borrow().is_none()
        }) {
            hub.runs.insert(
                peer.target.key.clone(),
                (peer.run, peer.target.receiver.incarnation, Instant::now()),
            );
        }
        let lost: Vec<_> = hub
            .pending
            .iter()
            .filter(|(_, p)| p.controller == id || p.receiver == id)
            .map(|(id, _)| *id)
            .collect();
        for command in lost {
            hub.finish(command, ControlOutcome::Disconnected, None);
        }
        hub.directory(peer.target.key.account_id);
    }
    pub fn heartbeat(
        &self,
        id: Uuid,
        presence: ferrex_core::api::types::companion::ReceiverPresence,
    ) {
        let mut hub = self.0.lock().unwrap();
        let Some(peer) = hub.peers.get_mut(&id) else {
            return;
        };
        if peer.target.receiver.incarnation != presence.incarnation {
            return;
        }
        peer.target.receiver = presence;
        let account = peer.target.key.account_id;
        hub.directory(account);
    }
    pub fn notify_durable(&self, account: Uuid) {
        let hub = self.0.lock().unwrap();
        for peer in hub
            .peers
            .values()
            .filter(|p| p.target.key.account_id == account)
        {
            peer.send(ServerMessage::DurableChanged);
        }
    }
    pub fn receiver_incarnations(&self, account: Uuid) -> Vec<Uuid> {
        let mut incarnations: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .peers
            .values()
            .filter(|peer| {
                peer.target.key.account_id == account
                    && peer.close.borrow().is_none()
            })
            .map(|peer| peer.target.receiver.incarnation)
            .collect();
        incarnations.sort();
        incarnations.dedup();
        incarnations
    }

    /// The only production status fanout accepts a fresh read of committed
    /// canonical state. Historical mutation receipts are never passed here.
    pub fn committed_state(
        &self,
        account: Uuid,
        incarnation: Uuid,
        state: PlaybackState,
    ) {
        let mut hub = self.0.lock().unwrap();
        let Some(id) = hub
            .peers
            .iter()
            .find(|(_, peer)| {
                peer.target.key.account_id == account
                    && peer.target.receiver.incarnation == incarnation
                    && peer.close.borrow().is_none()
            })
            .map(|(id, _)| *id)
        else {
            return;
        };
        hub.install_committed(id, state);
    }

    /// Native counters remain scoped to this receiver connection for Result
    /// correlation. They never order HTTP/native facts or subscriber status.
    pub fn accepted_publication(&self, id: Uuid, state: PlaybackState) -> bool {
        let mut hub = self.0.lock().unwrap();
        let Some(peer) = hub.peers.get_mut(&id) else {
            return false;
        };
        if peer.close.borrow().is_some() || !state.valid() {
            return false;
        }
        if let Some(old) = &peer.publisher {
            if state.sequence < old.sequence
                || state.generation < old.generation
            {
                return false;
            }
            if state.sequence == old.sequence {
                return state == *old;
            }
        }
        peer.publication_receipts.push_back(PublicationReceipt {
            publisher_sequence: state.sequence,
            generation: state.generation,
            control_epoch: state.control_epoch,
            session: state.session.clone(),
            native_revision: state.native_observation_revision,
            subscriber_sequence: None,
        });
        while peer.publication_receipts.len() > MAX_PENDING * 2 {
            peer.publication_receipts.pop_front();
        }
        peer.publisher = Some(state.clone());
        // Legacy snapshots lack cross-transport native ordering. Preserve their
        // original live relay semantics; stamped clients only deliver committed
        // native facts. Production admission validated this legacy publication.
        if state.native_observation_revision.is_none() {
            let mut delivered = state;
            if let Some(previous) = &peer.state {
                let Some(next) = previous.sequence.checked_add(1) else {
                    return false;
                };
                delivered.sequence = delivered.sequence.max(next);
            }
            peer.publication_receipts
                .back_mut()
                .unwrap()
                .subscriber_sequence = Some(delivered.sequence);
            peer.state = Some(delivered);
            hub.broadcast(id);
        }
        true
    }

    pub fn stop_result_epoch(&self, connection: Uuid, id: Uuid) -> Option<u64> {
        self.0
            .lock()
            .unwrap()
            .pending
            .get(&id)
            .filter(|p| p.receiver == connection)
            .and_then(|p| p.stop_epoch)
    }
    pub fn reject_control(&self, connection: Uuid, id: Uuid, sequence: u64) {
        if let Some(peer) = self.0.lock().unwrap().peers.get_mut(&connection) {
            peer.admitted = peer.admitted.max(sequence);
            peer.seen.push_back(id);
            if peer.seen.len() > 256 {
                peer.seen.pop_front();
            }
            peer.send(ServerMessage::Result {
                id,
                outcome: ControlOutcome::Rejected,
                state_sequence: None,
            });
        }
    }
    pub fn receive(&self, id: Uuid, message: ClientMessage) -> bool {
        self.receive_inner(id, message, false)
    }
    /// Only the handler's successful authoritative repository admission may
    /// select this path. The marker is server-local, never a client DTO field.
    pub(crate) fn receive_admitted_control(
        &self,
        id: Uuid,
        message: ClientMessage,
    ) -> bool {
        if !matches!(message, ClientMessage::Control { .. }) {
            return false;
        }
        self.receive_inner(id, message, true)
    }
    fn receive_inner(
        &self,
        id: Uuid,
        message: ClientMessage,
        repository_admitted: bool,
    ) -> bool {
        let mut hub = self.0.lock().unwrap();
        let Some(peer) = hub.peers.get(&id) else {
            return false;
        };
        if peer.close.borrow().is_some() {
            return false;
        }
        match message {
            ClientMessage::Subscribe { target } => {
                if target.as_ref().is_some_and(|t| {
                    t.account_id != peer.target.key.account_id
                        || t.server_id != peer.target.key.server_id
                }) {
                    return false;
                }
                hub.peers.get_mut(&id).unwrap().selected = target.clone();
                if let Some(target) = target {
                    if let Some(source) = hub.peers.values().find(|p| {
                        p.target.key == target && p.close.borrow().is_none()
                    }) {
                        if let Some(state) = &source.state {
                            hub.peers[&id].send(ServerMessage::State {
                                target: source.target.clone(),
                                state: state.clone(),
                            });
                        }
                    }
                }
            }
            ClientMessage::Publish { state } => {
                drop(hub);
                return self.accepted_publication(id, state);
            }
            ClientMessage::Control {
                id: command,
                sequence,
                target,
                incarnation,
                action,
                session,
                control_epoch,
            } => {
                if command.is_nil()
                    || !action.valid()
                    || target.account_id != peer.target.key.account_id
                    || target.server_id != peer.target.key.server_id
                {
                    return false;
                }
                // Duplicate inputs are never executed twice, even after their result was delivered.
                if sequence == 0
                    || sequence <= peer.admitted
                    || peer.seen.contains(&command)
                {
                    return true;
                }
                if hub.pending.contains_key(&command) {
                    return false;
                }
                let peer = hub.peers.get_mut(&id).unwrap();
                peer.admitted = sequence;
                peer.seen.push_back(command);
                if peer.seen.len() > 256 {
                    peer.seen.pop_front();
                }
                let peer = &hub.peers[&id];
                if hub.pending.values().filter(|p| p.controller == id).count()
                    >= MAX_PENDING
                {
                    peer.send(ServerMessage::Result {
                        id: command,
                        outcome: ControlOutcome::Rejected,
                        state_sequence: None,
                    });
                    return true;
                }
                let receiver = hub
                    .peers
                    .iter()
                    .find(|(_, p)| {
                        p.target.key == target
                            && p.target.receiver.incarnation == incarnation
                            && p.close.borrow().is_none()
                    })
                    .map(|(id, _)| *id);
                let Some(receiver) = receiver else {
                    peer.send(ServerMessage::Result {
                        id: command,
                        outcome: ControlOutcome::Disconnected,
                        state_sequence: None,
                    });
                    return true;
                };
                if matches!(action, Control::Stop)
                    && (peer.protocol_version < 2
                        || hub.peers[&receiver].protocol_version < 2)
                {
                    peer.send(ServerMessage::Result {
                        id: command,
                        outcome: ControlOutcome::Rejected,
                        state_sequence: None,
                    });
                    return true;
                }
                // Repository admission owns session/epoch/generation fences.
                // Never veto authoritative admission against a parallel cache.
                // Raw/test entry retains its conservative cached-frame checks.
                if !repository_admitted
                    && hub.peers[&receiver].state.as_ref().is_none_or(|state| {
                        action
                            .generation()
                            .is_some_and(|g| g != state.generation)
                            || session.as_ref().is_some_and(|f| {
                                state.session.as_ref() != Some(f)
                            })
                            || hub.peers[&id].protocol_version != VERSION
                                && control_epoch != state.control_epoch
                    })
                {
                    peer.send(ServerMessage::Result {
                        id: command,
                        outcome: ControlOutcome::Rejected,
                        state_sequence: None,
                    });
                    return true;
                }
                if hub
                    .pending
                    .values()
                    .filter(|p| p.receiver == receiver)
                    .count()
                    >= MAX_PENDING
                {
                    peer.send(ServerMessage::Result {
                        id: command,
                        outcome: ControlOutcome::Rejected,
                        state_sequence: None,
                    });
                    return true;
                }
                let enforce_scope = peer.protocol_version >= 2
                    && hub.peers[&receiver].protocol_version >= 2;
                hub.pending.insert(
                    command,
                    Pending {
                        session: session.clone(),
                        control_epoch,
                        generation: action.generation(),
                        enforce_scope,
                        controller: id,
                        receiver,
                        deadline: Instant::now()
                            + Duration::from_millis(COMMAND_MILLIS),
                        stop_epoch: matches!(action, Control::Stop)
                            .then_some(control_epoch),
                    },
                );
                hub.peers[&receiver].send(ServerMessage::Execute {
                    id: command,
                    controller_id: id,
                    incarnation,
                    expires_at: chrono::Utc::now()
                        + chrono::Duration::milliseconds(COMMAND_MILLIS as i64),
                    action,
                    session,
                    control_epoch,
                });
            }
            ClientMessage::Result {
                id: command,
                outcome,
                state_sequence,
            } => {
                let Some(pending) = hub.pending.get(&command) else {
                    return true;
                };
                if pending.receiver != id {
                    return false;
                }
                let mapped = state_sequence
                    .and_then(|sequence| {
                        peer.publication_receipts.iter().find(|receipt| {
                            receipt.publisher_sequence == sequence
                        })
                    })
                    .filter(|receipt| {
                        receipt.subscriber_sequence.is_some()
                            && pending.generation.is_none_or(|generation| {
                                receipt.generation == generation
                            })
                            && (!pending.enforce_scope
                                || receipt.session == pending.session
                                    && receipt.control_epoch
                                        == pending.control_epoch
                                || pending.stop_epoch.is_some_and(|epoch| {
                                    receipt.control_epoch > epoch
                                }))
                            && peer.state.as_ref().is_some_and(|current| {
                                current.generation == receipt.generation
                                    && current.control_epoch
                                        == receipt.control_epoch
                                    && current.session == receipt.session
                            })
                    });
                if outcome == ControlOutcome::Observed && mapped.is_none() {
                    return false;
                }
                if outcome == ControlOutcome::Observed && pending.stop_epoch.is_some_and(|epoch| {
                    peer.state.as_ref().is_none_or(|s| s.control_epoch <= epoch
                        || s.context.is_some() || s.state != ferrex_core::api::types::companion::connected::RuntimeState::Idle)
                }) { return false; }
                let outcome = if Instant::now() >= pending.deadline {
                    ControlOutcome::Expired
                } else {
                    outcome
                };
                let subscriber_sequence = if outcome == ControlOutcome::Observed
                {
                    mapped.and_then(|receipt| receipt.subscriber_sequence)
                } else {
                    None
                };
                hub.finish(command, outcome, subscriber_sequence);
            }
            ClientMessage::Ping => peer.send(ServerMessage::Pong {
                server_time: chrono::Utc::now(),
            }),
            ClientMessage::Hello { .. } => return false,
        }
        true
    }
    pub fn expire(&self) {
        let mut hub = self.0.lock().unwrap();
        let ids: Vec<_> = hub
            .pending
            .iter()
            .filter(|(_, p)| Instant::now() >= p.deadline)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            hub.finish(id, ControlOutcome::Expired, None);
        }
    }
}
impl Hub {
    fn install_committed(&mut self, id: Uuid, mut state: PlaybackState) {
        let Some(peer) = self.peers.get_mut(&id) else {
            return;
        };
        if peer
            .canonical_sequence
            .is_some_and(|sequence| state.sequence <= sequence)
        {
            return;
        }
        if peer.state.as_ref().is_some_and(|old| {
            state.generation < old.generation
                || state.control_epoch < old.control_epoch
        }) {
            return;
        }
        peer.canonical_sequence = Some(state.sequence);
        // Delivery remains strictly monotonic even across legacy bootstrap.
        if let Some(old) = &peer.state {
            let Some(next) = old.sequence.checked_add(1) else {
                let _ = peer.close.send(Some(Disconnect::Unavailable));
                return;
            };
            state.sequence = state.sequence.max(next);
        }
        for receipt in &mut peer.publication_receipts {
            if receipt.subscriber_sequence.is_none()
                && receipt.generation == state.generation
                && receipt.control_epoch == state.control_epoch
                && receipt.session == state.session
                && match (
                    receipt.native_revision,
                    state.native_observation_revision,
                ) {
                    (Some(published), Some(current)) => current >= published,
                    (None, _) => true,
                    _ => false,
                }
            {
                receipt.subscriber_sequence = Some(state.sequence);
            }
        }
        peer.state = Some(state);
        self.broadcast(id);
    }
    fn broadcast(&self, id: Uuid) {
        let Some(peer) = self.peers.get(&id) else {
            return;
        };
        let Some(state) = &peer.state else {
            return;
        };
        for subscriber in self.peers.values().filter(|subscriber| {
            subscriber.selected.as_ref() == Some(&peer.target.key)
        }) {
            subscriber.send(ServerMessage::State {
                target: peer.target.clone(),
                state: state.clone(),
            });
        }
    }
    fn directory(&self, owner: Uuid) {
        let mut targets: Vec<_> = self
            .peers
            .values()
            .filter(|p| {
                p.target.key.account_id == owner && p.close.borrow().is_none()
            })
            .map(|p| p.target.clone())
            .collect();
        targets.sort_by_key(|t| t.key.client_device_id);
        for peer in self
            .peers
            .values()
            .filter(|p| p.target.key.account_id == owner)
        {
            peer.send(ServerMessage::Directory {
                targets: targets.clone(),
            });
        }
    }
    fn finish(
        &mut self,
        id: Uuid,
        outcome: ControlOutcome,
        state_sequence: Option<u64>,
    ) {
        if let Some(pending) = self.pending.remove(&id) {
            if matches!(
                outcome,
                ControlOutcome::Expired | ControlOutcome::Disconnected
            ) {
                if let Some(receiver) = self.peers.get(&pending.receiver) {
                    receiver.send(ServerMessage::Cancel { id });
                }
            }
            if let Some(peer) = self.peers.get(&pending.controller) {
                peer.send(ServerMessage::Result {
                    id,
                    outcome,
                    state_sequence,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::types::companion::connected::PlaybackSessionFence;

    #[test]
    fn admitted_controls_reach_new_owner_before_runtime_cache_publication() {
        let frames: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../../mobile/android/app/src/test/resources/companion/live-server-states-v1.json")).unwrap();
        let ServerMessage::State {
            target,
            state: mut old,
        } = serde_json::from_value(frames[0].clone()).unwrap()
        else {
            unreachable!()
        };
        let current = PlaybackSessionFence {
            id: Uuid::now_v7(),
            ownership_revision: 2,
        };
        old.session = Some(PlaybackSessionFence {
            ownership_revision: 1,
            ..current.clone()
        });
        old.control_epoch = 1;
        for cache in [None, Some(PlaybackState::idle(1, 3)), Some(old)] {
            let hub = LiveHub::default();
            let receiver = Uuid::now_v7();
            let controller = Uuid::now_v7();
            let (mut native, _) = hub.attach_versioned(
                receiver,
                Uuid::now_v7(),
                target.clone(),
                2,
            );
            let mut remote = target.clone();
            remote.key.client_device_id = Uuid::now_v7();
            let (mut results, _) =
                hub.attach_versioned(controller, Uuid::now_v7(), remote, 2);
            if let Some(state) = cache {
                assert!(
                    hub.receive(receiver, ClientMessage::Publish { state })
                );
            }
            while native.try_recv().is_ok() {}
            while results.try_recv().is_ok() {}
            let command = |id, sequence, action| ClientMessage::Control {
                id,
                sequence,
                target: target.key.clone(),
                incarnation: target.receiver.incarnation,
                action,
                session: Some(current.clone()),
                control_epoch: 2,
            };
            // Raw admission remains cache-fenced; repository admission owns the
            // current durable fence even before status has been delivered.
            assert!(hub.receive(
                controller,
                command(Uuid::now_v7(), 1, Control::Pause)
            ));
            assert!(matches!(
                results.try_recv().unwrap(),
                ServerMessage::Result {
                    outcome: ControlOutcome::Rejected,
                    ..
                }
            ));
            assert!(hub.receive(
                controller,
                command(Uuid::now_v7(), 2, Control::Stop)
            ));
            assert!(matches!(
                results.try_recv().unwrap(),
                ServerMessage::Result {
                    outcome: ControlOutcome::Rejected,
                    ..
                }
            ));
            assert!(native.try_recv().is_err());
            let pause = Uuid::now_v7();
            assert!(hub.receive_admitted_control(
                controller,
                command(pause, 3, Control::Pause)
            ));
            assert!(matches!(native.try_recv().unwrap(),
                ServerMessage::Execute { id, action: Control::Pause, .. } if id == pause));
            assert!(hub.receive(
                receiver,
                ClientMessage::Result {
                    id: pause,
                    outcome: ControlOutcome::Rejected,
                    state_sequence: None,
                }
            ));
            assert!(matches!(results.try_recv().unwrap(),
                ServerMessage::Result { id, outcome: ControlOutcome::Rejected, .. } if id == pause));
            let id = Uuid::now_v7();
            assert!(hub.receive_admitted_control(
                controller,
                command(id, 4, Control::Stop)
            ));
            let ServerMessage::Execute {
                id: sent,
                incarnation,
                expires_at,
                action: Control::Stop,
                session,
                control_epoch,
                ..
            } = native.try_recv().unwrap()
            else {
                panic!("exact owner Stop")
            };
            assert_eq!(sent, id);
            assert_eq!(incarnation, target.receiver.incarnation);
            assert_eq!(session, Some(current.clone()));
            assert_eq!(control_epoch, 2);
            let now = chrono::Utc::now();
            assert!(
                expires_at > now
                    && expires_at
                        <= now
                            + chrono::Duration::milliseconds(
                                COMMAND_MILLIS as i64
                            )
            );
            assert!(hub.receive_admitted_control(
                controller,
                command(id, 4, Control::Stop)
            ));
            assert!(
                native.try_recv().is_err(),
                "admission never replays an input"
            );
        }
    }
}
