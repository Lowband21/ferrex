use super::{ValidatedAuthSessionContext, actor, repo};
use crate::infra::app_state::AppState;
use axum::{
    Extension,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
};
use ferrex_core::{
    api::types::companion::{live::*, *},
    domain::{
        companion::CompanionActor, content_access::AuthorizedCorpus,
        users::user::User,
    },
};
use futures_util::{SinkExt, StreamExt};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> Response {
    ws.max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(move |socket| {
            serve(socket, state, actor(user, session), corpus)
        })
}

async fn serve(
    mut socket: WebSocket,
    state: AppState,
    actor: CompanionActor,
    corpus: AuthorizedCorpus,
) {
    let server_id = corpus.server_id();
    let first =
        tokio::time::timeout(Duration::from_secs(10), socket.next()).await;
    let Ok(Some(Ok(Message::Text(text)))) = first else {
        return;
    };
    let Ok(ClientMessage::Hello {
        version,
        platform,
        run_id,
    }) = serde_json::from_str(&text)
    else {
        return;
    };
    if run_id.is_nil()
        || !matches!(version, VERSION | 2 | NATIVE_OBSERVATION_PROTOCOL_VERSION)
    {
        return;
    }
    let repository = repo(&state);
    let Ok(current) = repository.current_receiver(actor).await else {
        return;
    };
    let hub = state.companion_live();
    let persisted_resume = if version >= 2 {
        if let Some(current) = &current {
            repository
                .resume_connected_executor_live_run(
                    actor,
                    current.incarnation,
                    run_id,
                )
                .await
                .ok()
                .flatten()
        } else {
            None
        }
    } else {
        None
    };
    let resumed = if persisted_resume.is_some() {
        persisted_resume
    } else if let Some(current) = &current {
        let key = TargetKey {
            server_id,
            account_id: actor.owner_id,
            client_device_id: current.client_device_id,
        };
        if current.state == PresenceState::Fresh
            && hub.remembered(&key, run_id, current.incarnation)
        {
            repository
                .heartbeat(
                    actor,
                    current.incarnation,
                    current.sequence.saturating_add(1),
                )
                .await
                .ok()
        } else {
            None
        }
    } else {
        None
    };
    let presence = match resumed {
        Some(presence) => presence,
        None => match repository
            .register(
                actor,
                RegisterReceiver {
                    request_id: Uuid::now_v7(),
                    issued_at: chrono::Utc::now(),
                    expected_incarnation: current.map(|c| c.incarnation),
                    platform,
                    protocol_version: 1,
                    supported_actions: vec![],
                },
            )
            .await
        {
            Ok(presence) => presence,
            Err(_) => return,
        },
    };
    let target = Target {
        key: TargetKey {
            server_id,
            account_id: actor.owner_id,
            client_device_id: presence.client_device_id,
        },
        receiver: presence.clone(),
    };
    let connection = Uuid::new_v4();
    if repository
        .begin_live_playback_publications(
            actor,
            presence.incarnation,
            connection,
        )
        .await
        .is_err()
    {
        return;
    }
    let (mut outgoing, mut closed) =
        hub.attach_versioned(connection, run_id, target, version);
    refresh_committed(&state, actor, &corpus).await;
    let (mut sink, mut input) = socket.split();
    let mut timer = tokio::time::interval(Duration::from_secs(1));
    let mut last_input = Instant::now();
    let mut heartbeat = Instant::now();
    let mut sequence = presence.sequence;
    loop {
        tokio::select! {
            _ = closed.changed() => {
                let replaced = *closed.borrow() == Some(crate::infra::companion_live::Disconnect::Replaced);
                if replaced {
                    let text = serde_json::to_string(&ServerMessage::Replaced).unwrap();
                    let _ = tokio::time::timeout(Duration::from_secs(5), sink.send(Message::Text(text.into()))).await;
                }
                break;
            },
            message = input.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        if repository.capabilities(actor).await.is_err() { break; }
                        let Ok(mut message) = serde_json::from_str::<ClientMessage>(&text) else { break };
                        last_input = Instant::now();
                        let mut admitted_control = false;
                        match &mut message {
                            ClientMessage::Publish { state: playback } => {
                                if (version < NATIVE_OBSERVATION_PROTOCOL_VERSION && playback.native_observation_revision.is_some())
                                    || (version == NATIVE_OBSERVATION_PROTOCOL_VERSION && playback.native_observation_revision.is_none()) { continue; }
                                let projected = tokio::time::timeout(Duration::from_millis(750), repository.project_live_playback_state_for_connection(actor, presence.incarnation, connection, playback.clone())).await;
                                match projected {
                                    Ok(Ok(projected)) => {
                                        if !hub.accepted_publication(connection, projected) { break; }
                                        refresh_committed(&state, actor, &corpus).await;
                                        continue;
                                    },
                                    // Failed publication cannot pause working offline output.
                                    _ => continue,
                                }
                            }
                            ClientMessage::Subscribe { .. } => {
                                // Hydrate absent/restarted relay cache from the
                                // same current authorized projection as HTTP.
                                refresh_committed(&state, actor, &corpus).await;
                            }
                            ClientMessage::Control { id, sequence, target, incarnation, session, control_epoch, action } => {
                                let allowed = tokio::time::timeout(Duration::from_millis(750), repository.admit_live_playback_control(actor,
                                    target.client_device_id, *incarnation, session.clone(), *control_epoch, action)).await;
                                if !matches!(allowed, Ok(Ok(_))) {
                                    hub.reject_control(connection, *id, *sequence);
                                    continue;
                                }
                                admitted_control = true;
                            }
                            ClientMessage::Result { id, outcome: ControlOutcome::Observed, .. } => {
                                if let Some(epoch) = hub.stop_result_epoch(connection, *id) {
                                    if !matches!(tokio::time::timeout(Duration::from_millis(750), repository.live_stop_closure_observed(actor, presence.incarnation, epoch)).await, Ok(Ok(true))) { continue; }
                                }
                            }
                            _ => {}
                        }
                        let received = if admitted_control { hub.receive_admitted_control(connection, message) }
                            else { hub.receive(connection, message) };
                        if !received { break; }
                    }
                    Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => last_input = Instant::now(),
                    _ => break,
                }
            }
            message = outgoing.recv() => {
                let Some(message) = message else { break };
                // Revocation applies to observation delivery as well as control submission.
                if repository.capabilities(actor).await.is_err() { break; }
                let Ok(text) = serde_json::to_string(&message) else { break };
                if !tokio::time::timeout(Duration::from_secs(5), sink.send(Message::Text(text.into()))).await.is_ok_and(|r| r.is_ok()) { break; }
            }
            _ = timer.tick() => {
                if last_input.elapsed() >= Duration::from_secs(30) { break; }
                hub.expire();
                if heartbeat.elapsed() >= Duration::from_secs(10) {
                    sequence = sequence.saturating_add(1);
                    let Ok(presence) = repository.heartbeat(actor, presence.incarnation, sequence).await else { break };
                    hub.heartbeat(connection, presence);
                    heartbeat = Instant::now();
                }
            }
        }
    }
    hub.detach(connection);
    let _ = tokio::time::timeout(Duration::from_secs(5), sink.close()).await;
}

/// Post-commit delivery reads current state, never an acknowledgement payload.
/// Receiver/owner/corpus checks remain in the repository; the hub only orders and
/// fans out observations to already account-scoped connections.
async fn refresh_committed(
    state: &AppState,
    actor: CompanionActor,
    corpus: &AuthorizedCorpus,
) {
    let incarnations =
        state.companion_live().receiver_incarnations(actor.owner_id);
    if incarnations.is_empty() {
        return;
    }
    match tokio::time::timeout(
        Duration::from_millis(750),
        repo(state).connected_live_playback_states(
            actor,
            corpus,
            &incarnations,
        ),
    )
    .await
    {
        Ok(Ok(states)) => {
            for (incarnation, playback) in states {
                state.companion_live().committed_state(
                    actor.owner_id,
                    incarnation,
                    playback,
                );
            }
        }
        Ok(Err(error)) => {
            tracing::debug!(error=?error, "committed companion fanout unavailable")
        }
        Err(_) => tracing::debug!("committed companion fanout timed out"),
    }
}

pub async fn notify_changed(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let actor = request
        .extensions()
        .get::<User>()
        .zip(request.extensions().get::<ValidatedAuthSessionContext>())
        .map(|(user, context)| CompanionActor {
            owner_id: user.id,
            auth_session_id: context.session_id,
        });
    let corpus = request.extensions().get::<AuthorizedCorpus>().cloned();
    let mutation = request.method() != axum::http::Method::GET;
    let connected = request.uri().path().contains("/connected/");
    let publication = request.uri().path().ends_with("/state");
    let response = next.run(request).await;
    if mutation && connected && response.status().is_success() {
        if let (Some(actor), Some(corpus)) = (actor, corpus) {
            refresh_committed(&state, actor, &corpus).await;
            if !publication {
                state.companion_live().notify_durable(actor.owner_id);
            }
        }
    }
    response
}
