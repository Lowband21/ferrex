//! The sizes that somebody gave to panes. They belong to this device, as its
//! screen does.

use ferrex_player_kit::Panes;
use std::path::PathBuf;

fn file(window: &str) -> Option<PathBuf> {
    let folder = dirs::config_dir()?.join("ferrex-player");
    Some(folder.join(format!("panes-{window}.json")))
}

/// Reads the sizes that are kept for a window, such as `settings`.
pub fn stored(window: &str) -> Panes {
    let read = || {
        let bytes = std::fs::read(file(window)?).ok()?;
        serde_json::from_slice(&bytes).ok()
    };
    read().unwrap_or_default()
}

/// Keeps the sizes of a window. One that cannot be kept is no reason to
/// bother anyone.
pub fn store(window: &str, panes: &Panes) {
    let write = || -> std::io::Result<()> {
        let Some(file) = file(window) else {
            return Ok(());
        };
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let new = file.with_extension("new");
        std::fs::write(&new, serde_json::to_vec_pretty(panes)?)?;
        std::fs::rename(new, file)
    };
    if let Err(error) = write() {
        log::warn!("the panes of {window} are not kept: {error}");
    }
}
