//! C1 authority identities and bounds. Read-target grants cannot control playback.
use uuid::Uuid;

pub const PROTOCOL_VERSION: u16 = 1;
pub const HEARTBEAT_SECONDS: i64 = 10;
pub const PRESENCE_SECONDS: i64 = 30;
pub const GRANT_SECONDS: i64 = 300;
pub const MAX_RECEIVERS: i64 = 16;
pub const MAX_GRANTS: i64 = 64;
/// Mutation requests are valid for one day. Receipts outlive that window so
/// cleanup cannot turn an old idempotency key into a fresh mutation.
pub const REQUEST_SECONDS: i64 = 86_400;
pub const MAX_RECEIPTS: i64 = 4096;

/// Constructed from validated authentication, never deserialized from a request.
#[derive(Clone, Copy, Debug)]
pub struct CompanionActor {
    pub owner_id: Uuid,
    pub auth_session_id: Uuid,
}

pub mod operations;

pub mod connected;
