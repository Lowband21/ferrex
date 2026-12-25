//! The sizes that somebody gave to panes. They belong to this device, as its
//! screen does.

use ferrex_player_kit::Panes;
use std::path::Path;

/// Reads the sizes that a file in the folder of the settings keeps.
pub fn stored(folder: Option<&Path>, file: &str) -> Panes {
    let read = || {
        let bytes = std::fs::read(folder?.join(file)).ok()?;
        serde_json::from_slice(&bytes).ok()
    };
    read().unwrap_or_default()
}

/// Keeps sizes in such a file. If that does not work, it is no reason to
/// bother anyone.
pub fn store(folder: Option<&Path>, file: &str, panes: &Panes) {
    let Some(folder) = folder else {
        return;
    };
    let file = folder.join(file);
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(folder)?;
        let new = file.with_extension("new");
        std::fs::write(&new, serde_json::to_vec_pretty(panes)?)?;
        std::fs::rename(new, &file)
    };
    if let Err(error) = write() {
        log::warn!("{} is not kept: {error}", file.display());
    }
}
