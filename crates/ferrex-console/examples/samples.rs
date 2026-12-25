//! Writes what a server with the sample household answers, for a console that
//! is tried in a browser: one file for each address.

use ferrex_console::sample::answers;
use std::{env, fs, path::PathBuf};

fn main() -> std::io::Result<()> {
    let folder = env::args_os()
        .nth(1)
        .map_or_else(PathBuf::new, PathBuf::from);
    for (address, answer) in answers() {
        let file = folder.join(address.trim_start_matches('/'));
        fs::create_dir_all(&file)?;
        fs::write(file.join("answer.json"), answer)?;
    }
    Ok(())
}
