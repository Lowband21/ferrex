//! Small configuration utility helpers shared by loader and validation code.
//!
//! Utilities in this module normalize paths and parse compact configuration
//! strings into strongly typed Ferrex config values.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Parse a boolean value from a raw string, accepting common env-style forms.
///
/// Accepted truthy values (case-insensitive): `"1"`, `"true"`, `"yes"`, `"on"`.
/// Accepted falsy values: `"0"`, `"false"`, `"no"`, `"off"`.
pub fn parse_bool(raw: &str) -> Option<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Read a variable using [`parse_bool`], returning `None` for missing or
/// invalid values.
pub fn parse_bool_var(name: &str) -> Option<bool> {
    env::var(name).ok().and_then(|raw| parse_bool(&raw))
}

/// Whether this runs in a container. Only the settings of one have a `PUID`.
pub fn in_a_container() -> bool {
    env::var_os("PUID").is_some()
}

/// What the system says about everything that is mapped into this container.
pub fn mounts() -> Option<String> {
    if !in_a_container() {
        return None;
    }
    fs::read_to_string("/proc/self/mountinfo").ok()
}

/// Whether a folder is a part of the container, which takes it along when
/// somebody replaces it.
pub fn goes_with_the_container(folder: &Path) -> bool {
    mounts().is_some_and(|mounts| {
        let folder = fs::canonicalize(folder);
        folder.is_ok_and(|folder| !is_mapped(&mounts, &folder))
    })
}

/// Whether a folder, or one above it, comes from outside of this container,
/// going by its [`mounts`].
pub fn is_mapped(mounts: &str, folder: &Path) -> bool {
    mapped_places(mounts).any(|place| folder.starts_with(place))
}

/// Whether somebody mapped exactly this file or folder. Nothing can take its
/// place then.
pub fn is_mapped_itself(mounts: &str, file: &Path) -> bool {
    mapped_places(mounts).any(|place| place == file)
}

/// Everything that comes from outside of this container.
pub fn mapped_places(mounts: &str) -> impl Iterator<Item = PathBuf> {
    let places = mounts.lines().filter_map(|line| line.split(' ').nth(4));
    let mapped = places.filter(|place| *place != "/");
    // Spaces separate the fields, so one in a name is written as a number.
    mapped.map(|place| place.replace("\\040", " ").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_from_outside_of_a_container_is_recognized() {
        let mounts = "\
            1201 854 0:209 / / rw - overlay overlay rw,upperdir=/var/lib/x\n\
            1207 1201 259:2 /srv/ferrex /config rw - ext4 /dev/sda2 rw\n\
            1208 1201 259:2 /srv/films /my\\040films ro - ext4 /dev/sda2 rw\n";
        let mapped = |folder| is_mapped(mounts, Path::new(folder));
        assert!(mapped("/config") && mapped("/config/postgres"));
        assert!(mapped("/my films/old"));
        assert!(!mapped("/configuration") && !mapped("/var/lib/ferrex"));
        let itself = |place| is_mapped_itself(mounts, Path::new(place));
        assert!(itself("/my films") && !itself("/my films/old"));
    }
}
