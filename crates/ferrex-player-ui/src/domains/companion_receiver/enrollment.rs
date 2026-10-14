//! Initial own presence enrollment, using the existing journal/worker. No grant,
//! native media load, command replay, or authority-retirement mutation.
use super::{
    Receiver,
    driver::{Driver, DriverError},
    journal::{Journal, Scope, Snapshot, Transition},
};
use ferrex_core::api::types::companion::{
    PresenceState, ReceiverPlatform, RegisterReceiver,
};
use ferrex_player_api::companion::CompanionSession;
use std::{path::PathBuf, time::Instant};
use uuid::Uuid;
pub(super) mod rebind;

pub(super) async fn open(
    session: CompanionSession,
    root: PathBuf,
) -> Result<(Receiver, Driver), DriverError> {
    let started = Instant::now();
    let capabilities = session
        .capabilities()
        .map_err(DriverError::Transport)?
        .send()
        .await
        .map_err(DriverError::Transport)?;
    let native = session
        .native_capabilities()
        .map_err(DriverError::Transport)?
        .send()
        .await
        .map_err(DriverError::Transport)?;
    let current = session
        .current_receiver()
        .map_err(DriverError::Transport)?
        .send()
        .await
        .map_err(DriverError::Transport)?;
    session.check_current().map_err(DriverError::Transport)?;
    if capabilities.version != 1
        || !capabilities.target_presence
        || native.schema_version != 1
        || native.server_id.is_nil()
    {
        return Err(DriverError::Unavailable);
    }
    let identity = session.identity();
    let (journal, mut durable) = Journal::open(
        root,
        Scope {
            origin: identity.origin.clone(),
            server_id: native.server_id,
            account_id: identity.account_id,
            auth_session_id: identity.auth_session_id,
            device_session_id: identity.device_session_id,
            incarnation: None,
        },
    )
    .await?;
    let presence = match prepare_presence(
        &session,
        &journal,
        &mut durable,
        current,
        capabilities.server_time,
    )
    .await
    {
        Ok(presence) => presence,
        Err(error) => {
            let _ = journal.close().await;
            return Err(error);
        }
    };
    session.check_current().map_err(DriverError::Transport)?;
    let receiver = Receiver::from_presence(
        session,
        native.server_id,
        presence.clone(),
        capabilities.server_time,
        started,
    )
    .map_err(|_| DriverError::Unavailable)?;
    durable = journal.bind_receiver(durable.version, presence).await?;
    let driver = Driver::from_journal(&receiver, journal, durable)?;
    Ok((receiver, driver))
}
async fn prepare_presence(
    session: &CompanionSession,
    journal: &Journal,
    durable: &mut Snapshot,
    current: Option<ferrex_core::api::types::companion::ReceiverPresence>,
    issued_at: chrono::DateTime<chrono::Utc>,
) -> Result<ferrex_core::api::types::companion::ReceiverPresence, DriverError> {
    // Resolve the original durable request before adopting any current presence.
    // A dispatched/uncertain registration is GET-only, including after restart.
    let presence = if let Some(saved) = durable
        .registration
        .as_ref()
        .filter(|saved| saved.no_effect.is_none())
    {
        if saved.dispatched || saved.receipt.is_some() || current.is_some() {
            let presence = session
                .registration(saved.request_id)
                .map_err(DriverError::Transport)?
                .send()
                .await
                .map_err(DriverError::Transport)?;
            if !saved.dispatched {
                return Err(DriverError::RecoveryRequired);
            }
            write(journal, durable, Transition::Registered(presence.clone()))
                .await?;
            presence
        } else {
            let request: RegisterReceiver =
                serde_json::from_slice(&saved.bytes)
                    .map_err(|_| DriverError::Invalid)?;
            let prepared =
                session.register(&request).map_err(DriverError::Transport)?;
            if prepared.body() != Some(saved.bytes.as_slice()) {
                return Err(DriverError::Invalid);
            }
            // The durable false bit proves that no prior POST was admitted. This
            // sends that original never-dispatched request, never an uncertain one.
            write(
                journal,
                durable,
                Transition::RegistrationDispatched(request.request_id),
            )
            .await?;
            let presence = send_registration(
                journal,
                durable,
                request.request_id,
                prepared,
            )
            .await?;
            write(journal, durable, Transition::Registered(presence.clone()))
                .await?;
            presence
        }
    } else if let Some(presence) = current {
        if presence.state != PresenceState::Fresh
            || presence.platform != ReceiverPlatform::Iced
        {
            // Replacement/re-enrollment needs the separate original-executor
            // retirement path. Initial startup cannot use old presence as a bypass.
            return Err(DriverError::RecoveryRequired);
        }
        presence
    } else {
        let request = RegisterReceiver {
            request_id: Uuid::now_v7(),
            issued_at,
            expected_incarnation: None,
            platform: ReceiverPlatform::Iced,
            protocol_version: 1,
            supported_actions: vec![],
        };
        let prepared =
            session.register(&request).map_err(DriverError::Transport)?;
        write(
            journal,
            durable,
            Transition::RegistrationPrepared {
                request_id: request.request_id,
                bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
            },
        )
        .await?;
        write(
            journal,
            durable,
            Transition::RegistrationDispatched(request.request_id),
        )
        .await?;
        let presence =
            send_registration(journal, durable, request.request_id, prepared)
                .await?;
        write(journal, durable, Transition::Registered(presence.clone()))
            .await?;
        presence
    };
    Ok(presence)
}

async fn send_registration(
    journal: &Journal,
    durable: &mut Snapshot,
    request_id: Uuid,
    prepared: ferrex_player_api::companion::PreparedCompanion<
        ferrex_core::api::types::companion::ReceiverPresence,
    >,
) -> Result<ferrex_core::api::types::companion::ReceiverPresence, DriverError> {
    use ferrex_player_api::companion::Delivery;
    match prepared.send().await {
        Ok(presence) => Ok(presence),
        Err(error) => {
            let classification = match error.delivery {
                Delivery::Rejected => {
                    Some(super::journal::RegistrationNoEffect::Rejected)
                }
                Delivery::NotDispatched => {
                    Some(super::journal::RegistrationNoEffect::NotDispatched)
                }
                _ => None,
            };
            // Only this original C1 POST's reviewed definite classification can
            // close the attempt. A GET error/404 never reaches this transition.
            if let Some(classification) = classification {
                write(
                    journal,
                    durable,
                    Transition::RegistrationNoEffect {
                        request_id,
                        classification,
                    },
                )
                .await?;
            }
            Err(DriverError::Transport(error))
        }
    }
}

async fn write(
    journal: &Journal,
    durable: &mut Snapshot,
    transition: Transition,
) -> Result<(), DriverError> {
    *durable = journal
        .submit(durable.version, transition)?
        .finish()
        .await?
        .snapshot;
    Ok(())
}
#[cfg(test)]
pub(super) mod tests;
