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
    durable_signature: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disconnect {
    Unavailable,
    Replaced,
}
struct Pending {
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
                durable_signature: None,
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
    /// Only structural durable facts wake readers. Position sampling never
    /// becomes a notification-driven command polling loop.
    pub fn durable_snapshot(
        &self,
        account: Uuid,
        incarnation: Uuid,
        snapshot: &ferrex_core::api::types::companion::connected::ReceiverSnapshot,
    ) {
        let signature = serde_json::to_string(&(
            &snapshot.fence,
            &snapshot.context,
            &snapshot.capabilities,
        ))
        .ok();
        let mut hub = self.0.lock().unwrap();
        let Some(peer) = hub.peers.values_mut().find(|p| {
            p.target.key.account_id == account
                && p.target.receiver.incarnation == incarnation
                && p.close.borrow().is_none()
        }) else {
            return;
        };
        if peer.durable_signature == signature {
            return;
        }
        peer.durable_signature = signature;
        let target = peer.target.key.clone();
        for subscriber in hub
            .peers
            .values()
            .filter(|p| p.selected.as_ref() == Some(&target))
        {
            subscriber.send(ServerMessage::DurableChanged);
        }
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
                if !state.valid() {
                    return false;
                }
                if let Some(old) = &peer.state {
                    if state.sequence < old.sequence
                        || state.generation < old.generation
                    {
                        return false;
                    }
                    if state.sequence == old.sequence {
                        return state == *old;
                    }
                }
                let target = peer.target.clone();
                hub.peers.get_mut(&id).unwrap().state = Some(state.clone());
                for subscriber in hub
                    .peers
                    .values()
                    .filter(|p| p.selected.as_ref() == Some(&target.key))
                {
                    subscriber.send(ServerMessage::State {
                        target: target.clone(),
                        state: state.clone(),
                    });
                }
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
                // Prepare commits logical ownership before the next native
                // publication. An authoritatively admitted v2 Stop must reach
                // that exact receiver even while this relay cache is stale.
                // All other controls retain the original cached-frame fences.
                if !(repository_admitted && matches!(action, Control::Stop))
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
                hub.pending.insert(
                    command,
                    Pending {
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
                if outcome == ControlOutcome::Observed
                    && !state_sequence.is_some_and(|sequence| {
                        sequence > 0
                            && peer
                                .state
                                .as_ref()
                                .is_some_and(|s| s.sequence >= sequence)
                    })
                {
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
                hub.finish(command, outcome, state_sequence);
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
    fn admitted_stop_reaches_new_owner_before_empty_runtime_cache_publication()
    {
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
            // Even after repository admission, ordinary controls retain cached
            // fences, and raw Stop does not gain the trusted admission marker.
            assert!(hub.receive_admitted_control(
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
            let id = Uuid::now_v7();
            assert!(hub.receive_admitted_control(
                controller,
                command(id, 3, Control::Stop)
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
                command(id, 3, Control::Stop)
            ));
            assert!(
                native.try_recv().is_err(),
                "admission never replays an input"
            );
        }
    }
}
