//! Pause-only protocol bounds; physical execution belongs to a receiver adapter.
pub const EXECUTION_SECONDS: i64 = 15;
pub const MAX_PENDING: i64 = 64;
pub const MAX_OPERATION_ROWS: i64 = 4096;
pub const OPERATION_RETENTION_DAYS: i64 = 7;

/// Current Pause receipts/witnesses support finite sessions only.
pub const PERSONAL_CHANNEL_UPGRADE_REQUIRED: &str =
    "channel_personal_companion_upgrade_required";
