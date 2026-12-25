//! The files that a restore brings back, until its database counts.
//!
//! Both have to change or neither, also when the power fails in between. So
//! the files wait in a folder of their own first, where everything shows that
//! could keep them from their places. As soon as the database counts, they
//! move. Whatever cuts that off, the next start goes on with it.

use super::archive::{Files, home_files, private};
use crate::infra::{connections, keep, keys};
use anyhow::{Context, ensure};
use ferrexctl::util::is_mapped_itself;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};
use tracing::info;

/// It lies in the server's home. A mark in the database says whether the
/// restore that made it is complete.
const FOLDER: &str = ".restored";

/// Whether a restore has left files behind.
pub fn is_there(home: &Path) -> bool {
    home.join(FOLDER).is_dir()
}

/// Writes the files of a backup where they wait, except for those that are to
/// stay as they are.
pub fn lay_ready(
    home: &Path,
    kept: &[(String, Vec<u8>)],
    files: Files,
) -> anyhow::Result<()> {
    let cannot = || format!("cannot write to {}", home.display());
    let waiting = home.join(FOLDER);
    fs::create_dir_all(&waiting).with_context(cannot)?;
    let write = |name: &str, bytes: &[u8]| {
        let mut file = private(&waiting.join(name))?;
        file.write_all(bytes)?;
        file.sync_all()
    };
    let mounts = fs::read_to_string("/proc/self/mountinfo");
    let mounts = mounts.unwrap_or_default();
    let home = home.canonicalize()?;
    for (name, bytes) in kept {
        let place = home.join(name);
        if fs::read(&place).is_ok_and(|there| there == *bytes) {
            continue;
        }
        if files == Files::Missing && place.exists() {
            if name != keys::FILE {
                continue;
            }
            // The passwords that come back need the key they were set with.
            // Somebody may still miss the other one.
            let ours = fs::read(&place).context("cannot read the keys")?;
            write(&format!("{name}.old"), &ours).with_context(cannot)?;
        }
        ensure!(
            !place.is_dir() && !is_mapped_itself(&mounts, &place),
            "{} is a folder or mapped by itself, so the file from the backup \
             cannot take its place",
            place.display()
        );
        write(name, bytes).with_context(cannot)?;
    }
    sync(&waiting);
    sync(&home);
    Ok(())
}

/// Moves the files into their places, once the database counts.
pub fn move_in(home: &Path) -> anyhow::Result<()> {
    if !is_there(home) {
        return Ok(());
    }
    let waiting = home.join(FOLDER);
    let files: io::Result<Vec<_>> = fs::read_dir(&waiting)?.collect();
    let files = files?;
    if files
        .iter()
        .any(|file| file.file_name() == connections::FILE)
    {
        // What was in use here has nothing to do with the one that comes.
        super::forget(&home.join(connections::IN_USE))?;
    }
    for file in files {
        let place = home.join(file.file_name());
        fs::rename(file.path(), &place).with_context(|| {
            let place = place.display();
            format!("the backup is restored except for {place}")
        })?;
    }
    set_aside_others(home)?;
    sync(home);
    fs::remove_dir(waiting)?;
    Ok(())
}

/// Whatever names another server now was left by the one before, and would
/// only be in the way. Somebody may still miss it.
fn set_aside_others(home: &Path) -> io::Result<()> {
    let server = |file: &Path| keep::server_in(&fs::read(file).ok()?);
    let ours = server(&home.join(keep::SERVER));
    for (name, file) in home_files(home)? {
        let theirs = server(&file);
        if ours.is_some() && theirs.is_some() && theirs != ours {
            info!("{name} belongs to another server and is set aside");
            fs::rename(&file, home.join(format!("{name}.old")))?;
        }
    }
    Ok(())
}

/// Removes the files of a restore that does not count. That has to come
/// before the mark in the database goes, or they would.
pub fn forget(home: &Path) -> io::Result<()> {
    if is_there(home) {
        fs::remove_dir_all(home.join(FOLDER))?;
        sync(home);
    }
    Ok(())
}

/// Not every file system can do this.
fn sync(folder: &Path) {
    let _ = File::open(folder).and_then(|folder| folder.sync_all());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_in_use_goes_with_the_file_that_a_backup_replaces() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let in_use = home.join(connections::IN_USE);
        for (file, stays) in [("ferrex.toml", true), (connections::FILE, false)]
        {
            fs::write(&in_use, "").unwrap();
            fs::create_dir(home.join(FOLDER)).unwrap();
            fs::write(home.join(FOLDER).join(file), "").unwrap();
            move_in(home).unwrap();
            assert!(home.join(file).exists());
            assert_eq!(in_use.exists(), stays, "{file}");
        }
    }
}
