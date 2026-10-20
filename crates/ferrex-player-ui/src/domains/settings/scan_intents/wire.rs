//! Admin-scoped mapping of the frozen scan recovery contract v1.
//! These types do not add or change the server/Core DTO authority.
use super::*;

#[derive(Clone, Copy, Debug, Deserialize)]
pub(super) struct Capabilities {
    pub version: u32,
    #[serde(default)]
    pub durable_run_status: bool,
    #[serde(default)]
    pub durable_start_commands: bool,
    #[serde(default)]
    pub start_command_replay: bool,
    #[serde(default)]
    pub library_active_runs: bool,
}
impl Capabilities {
    pub fn negotiate(&self) -> Result<Support, String> {
        if !self.supported() {
            return Err("This server advertises an unsupported scan recovery contract. Original requests and observed facts are retained.".into());
        }
        Ok(Support {
            durable: true,
            active: self.library_active_runs,
        })
    }
    pub fn supported(&self) -> bool {
        let _ = self.start_command_replay; // Recovery never depends on replaying POST.
        self.version == 1
            && self.durable_run_status
            && self.durable_start_commands
    }
}
#[derive(Clone, Debug, Deserialize)]
#[allow(dead_code)] // Decode the complete versioned wire shape even for fields not rendered here.
pub(super) struct Run {
    pub scan_id: Uuid,
    pub library_id: LibraryId,
    pub mode: ScanRunMode,
    pub correlation_id: Uuid,
    pub status: ScanLifecycleStatus,
    pub sequence: u64,
    pub completed_items: u64,
    pub total_items: u64,
    pub retrying_items: u64,
    pub dead_lettered_items: u64,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub terminal_at: Option<chrono::DateTime<chrono::Utc>>,
    pub last_error: Option<String>,
}
impl Run {
    pub fn validate_scope(
        &self,
        library: LibraryId,
        expected: Option<Uuid>,
    ) -> Result<(), String> {
        if self.library_id != library
            || expected.is_some_and(|id| id != self.scan_id)
            || self.scan_id.is_nil()
            || self.correlation_id.is_nil()
            || (self.status.is_terminal() && self.terminal_at.is_none())
        {
            return Err(
                "The durable scan response does not match this library/run."
                    .into(),
            );
        }
        Ok(())
    }
    pub fn validate(
        &self,
        library: LibraryId,
        expected: Option<Uuid>,
    ) -> Result<(), String> {
        if self.mode != ScanRunMode::Manual {
            return Err("The scan response names a different scan mode".into());
        }
        self.validate_scope(library, expected)
    }
    pub fn status(&self) -> Status {
        Status {
            scan_id: self.scan_id,
            correlation_id: Some(self.correlation_id),
            status: self.status.clone(),
            sequence: self.sequence,
        }
    }
}
#[derive(Clone, Debug, Deserialize)]
#[allow(dead_code)]
pub(super) struct Command {
    pub command_id: Uuid,
    pub library_id: LibraryId,
    pub mode: ScanRunMode,
    pub admission: ScanCommandAcceptedResponse,
    pub run: Run,
    pub admitted_at: chrono::DateTime<chrono::Utc>,
}
impl Command {
    pub fn validate(
        &self,
        library: LibraryId,
        command: Uuid,
    ) -> Result<(), String> {
        if self.command_id != command
            || self.library_id != library
            || self.mode != ScanRunMode::Manual
            || self.admission.mode != ScanRunMode::Manual
            || self.admission.correlation_id != self.run.correlation_id
        {
            return Err("The durable command response does not match the original request.".into());
        }
        // Actual run ID and canonical correlation are independent of command_id,
        // including Created admission and a Reused admission for another run.
        self.run.validate(library, Some(self.admission.scan_id))
    }
}
#[derive(Deserialize)]
pub(super) struct RunLookup {
    pub version: u32,
    #[serde(deserialize_with = "required_option")]
    pub run: Option<Run>,
}
#[derive(Deserialize)]
pub(super) struct CommandLookup {
    pub version: u32,
    #[serde(deserialize_with = "required_option")]
    pub command: Option<Command>,
}

#[derive(Deserialize)]
pub(super) struct ActiveLookup {
    pub version: u32,
    pub runs: Vec<Run>,
}

fn required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}
