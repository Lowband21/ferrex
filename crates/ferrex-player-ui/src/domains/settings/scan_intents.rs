//! Durable, non-secret scan intent receipts. Checking an uncertain intent never starts it again.
use ferrex_core::player_prelude::{
    LibraryId, ScanCommandAcceptedResponse, StartScanRequest,
};
use ferrex_player_api::admin::AdminSession;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Mutex};
use uuid::Uuid;
static JOURNAL: Mutex<()> = Mutex::new(());
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Intent {
    pub correlation: Uuid,
    pub dispatched: bool,
    pub accepted: Option<Uuid>,
}
fn journal<T>(
    f: impl FnOnce(&mut BTreeMap<String, Intent>) -> T,
) -> Result<T, String> {
    let _lock = JOURNAL
        .lock()
        .map_err(|_| "Scan receipt store unavailable")?;
    let path = dirs::config_dir()
        .ok_or("Settings directory unavailable")?
        .join("ferrex-player/scan-intents.json");
    let mut all = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(
            |_| "Scan receipt store is unreadable; no scan was dispatched",
        )?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(e.to_string()),
    };
    let result = f(&mut all);
    std::fs::create_dir_all(path.parent().unwrap())
        .map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&all).unwrap())
        .map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())?;
    Ok(result)
}
pub fn key(state: &crate::state::State, id: LibraryId) -> Option<String> {
    Some(format!(
        "{}|{}|{}",
        state.server_url,
        state.domains.auth.state.user_permissions.as_ref()?.user_id,
        id
    ))
}
pub fn prepare(key: &str) -> Result<(), String> {
    journal(|all| {
        all.remove(key);
    })
}
pub async fn scans(session: &AdminSession) -> Result<Vec<Value>, String> {
    let active: Value = session
        .request(Method::GET, "/api/v1/scan/active", None)
        .await
        .map_err(|e| e.message)?;
    let history: Value = session
        .request(Method::GET, "/api/v1/scan/history?limit=100", None)
        .await
        .map_err(|e| e.message)?;
    Ok(active["scans"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(history["history"].as_array().into_iter().flatten())
        .cloned()
        .collect())
}
fn matching(
    scans: &[Value],
    intent: &Intent,
) -> Option<ScanCommandAcceptedResponse> {
    scans.iter().find(|v|v["correlation_id"].as_str()==Some(&intent.correlation.to_string())||v["scan_id"].as_str()==Some(&intent.correlation.to_string())||intent.accepted.is_some_and(|id|v["scan_id"].as_str()==Some(&id.to_string()))).and_then(|v|serde_json::from_value(serde_json::json!({"scan_id":v["scan_id"],"correlation_id":intent.correlation,"status":v["status"]})).ok())
}
pub async fn start(
    session: AdminSession,
    key: String,
    id: LibraryId,
) -> Result<ScanCommandAcceptedResponse, String> {
    let mut intent = journal(|all| {
        all.entry(key.clone())
            .or_insert_with(|| Intent {
                correlation: Uuid::new_v4(),
                dispatched: false,
                accepted: None,
            })
            .clone()
    })?;
    let before = scans(&session).await?;
    if let Some(found) = matching(&before, &intent) {
        return Ok(found);
    }
    if intent.dispatched {
        return Err("The previous scan start is unconfirmed. Check scan history before preparing a separate scan; this check did not start another run.".into());
    }
    journal(|all| {
        if let Some(i) = all.get_mut(&key) {
            i.dispatched = true;
        }
    })?;
    let response: Result<ScanCommandAcceptedResponse, _> = session
        .request(
            Method::POST,
            &format!("/api/v1/libraries/{id}/scans:start"),
            Some(
                serde_json::to_value(StartScanRequest {
                    correlation_id: Some(intent.correlation),
                    mode: None,
                })
                .unwrap(),
            ),
        )
        .await;
    if let Ok(accepted) = &response {
        intent.accepted = Some(accepted.scan_id);
        journal(|all| {
            if let Some(i) = all.get_mut(&key) {
                i.accepted = intent.accepted;
            }
        })?;
    }
    let after = scans(&session).await?;
    if let Some(found) = matching(&after, &intent) {
        return Ok(found);
    }
    response.map_err(|e|format!("{} Check status before preparing a separate scan. No automatic retry was sent.",e.message))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_history_reconciles_request_or_accepted_id_without_correlation()
    {
        let id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let values =
            vec![serde_json::json!({"scan_id":id,"status":"completed"})];
        assert!(
            matching(
                &values,
                &Intent {
                    correlation: id,
                    dispatched: true,
                    accepted: None
                }
            )
            .is_some()
        );
        assert!(
            matching(
                &values,
                &Intent {
                    correlation: other,
                    dispatched: true,
                    accepted: Some(id)
                }
            )
            .is_some()
        );
        assert!(
            matching(
                &values,
                &Intent {
                    correlation: other,
                    dispatched: true,
                    accepted: None
                }
            )
            .is_none()
        );
    }
}
