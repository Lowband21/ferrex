//! Ordinary playback never waits on the optional channels service.
use super::*;
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug)]
pub struct ReconciliationLease(Arc<AtomicBool>);
impl Drop for ReconciliationLease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn fence_ordinary(
    channels: &mut ChannelsState,
    server_url: &str,
) -> Arc<AtomicBool> {
    channels.reconciliation_lease = None;
    let live = Arc::new(AtomicBool::new(true));
    channels.reconciliation_lease = Some(ReconciliationLease(live.clone()));
    channels.epoch = Uuid::new_v4();
    channels.server_url = Some(server_url.into());
    channels.commands = ChannelCommandPort::default();
    channels.queued_commands.clear();
    channels.busy = false;
    channels.ordinary_selected = true;
    channels.reconcile_pending = true;
    live
}

pub(super) fn select_channels(channels: &mut ChannelsState) {
    if channels.ordinary_selected {
        channels.reconciliation_lease = None;
        channels.epoch = Uuid::new_v4();
        channels.ordinary_selected = false;
        channels.reconcile_pending = false;
    }
}

pub(crate) fn begin(state: &mut State) -> Task<DomainMessage> {
    let observation = playback_bridge::outgoing_observation(state);
    playback_bridge::pause_engine(state);
    let live =
        fence_ordinary(&mut state.domains.ui.state.channels, &state.server_url);
    let api = state.api_service.clone();
    let auth = state.domains.auth.state.auth_service.clone();
    task(
        state.domains.ui.state.channels.epoch,
        async move {
            let work = async move {
                let device = auth
                    .current_device_id()
                    .await
                    .map_err(|e| e.to_string())?;
                if !live.load(Ordering::Acquire) {
                    return Err("Reconciliation superseded".into());
                }
                let read_api = api.clone();
                let mode = reconcile(
                    async move {
                        read_api.channel_mode().await.map_err(|e| e.to_string())
                    },
                    move |request| async move {
                        api.channel_command(request)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    device,
                    observation,
                    live,
                )
                .await?;
                Ok((mode, device))
            };
            tokio::time::timeout(std::time::Duration::from_secs(3), work)
                .await
                .unwrap_or_else(|_| {
                    Err("Channel reconciliation timed out".into())
                })
        },
        ChannelsMessage::OrdinaryReconciled,
    )
}

async fn reconcile<Read, Send, Sent>(
    read: Read,
    send: Send,
    device: Uuid,
    observation: Option<ChannelPlaybackObservation>,
    live: Arc<AtomicBool>,
) -> Result<ChannelModeResponse, String>
where
    Read: Future<Output = Result<ChannelModeResponse, String>>,
    Send: FnOnce(ChannelCommandRequest) -> Sent,
    Sent: Future<Output = Result<ChannelCommandResponse, String>>,
{
    let mut mode = read.await?;
    if !live.load(Ordering::Acquire) {
        return Err("Reconciliation superseded".into());
    }
    // Another device's channel does not constrain ordinary playback here.
    if mode.mode.active_channel_id.is_none()
        || mode.mode.device_id != Some(device)
    {
        return Ok(mode);
    }
    let session = mode
        .sessions
        .iter()
        .find(|s| Some(s.channel_id) == mode.mode.active_channel_id);
    let observation = observation.filter(|sample| {
        session.is_some_and(|s| s.ticket.as_ref() == Some(&sample.ticket))
    });
    let request = ChannelCommandRequest {
        command_id: Uuid::new_v4(),
        expected_mode_revision: mode.mode.revision,
        expected_definition_revision: None,
        expected_session_revision: session.map(|s| s.revision),
        device_id: device,
        command: ChannelCommand::Exit { observation },
    };
    let response = send(request).await?;
    // Exit is never a playback authority, even if a server sent a directive.
    if response.directive.is_some() {
        return Err("Unexpected directive while leaving channels".into());
    }
    mode.mode = response.mode;
    if let Some(session) = response.session {
        mode.sessions.retain(|s| s.channel_id != session.channel_id);
        mode.sessions.push(session);
    }
    Ok(mode)
}

pub(super) fn complete(
    channels: &mut ChannelsState,
    epoch: Uuid,
    result: Result<(ChannelModeResponse, Uuid), String>,
) {
    if channels.epoch != epoch || !channels.ordinary_selected {
        return;
    }
    channels.reconciliation_lease = None;
    match result {
        Ok((mode, device)) => {
            if mode.mode.revision >= channels.mode.mode.revision {
                channels.mode = mode;
            }
            channels.device_id = device;
            channels.reconcile_pending = false;
            channels.runtime_notice = None;
        }
        Err(error) => {
            channels.reconcile_pending = true;
            channels.runtime_notice = Some(format!(
                "Ordinary playback continues. Channel state reconciliation is pending: {error}. Playing another item will retry it."
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn retained(device: Uuid) -> ChannelModeResponse {
        ChannelModeResponse {
            mode: ChannelMode {
                revision: 7,
                generation: 2,
                active_channel_id: Some(Uuid::from_u128(1)),
                device_id: Some(device),
            },
            sessions: vec![ChannelSession {
                id: Uuid::from_u128(2),
                channel_id: Uuid::from_u128(1),
                revision: 9,
                lineup: ChannelLineup {
                    id: Uuid::from_u128(3),
                    definition_revision: 1,
                    content_hash: "frozen".into(),
                    entries: vec![],
                },
                cursor: 0,
                has_started: true,
                position_ms: 123_000,
                duration_ms: Some(600_000),
                status: ChannelSessionStatus::Playing,
                ticket: None,
                last_engine_generation: None,
                last_event_sequence: None,
            }],
        }
    }

    #[tokio::test]
    async fn restart_ordinary_play_reconciles_same_device_without_opening_channels()
     {
        let device = Uuid::new_v4();
        let mut channels = ChannelsState::default();
        let live = fence_ordinary(&mut channels, "fixture");
        let epoch = channels.epoch;
        assert!(channels.ordinary_selected);
        assert!(channels.mode.mode.active_channel_id.is_none()); // No prior Channels visit.
        let result = reconcile(
            async { Ok(retained(device)) },
            |request| async move {
                assert_eq!(request.device_id, device);
                assert_eq!(request.expected_mode_revision, 7);
                assert_eq!(request.expected_session_revision, Some(9));
                assert!(matches!(
                    request.command,
                    ChannelCommand::Exit { observation: None }
                ));
                let mut response = retained(device);
                response.mode.revision += 1;
                response.mode.active_channel_id = None;
                response.mode.device_id = None;
                response.sessions[0].status = ChannelSessionStatus::Paused;
                Ok(ChannelCommandResponse {
                    mode: response.mode,
                    session: response.sessions.pop(),
                    directive: None,
                })
            },
            device,
            None,
            live,
        )
        .await
        .unwrap();
        complete(&mut channels, epoch, Ok((result, device)));
        assert!(channels.ordinary_selected);
        assert!(!channels.reconcile_pending);
        assert_eq!(channels.mode.sessions[0].position_ms, 123_000);
        assert_eq!(
            channels.mode.sessions[0].status,
            ChannelSessionStatus::Paused
        );
    }

    #[tokio::test]
    async fn other_device_channel_and_unavailable_service_do_not_block_ordinary_play()
     {
        let device = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut channels = ChannelsState::default();
        let live = fence_ordinary(&mut channels, "fixture");
        let calls = AtomicUsize::new(0);
        let result = reconcile(
            async { Ok(retained(other)) },
            |_| async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err("must not send Exit".into())
            },
            device,
            None,
            live,
        )
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(result.mode.device_id, Some(other));
        let epoch = channels.epoch;
        complete(&mut channels, epoch, Ok((result, device)));
        let live = fence_ordinary(&mut channels, "fixture");
        let epoch = channels.epoch;
        let failed = reconcile(
            async { Err("optional endpoint unavailable".into()) },
            |_| async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err("must not write".into())
            },
            device,
            None,
            live,
        )
        .await;
        complete(&mut channels, epoch, failed.map(|m| (m, device)));
        assert!(channels.ordinary_selected && channels.reconcile_pending);
        assert_eq!(channels.mode.mode.device_id, Some(other));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn delayed_reconciliation_and_old_channel_ack_cannot_replace_new_intent()
     {
        let device = Uuid::new_v4();
        let mut channels = ChannelsState::default();
        let live = fence_ordinary(&mut channels, "fixture");
        let old_epoch = channels.epoch;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let sent = calls.clone();
        let work = tokio::spawn(reconcile(
            async move { rx.await.unwrap() },
            move |_| async move {
                sent.fetch_add(1, Ordering::SeqCst);
                Err("cancelled read must not Exit".into())
            },
            device,
            None,
            live,
        ));
        let _latest = fence_ordinary(&mut channels, "fixture");
        tx.send(Ok(retained(device))).unwrap();
        assert!(work.await.unwrap().is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        complete(&mut channels, old_epoch, Ok((retained(device), device)));
        assert!(channels.mode.mode.active_channel_id.is_none());
        assert!(channels.ordinary_selected);
        assert!(!playback_bridge::accepts_channel_delivery(&channels));
        select_channels(&mut channels);
        assert!(!channels.ordinary_selected);
        assert!(playback_bridge::accepts_channel_delivery(&channels));
    }
}
