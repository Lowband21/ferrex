use super::RemoteHub;
use crate::{
    handlers::users::auth::middleware::ValidatedAuthSessionContext,
    infra::app_state::AppState,
};
use axum::{
    Extension,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::Response,
};
use ferrex_core::domain::users::user::User;
use ferrex_remote_core::{Event, LinkId, wire::*};
use futures_util::{SinkExt, StreamExt};
use sqlx::Row;
use std::time::Duration;
use uuid::Uuid;

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
) -> Result<Response, StatusCode> {
    // Identity and eligibility are checked once, against the validated device login.
    // No row lock and no store handle enter the actor or per-frame path.
    let row = sqlx::query("SELECT d.metadata FROM auth_sessions s JOIN auth_device_sessions d ON d.id=s.device_session_id AND d.user_id=s.user_id WHERE s.id=$1 AND s.user_id=$2 AND NOT s.revoked AND s.revoked_at IS NULL AND s.expires_at>NOW() AND (s.scope='full' OR (s.scope='playback' AND s.metadata->>'ferrex_pin_login_v1'='true')) AND d.status::text IN ('pending','trusted') AND d.revoked_at IS NULL AND (d.locked_until IS NULL OR d.locked_until<=NOW())")
        .bind(auth.session_id).bind(user.id).fetch_optional(state.postgres().pool()).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?.ok_or(StatusCode::FORBIDDEN)?;
    let metadata: serde_json::Value = row
        .try_get("metadata")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let client_device_id = metadata
        .get("device_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
        .ok_or(StatusCode::FORBIDDEN)?;
    let key = DeviceKey {
        account_id: user.id,
        client_device_id,
    };
    let hub = state.context().remote();
    Ok(ws
        .max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(move |socket| serve(socket, hub, key)))
}
async fn send(socket: &mut WebSocket, frame: &ServerFrame) -> bool {
    let Ok(text) = serde_json::to_string(frame) else {
        return false;
    };
    tokio::time::timeout(
        Duration::from_millis(350),
        socket.send(Message::Text(text.into())),
    )
    .await
    .is_ok_and(|r| r.is_ok())
}
async fn finish(socket: &mut WebSocket, code: ErrorCode) {
    send(socket, &ServerFrame::Error { code }).await;
    let _ =
        tokio::time::timeout(Duration::from_millis(100), socket.close()).await;
}
async fn serve(mut socket: WebSocket, hub: RemoteHub, key: DeviceKey) {
    let first =
        tokio::time::timeout(Duration::from_secs(10), socket.next()).await;
    let hello = match first {
        Ok(Some(Ok(Message::Text(text)))) => {
            match serde_json::from_str::<ClientFrame>(&text) {
                Ok(ClientFrame::Hello(hello)) => hello,
                _ => {
                    finish(&mut socket, ErrorCode::InvalidData).await;
                    return;
                }
            }
        }
        _ => {
            finish(&mut socket, ErrorCode::InvalidData).await;
            return;
        }
    };
    let link = LinkId(Uuid::new_v4());
    let Some(mut incoming) = hub.attach(link, key, hello).await else {
        finish(&mut socket, ErrorCode::ServerRestarting).await;
        return;
    };
    let mut welcomed = false;
    loop {
        tokio::select! {
            biased;
            _ = incoming.terminal.changed() => {
                let code = (*incoming.terminal.borrow()).unwrap_or(ErrorCode::ServerRestarting);
                finish(&mut socket, code).await;
                break;
            }
            frame = incoming.commands.recv() => {
                let Some(frame) = frame else { finish(&mut socket, ErrorCode::ServerRestarting).await; break; };
                welcomed |= matches!(frame, ServerFrame::Welcome { .. });
                if !send(&mut socket, &frame).await { break; }
            }
            changed = incoming.roster.changed(), if welcomed => {
                if changed.is_err() { break; }
                let roster = incoming.roster.borrow_and_update().clone();
                if let Some(roster) = roster { if !send(&mut socket, &ServerFrame::Roster(roster)).await { break; } }
            }
            message = socket.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        let s1 = hub.now_us();
                        match serde_json::from_str::<ClientFrame>(&text) {
                            Ok(frame) => {
                                if let ClientFrame::Ping { c0 } = frame {
                                    if !send(&mut socket, &ServerFrame::Pong { c0, s1, s2: hub.now_us() }).await { break; }
                                }
                                if !hub.event(Event::Frame { link, frame }).await { break; }
                            }
                            Err(_) => { hub.event(Event::Invalid { link }).await; }
                        }
                    }
                    Some(Ok(Message::Ping(bytes))) => { if socket.send(Message::Pong(bytes)).await.is_err() { break; } }
                    Some(Ok(Message::Pong(_))) => {},
                    _ => break,
                }
            }
        }
    }
    hub.event(Event::Lost { link }).await;
}
