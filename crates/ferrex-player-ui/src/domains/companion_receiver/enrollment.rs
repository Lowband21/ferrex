//! Durable enrollment adopts live presence; historical journal formats remain readable.
use super::{
    Receiver,
    driver::{Driver, DriverError},
    journal::{Journal, Scope, Snapshot, Transition},
};
use ferrex_core::api::types::companion::{PresenceState, ReceiverPlatform};
use ferrex_player_api::companion::CompanionSession;
use std::time::Instant;
use uuid::Uuid;
pub(super) mod rebind;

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
