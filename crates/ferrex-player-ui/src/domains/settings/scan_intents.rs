//! Durable scan attempts. Check never POSTs, and a later attempt retains its predecessors.
use ferrex_core::player_prelude::{
    LibraryId, ScanCommandAcceptedResponse, ScanLifecycleStatus, ScanRunMode,
    ScanStartDisposition, StartScanRequest,
};
use ferrex_player_api::admin::AdminSession;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};
use uuid::Uuid;

pub mod controls;
#[cfg(test)]
mod tests;
mod wire;

static JOURNAL: Mutex<()> = Mutex::new(());
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Intent {
    /// The submitted command UUID. Never replace it with an actual run identity.
    pub correlation: Uuid,
    pub dispatched: bool,
    pub accepted: Option<Uuid>,
    #[serde(default)]
    pub canonical: Option<Uuid>,
    #[serde(default)]
    pub disposition: Option<ScanStartDisposition>,
    #[serde(default)]
    pub terminal: Option<TerminalFact>,
    #[serde(default)]
    pub previous: Vec<Previous>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TerminalFact {
    pub scan_id: Uuid,
    pub canonical: Option<Uuid>,
    pub status: ScanLifecycleStatus,
    pub sequence: u64,
    pub observed_at: chrono::DateTime<chrono::Utc>,
}
/// The old settled-only schema decodes here too; unknown attempts keep status null.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Previous {
    pub correlation: Uuid,
    #[serde(default = "was_dispatched")]
    pub dispatched: bool,
    pub scan_id: Option<Uuid>,
    pub status: Option<ScanLifecycleStatus>,
    #[serde(default)]
    pub canonical: Option<Uuid>,
    #[serde(default)]
    pub disposition: Option<ScanStartDisposition>,
    #[serde(default)]
    pub terminal: Option<TerminalFact>,
}
fn was_dispatched() -> bool {
    true
}
impl Intent {
    fn new(previous: Vec<Previous>) -> Self {
        Self {
            correlation: Uuid::new_v4(),
            dispatched: false,
            accepted: None,
            canonical: None,
            disposition: None,
            terminal: None,
            previous,
        }
    }
    fn retained(&self) -> Previous {
        Previous {
            correlation: self.correlation,
            dispatched: self.dispatched,
            scan_id: self.accepted,
            status: self.terminal.as_ref().map(|t| t.status.clone()),
            canonical: self.canonical,
            disposition: self.disposition,
            terminal: self.terminal.clone(),
        }
    }
}
struct Journal(PathBuf);
impl Journal {
    fn open() -> Result<Self, String> {
        Ok(Self(
            dirs::config_dir()
                .ok_or("Settings directory unavailable")?
                .join("ferrex-player/scan-intents.json"),
        ))
    }
    fn read(&self) -> Result<BTreeMap<String, Intent>, String> {
        match std::fs::read(&self.0) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                "Saved scan requests are unreadable. No scan was started."
                    .into()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(BTreeMap::new())
            }
            Err(e) => Err(e.to_string()),
        }
    }
    fn update<T>(
        &self,
        f: impl FnOnce(&mut BTreeMap<String, Intent>) -> Result<T, String>,
    ) -> Result<T, String> {
        use std::io::Write;
        let _lock = JOURNAL
            .lock()
            .map_err(|_| "Scan receipt store unavailable")?;
        let mut all = self.read()?;
        let original = all.clone();
        let result = f(&mut all)?;
        if all == original {
            return Ok(result);
        }
        let parent = self.0.parent().ok_or("Settings directory unavailable")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| e.to_string())?;
        tmp.write_all(&serde_json::to_vec(&all).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        tmp.persist(&self.0).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        std::fs::File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| e.to_string())?;
        Ok(result)
    }
    fn current(&self, key: &str) -> Result<Option<Intent>, String> {
        let _lock = JOURNAL
            .lock()
            .map_err(|_| "Scan receipt store unavailable")?;
        Ok(self.read()?.remove(key))
    }
}
pub fn key(state: &crate::state::State, id: LibraryId) -> Option<String> {
    Some(format!(
        "{}|{}|{}",
        state.server_url,
        state.domains.auth.state.user_permissions.as_ref()?.user_id,
        id
    ))
}
pub fn current(key: &str) -> Result<Option<Intent>, String> {
    Journal::open()?.current(key)
}

#[derive(Clone, Debug)]
pub struct Status {
    pub scan_id: Uuid,
    pub correlation_id: Option<Uuid>,
    pub status: ScanLifecycleStatus,
    pub sequence: u64,
}
impl Status {
    fn fact(&self) -> TerminalFact {
        TerminalFact {
            scan_id: self.scan_id,
            canonical: self.correlation_id,
            status: self.status.clone(),
            sequence: self.sequence,
            observed_at: chrono::Utc::now(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consent {
    First,
    Terminal,
    KeepUnresolved,
}
#[derive(Clone, Debug)]
pub struct Observation {
    pub intent: Option<Intent>,
    pub scan: Option<Status>,
    pub saved_terminal: bool,
    pub checked: bool,
    /// None means a permitted fresh no-active read was unavailable.
    pub active_manual: Option<bool>,
    pub admission: Option<ScanCommandAcceptedResponse>,
    pub previous: BTreeMap<Uuid, Status>,
}
fn from_fact(fact: &TerminalFact) -> Status {
    Status {
        scan_id: fact.scan_id,
        correlation_id: fact.canonical,
        status: fact.status.clone(),
        sequence: fact.sequence,
    }
}
impl Observation {
    pub fn local(intent: Option<Intent>) -> Self {
        let scan = intent
            .as_ref()
            .and_then(|i| i.terminal.as_ref())
            .map(from_fact);
        Self {
            saved_terminal: scan.is_some(),
            intent,
            scan,
            checked: false,
            active_manual: None,
            admission: None,
            previous: BTreeMap::new(),
        }
    }
    pub fn consent(&self) -> Option<Consent> {
        if !self.checked || self.active_manual != Some(false) {
            return None;
        }
        match &self.intent {
            None => Some(Consent::First),
            Some(_)
                if self
                    .scan
                    .as_ref()
                    .is_some_and(|s| s.status.is_terminal()) =>
            {
                Some(Consent::Terminal)
            }
            Some(i) if i.dispatched && self.scan.is_none() => {
                Some(Consent::KeepUnresolved)
            }
            _ => None,
        }
    }
    pub fn can_start_new(&self) -> bool {
        self.consent().is_some()
    }
}

#[derive(Clone, Copy, Default)]
struct Support {
    durable: bool,
    active: bool,
}
#[async_trait::async_trait]
trait Client: Sync {
    fn is_current(&self) -> bool;
    async fn capabilities(&self, _id: LibraryId) -> Result<Support, String> {
        Ok(Support::default())
    }
    async fn command(
        &self,
        _id: LibraryId,
        _command: Uuid,
    ) -> Result<Option<wire::Command>, String> {
        Ok(None)
    }
    async fn run(
        &self,
        _id: LibraryId,
        _scan: Uuid,
    ) -> Result<Option<wire::Run>, String> {
        Ok(None)
    }
    async fn point(
        &self,
        _id: LibraryId,
        _scan: Uuid,
    ) -> Result<Option<Status>, String> {
        Ok(None)
    }
    async fn active(
        &self,
        id: LibraryId,
        _support: Support,
    ) -> Result<Option<bool>, String> {
        Ok(Some(records(self.scans().await?)?.iter().any(|r| {
            r.library_id == id
                && r.mode == ScanRunMode::Manual
                && r.status.is_active()
        })))
    }
    async fn scans(&self) -> Result<Vec<Value>, String>;
    async fn dispatch(
        &self,
        id: LibraryId,
        command: Uuid,
    ) -> Result<ScanCommandAcceptedResponse, String>;
}
#[async_trait::async_trait]
impl Client for AdminSession {
    fn is_current(&self) -> bool {
        AdminSession::is_current(self)
    }
    async fn capabilities(&self, id: LibraryId) -> Result<Support, String> {
        match self
            .request::<wire::Capabilities>(
                Method::GET,
                &format!("/api/v1/libraries/{id}/scans:capabilities"),
                None,
            )
            .await
        {
            Ok(c) => c.negotiate(),
            Err(e) if e.status == Some(404) => Ok(Support::default()),
            Err(e) => Err(e.message),
        }
    }
    async fn command(
        &self,
        id: LibraryId,
        command: Uuid,
    ) -> Result<Option<wire::Command>, String> {
        let response: wire::CommandLookup = self
            .request(
                Method::GET,
                &format!("/api/v1/libraries/{id}/scan-commands/{command}"),
                None,
            )
            .await
            .map_err(|e| e.message)?;
        if response.version != 1 {
            return Err("Unsupported scan command response version".into());
        }
        Ok(response.command)
    }
    async fn run(
        &self,
        id: LibraryId,
        scan: Uuid,
    ) -> Result<Option<wire::Run>, String> {
        let response: wire::RunLookup = self
            .request(
                Method::GET,
                &format!("/api/v1/libraries/{id}/scans/{scan}"),
                None,
            )
            .await
            .map_err(|e| e.message)?;
        if response.version != 1 {
            return Err("Unsupported durable scan response version".into());
        }
        Ok(response.run)
    }
    async fn point(
        &self,
        id: LibraryId,
        scan: Uuid,
    ) -> Result<Option<Status>, String> {
        let response: Value = match self
            .request(
                Method::GET,
                &format!("/api/v1/scan/progress?scan_id={scan}"),
                None,
            )
            .await
        {
            Ok(v) => v,
            Err(e) if e.status == Some(404) || e.status == Some(403) => {
                return Ok(None);
            }
            Err(e) => return Err(e.message),
        };
        if response["scan_id"].as_str() != Some(scan.to_string().as_str()) {
            return Err("Progress response names a different scan".into());
        }
        let Some(value) = response.get("latest").filter(|v| !v.is_null())
        else {
            return Ok(None);
        };
        let record: Record = serde_json::from_value(value.clone())
            .map_err(|_| "Unexpected scan progress response")?;
        if record.library_id != id
            || record.scan_id != scan
            || record.mode != ScanRunMode::Manual
        {
            return Err(
                "Progress response names a different library/run".into()
            );
        }
        Ok(Some(record.status()))
    }
    async fn active(
        &self,
        id: LibraryId,
        support: Support,
    ) -> Result<Option<bool>, String> {
        if support.active {
            let response: wire::ActiveLookup = self
                .request(
                    Method::GET,
                    &format!("/api/v1/libraries/{id}/scans:active"),
                    None,
                )
                .await
                .map_err(|e| e.message)?;
            if response.version != 1 {
                return Err("Unsupported active scan response version".into());
            }
            for run in &response.runs {
                run.validate_scope(id, None)?;
                if !run.status.is_active() {
                    return Err(
                        "The active scan response contains a terminal run"
                            .into(),
                    );
                }
            }
            return Ok(Some(
                response.runs.iter().any(|r| r.mode == ScanRunMode::Manual),
            ));
        }
        let response: Value = match self
            .request(Method::GET, "/api/v1/scan/active", None)
            .await
        {
            Ok(v) => v,
            Err(_) => return Ok(None), // Durable point recovery remains usable for scoped actors.
        };
        let rows = response["scans"]
            .as_array()
            .ok_or("Unexpected active scan response")?;
        Ok(Some(records(rows.clone())?.iter().any(|r| {
            r.library_id == id
                && r.mode == ScanRunMode::Manual
                && r.status.is_active()
        })))
    }
    async fn scans(&self) -> Result<Vec<Value>, String> {
        let active: Value = self
            .request(Method::GET, "/api/v1/scan/active", None)
            .await
            .map_err(|e| e.message)?;
        let history: Value = self
            .request(Method::GET, "/api/v1/scan/history?limit=100", None)
            .await
            .map_err(|e| e.message)?;
        let active = active["scans"]
            .as_array()
            .ok_or("Unexpected active scan response")?;
        let history = history["history"]
            .as_array()
            .ok_or("Unexpected scan history response")?;
        Ok(active.iter().chain(history).cloned().collect())
    }
    async fn dispatch(
        &self,
        id: LibraryId,
        command: Uuid,
    ) -> Result<ScanCommandAcceptedResponse, String> {
        self.request(
            Method::POST,
            &format!("/api/v1/libraries/{id}/scans:start"),
            Some(
                serde_json::to_value(StartScanRequest {
                    correlation_id: Some(command),
                    mode: None,
                })
                .map_err(|e| e.to_string())?,
            ),
        )
        .await
        .map_err(|e| e.message)
    }
}
/// Existing Pause/Resume/Cancel status reader remains on its established path.
pub async fn scans(session: &AdminSession) -> Result<Vec<Value>, String> {
    Client::scans(session).await
}

#[derive(Deserialize)]
struct Record {
    library_id: LibraryId,
    scan_id: Uuid,
    #[serde(default)]
    correlation_id: Option<Uuid>,
    status: ScanLifecycleStatus,
    #[serde(default)]
    mode: ScanRunMode,
    #[serde(default)]
    sequence: u64,
}
impl Record {
    fn status(&self) -> Status {
        Status {
            scan_id: self.scan_id,
            correlation_id: self.correlation_id,
            status: self.status.clone(),
            sequence: self.sequence,
        }
    }
}
fn records(values: Vec<Value>) -> Result<Vec<Record>, String> {
    values
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<_, _>>()
        .map_err(|_| {
            "Unexpected scan status response; no new scan was started".into()
        })
}
fn matching(
    records: &[Record],
    id: LibraryId,
    command: Uuid,
    accepted: Option<Uuid>,
) -> Option<Status> {
    records
        .iter()
        .find(|r| {
            r.library_id == id
                && r.mode == ScanRunMode::Manual
                && accepted.map_or_else(
                    || {
                        r.correlation_id == Some(command)
                            || r.scan_id == command
                    },
                    |known| r.scan_id == known,
                )
        })
        .map(Record::status)
}
async fn resolve(
    client: &impl Client,
    id: LibraryId,
    command: Uuid,
    accepted: Option<Uuid>,
    durable: bool,
) -> Result<(Option<Status>, Option<ScanCommandAcceptedResponse>), String> {
    if durable {
        if let Some(result) = client.command(id, command).await? {
            result.validate(id, command)?;
            if accepted.is_some_and(|known| known != result.run.scan_id) {
                return Err("The durable command binding differs from the saved admission".into());
            }
            return Ok((Some(result.run.status()), Some(result.admission)));
        }
        if let Some(scan) = accepted
            && let Some(run) = client.run(id, scan).await?
        {
            run.validate(id, Some(scan))?;
            return Ok((Some(run.status()), None));
        }
        // A supported server's null command is not a historical alias. A
        // retained actual ID from a received ACK can be looked up above; never
        // manufacture a command binding from a coincident history correlation.
        return Ok((None, None));
    } else {
        let rows = records(client.scans().await?)?;
        if let Some(status) = matching(&rows, id, command, accepted) {
            return Ok((Some(status), None));
        }
    }
    if let Some(scan) = accepted {
        return Ok((client.point(id, scan).await?, None));
    }
    Ok((None, None))
}
fn remember(
    status: &Status,
    accepted: &mut Option<Uuid>,
    canonical: &mut Option<Uuid>,
    terminal: &mut Option<TerminalFact>,
) -> Result<(), String> {
    if accepted.is_some_and(|known| known != status.scan_id)
        || (canonical.is_some()
            && status.correlation_id.is_some()
            && *canonical != status.correlation_id)
        || terminal.as_ref().is_some_and(|fact| {
            fact.scan_id != status.scan_id || fact.status != status.status
        })
    {
        return Err("The scan response contradicts the saved run binding or terminal observation. The original evidence is retained.".into());
    }
    *accepted = Some(status.scan_id);
    if status.correlation_id.is_some() {
        *canonical = status.correlation_id;
    }
    if status.status.is_terminal()
        && !terminal.as_ref().is_some_and(|t| {
            t.scan_id == status.scan_id
                && t.status == status.status
                && t.sequence >= status.sequence
        })
    {
        *terminal = Some(status.fact());
    }
    Ok(())
}
async fn check_selected(
    client: &impl Client,
    journal: &Journal,
    key: &str,
    id: LibraryId,
    selected: Option<Uuid>,
) -> Result<Observation, String> {
    let initial = journal.current(key)?;
    let chosen = selected
        .map(|command| {
            initial
                .as_ref()
                .and_then(|i| {
                    i.previous.iter().find(|p| p.correlation == command)
                })
                .ok_or("This previous request is no longer selected")
        })
        .transpose()?;
    let command = chosen
        .map(|p| p.correlation)
        .or_else(|| initial.as_ref().map(|i| i.correlation));
    let accepted = chosen.and_then(|p| p.scan_id).or_else(|| {
        if selected.is_none() {
            initial.as_ref().and_then(|i| i.accepted)
        } else {
            None
        }
    });
    let support = client.capabilities(id).await?;
    let (status, admission) = match command {
        Some(command) => {
            resolve(client, id, command, accepted, support.durable).await?
        }
        None => (None, None),
    };
    if let Some(status) = &status {
        let known = if let Some(previous) = chosen {
            previous.canonical
        } else {
            initial.as_ref().and_then(|i| i.canonical)
        };
        if known.is_some()
            && status.correlation_id.is_some()
            && known != status.correlation_id
        {
            return Err(
                "The run correlation differs from the saved admission".into()
            );
        }
    }
    let active = client.active(id, support).await.unwrap_or(None);
    if !client.is_current() {
        return Err("Account or server changed. Reopen Libraries.".into());
    }
    let updated = journal.update(|all| {
        if all.get(key).map(|i| i.correlation)
            != initial.as_ref().map(|i| i.correlation)
        {
            return Err(
                "The saved request changed. Check scan status again.".into()
            );
        }
        if let Some(saved) = all.get_mut(key) {
            if let Some(previous) = selected {
                let p = saved
                    .previous
                    .iter_mut()
                    .find(|p| p.correlation == previous)
                    .ok_or("Previous request changed")?;
                if let Some(s) = &status {
                    remember(
                        s,
                        &mut p.scan_id,
                        &mut p.canonical,
                        &mut p.terminal,
                    )?;
                    if s.status.is_terminal() {
                        p.status = Some(s.status.clone());
                    }
                }
                if let Some(a) = &admission {
                    p.disposition = Some(a.disposition);
                }
            } else {
                if let Some(s) = &status {
                    remember(
                        s,
                        &mut saved.accepted,
                        &mut saved.canonical,
                        &mut saved.terminal,
                    )?;
                }
                if let Some(a) = &admission {
                    saved.disposition = Some(a.disposition);
                }
            }
        }
        Ok(all.get(key).cloned())
    })?;
    let mut observation = Observation::local(updated);
    observation.checked = true;
    observation.active_manual = active;
    if let Some(previous) = selected {
        if let Some(s) = status {
            observation.previous.insert(previous, s);
        }
    } else if status.is_some() {
        observation.scan = status;
        observation.saved_terminal = false;
        observation.admission = admission;
    }
    Ok(observation)
}
async fn check_with(
    client: &impl Client,
    journal: &Journal,
    key: &str,
    id: LibraryId,
) -> Result<Observation, String> {
    check_selected(client, journal, key, id, None).await
}
async fn start_with(
    client: &impl Client,
    journal: &Journal,
    key: &str,
    id: LibraryId,
    expected: Option<Uuid>,
) -> Result<Observation, String> {
    if !client.is_current() {
        return Err("Account or server changed. Reopen Libraries.".into());
    }
    let intent = journal.update(|all| {
        if all.get(key).map(|i| i.correlation) != expected {
            return Err(
                "The saved request changed. Check scan status again.".into()
            );
        }
        Ok(all
            .entry(key.into())
            .or_insert_with(|| Intent::new(vec![]))
            .clone())
    })?;
    let before = check_with(client, journal, key, id).await?;
    if before.intent.as_ref().map(|i| i.correlation) != Some(intent.correlation)
    {
        return Err(
            "The saved request changed. Check scan status again.".into()
        );
    }
    if before.scan.is_some() {
        return Ok(before);
    }
    if intent.dispatched {
        return Err("The original start is unconfirmed. Check scan status; no new scan was started.".into());
    }
    if before.active_manual == Some(true) {
        return Err("A manual scan is already active. Check its status before starting another.".into());
    }
    journal.update(|all| {
        let saved = all.get_mut(key).ok_or("Saved scan request changed")?;
        if saved.correlation != intent.correlation || saved.dispatched {
            return Err(
                "This request was already sent. Check scan status.".into()
            );
        }
        saved.dispatched = true;
        Ok(())
    })?;
    let response = client.dispatch(id, intent.correlation).await;
    let accepted = response
        .as_ref()
        .ok()
        .filter(|r| {
            r.mode == ScanRunMode::Manual
                && !r.scan_id.is_nil()
                && !r.correlation_id.is_nil()
        })
        .cloned();
    if let Some(ack) = &accepted {
        journal.update(|all| {
            let saved = all.get_mut(key).ok_or("Saved scan request changed")?;
            if saved.correlation != intent.correlation {
                return Err("Saved scan request changed".into());
            }
            saved.accepted = Some(ack.scan_id);
            saved.canonical = Some(ack.correlation_id);
            saved.disposition = Some(ack.disposition);
            Ok(())
        })?;
    }
    if let Ok(mut after) = check_with(client, journal, key, id).await
        && after.scan.is_some()
    {
        if after.admission.is_none() {
            after.admission = accepted;
        }
        return Ok(after);
    }
    if let Some(ack) = accepted {
        let mut observation = Observation::local(journal.current(key)?);
        observation.scan = Some(Status {
            scan_id: ack.scan_id,
            correlation_id: Some(ack.correlation_id),
            status: ack.status.clone(),
            sequence: 0,
        });
        observation.saved_terminal = false;
        observation.admission = Some(ack);
        return Ok(observation);
    }
    Err(format!(
        "{} Check the original request status. No automatic retry was sent.",
        response.err().unwrap_or_else(|| {
            "The acknowledgement was not a valid manual scan admission.".into()
        })
    ))
}
async fn new_with(
    client: &impl Client,
    journal: &Journal,
    key: &str,
    id: LibraryId,
    expected: Option<Uuid>,
    consent: Consent,
) -> Result<Observation, String> {
    let before = check_with(client, journal, key, id).await?;
    let actual = before.consent();
    if before.intent.as_ref().map(|i| i.correlation) != expected
        || !(actual == Some(consent)
            || (consent == Consent::KeepUnresolved
                && actual == Some(Consent::Terminal)))
    {
        return Err("The previous request or current scan state changed. Its receipt was preserved; check again before a separate scan.".into());
    }
    let next = journal.update(|all| {
        if all.get(key).map(|i| i.correlation) != expected {
            return Err(
                "The saved request changed. Check scan status again.".into()
            );
        }
        let mut previous =
            all.get(key).map(|i| i.previous.clone()).unwrap_or_default();
        if let Some(old) = all.get(key) {
            previous.push(old.retained());
        }
        let next = Intent::new(previous);
        let command = next.correlation;
        all.insert(key.into(), next);
        Ok(command)
    })?;
    start_with(client, journal, key, id, Some(next)).await
}
pub async fn check(
    session: &AdminSession,
    key: &str,
    id: LibraryId,
) -> Result<Observation, String> {
    check_with(session, &Journal::open()?, key, id).await
}
pub async fn check_previous(
    session: &AdminSession,
    key: &str,
    id: LibraryId,
    command: Uuid,
) -> Result<Observation, String> {
    check_selected(session, &Journal::open()?, key, id, Some(command)).await
}
pub async fn new_scan(
    session: &AdminSession,
    key: &str,
    id: LibraryId,
    expected: Option<Uuid>,
    consent: Consent,
) -> Result<Observation, String> {
    new_with(session, &Journal::open()?, key, id, expected, consent).await
}
pub async fn start_observed(
    session: &AdminSession,
    key: &str,
    id: LibraryId,
    expected: Option<Uuid>,
) -> Result<Observation, String> {
    start_with(session, &Journal::open()?, key, id, expected).await
}
/// Compatibility adapter; use only a genuinely received/bound admission identity.
pub async fn start(
    session: AdminSession,
    key: String,
    id: LibraryId,
) -> Result<ScanCommandAcceptedResponse, String> {
    let journal = Journal::open()?;
    let expected = journal.current(&key)?.map(|i| i.correlation);
    let observation =
        start_with(&session, &journal, &key, id, expected).await?;
    observation.admission.ok_or_else(|| "The original status is preserved. Use Check scan status to review it.".into())
}
