//! Optional device-local display preferences. No content, credentials or recovery state.
use super::model::ViewPreferences;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
static WRITER: OnceLock<Mutex<()>> = OnceLock::new();
static LATEST: AtomicU64 = AtomicU64::new(0);
#[derive(Debug, Serialize, Deserialize)]
struct File {
    version: u32,
    preferences: ViewPreferences,
}
/// The file in the folder of the settings.
fn path(folder: Option<PathBuf>) -> Result<PathBuf, String> {
    folder
        .map(|folder| folder.join("library-views-v1.json"))
        .ok_or_else(|| "Display preference directory unavailable".into())
}
pub async fn load(folder: Option<PathBuf>) -> Result<ViewPreferences, String> {
    tokio::task::spawn_blocking(|| {
        let path = path(folder)?;
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ViewPreferences::default());
            }
            Err(e) => return Err(e.to_string()),
        };
        let file: File =
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if file.version != 1 {
            return Err("Unsupported display preference version".into());
        }
        Ok(file.preferences)
    })
    .await
    .map_err(|e| e.to_string())?
}
/// Assign before scheduling so a late older task can never overwrite a new choice.
pub fn next_write() -> u64 {
    LATEST.fetch_add(1, Ordering::SeqCst) + 1
}
pub async fn save(
    folder: Option<PathBuf>,
    preferences: ViewPreferences,
    sequence: u64,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let _guard = WRITER
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|_| "Display preference writer unavailable")?;
        if sequence != LATEST.load(Ordering::SeqCst) {
            return Ok(());
        }
        let path = path(folder)?;
        std::fs::create_dir_all(path.parent().unwrap())
            .map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(&File {
            version: 1,
            preferences,
        })
        .map_err(|e| e.to_string())?;
        let temporary =
            path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, &path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::views::library_surface::{SurfaceId, ViewMode};
    use ferrex_model::LibraryId;

    #[test]
    fn legacy_preferences_load_and_per_library_choices_round_trip_independently()
     {
        let mut file: File = serde_json::from_str(
            r#"{"version":1,"preferences":{"browse":"Wide","collections":"Posters","channels":"Wide"}}"#,
        ).unwrap();
        let first = SurfaceId::Library(LibraryId(uuid::Uuid::from_u128(41)));
        let second = SurfaceId::Library(LibraryId(uuid::Uuid::from_u128(42)));
        assert_eq!(file.preferences.mode(first), ViewMode::Wide);
        file.preferences.set(first, ViewMode::Posters);
        file.preferences.set(second, ViewMode::Wide);
        let loaded: File =
            serde_json::from_slice(&serde_json::to_vec(&file).unwrap())
                .unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.preferences.mode(first), ViewMode::Posters);
        assert_eq!(loaded.preferences.mode(second), ViewMode::Wide);
        assert_eq!(
            loaded.preferences.mode(SurfaceId::BrowseAll),
            ViewMode::Wide
        );
        assert_eq!(
            loaded.preferences.mode(SurfaceId::Collections),
            ViewMode::Posters
        );
    }
}
