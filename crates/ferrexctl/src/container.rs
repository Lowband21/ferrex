//! What Ferrex does first in a container.
//!
//! A home server starts a container as root and says in `PUID` and `PGID` who
//! should own its files. The programs of Ferrex see to that by themselves:
//! they hand their folders over and go on as that user in the same process.
//! So nothing else has to run before them, and nothing of root stays behind.
//! It is the same for a command that somebody runs in the container.

use crate::store::{self, Store};
use anyhow::{Context, bail, ensure};
use ferrex_settings::catalog::folders::CACHE;
use rustix::{
    fs::Mode,
    process::{Gid, Uid, geteuid, getgroups, umask},
    thread::{set_thread_gid, set_thread_groups, set_thread_uid},
};
use std::{
    collections::BTreeSet,
    env,
    fs::{self, Metadata},
    io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, chown, lchown},
        process::CommandExt,
    },
    path::Path,
    process::Command,
};

/// What a group is called whose number has no meaning in here.
const NOBODY: u32 = 65_534;

/// Goes on as the user that `PUID` and `PGID` name, if root started this
/// program. Call it before anything else happens: it starts the program anew.
///
/// Only a container's settings have a `PUID`. Everywhere else this does
/// nothing.
pub fn enter() -> anyhow::Result<()> {
    let Some(user) = number("PUID", 10)? else {
        return Ok(());
    };
    if let Some(mask) = number("UMASK", 8)? {
        ensure!(mask <= 0o777, "UMASK has to be a number such as 022");
        umask(Mode::from_raw_mode(mask));
    }
    // Someone who starts the container as another user has chosen already,
    // and whoever insists on root gets it.
    if !geteuid().is_root() || user == 0 {
        return Ok(());
    }
    let group = number("PGID", 10)?.unwrap_or(user);

    let home = store::home();
    let cache = Store::open(home.clone()).settings().get(&CACHE);
    let outside = cache.filter(|folder| !folder.starts_with(&home));
    for folder in [Some(home.clone()), outside].into_iter().flatten() {
        // A share can refuse this and still be writable for the user.
        if let Err(error) = hand_over(&folder, user, group) {
            eprintln!(
                "warning: {} does not belong to user {user} and group \
                 {group}, and that cannot be changed: {error}",
                folder.display()
            );
        }
    }

    become_user(user, group).with_context(|| {
        format!(
            "cannot go on as user {user} and group {group}. Start the \
             container as that user, or leave it the capabilities SETUID and \
             SETGID"
        )
    })?;
    let mut words = env::args_os();
    let mut again = Command::new(env::current_exe()?);
    if let Some(name) = words.next() {
        again.arg0(name);
    }
    // Root's own home is of no use to anyone else.
    let error = again.args(words).env("HOME", home).exec();
    Err(error).context("cannot start again as that user")
}

/// A number from the container's settings. Templates pass empty fields on.
fn number(name: &str, base: u32) -> anyhow::Result<Option<u32>> {
    let text = env::var(name).unwrap_or_default();
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match u32::from_str_radix(text, base) {
        Ok(number) => Ok(Some(number)),
        Err(_) => bail!("{name} has to be a number, and not {text}"),
    }
}

fn become_user(user: u32, group: u32) -> io::Result<()> {
    let known = getgroups()?;
    // Podman without root can hand on the groups of whoever runs it. They
    // have no number in here and are lost as soon as others are named.
    if !known.iter().any(|group| group.as_raw() == NOBODY) {
        let mut groups = BTreeSet::from([group]);
        groups.extend(groups_of_graphics());
        let groups: Vec<_> = groups.into_iter().map(Gid::from_raw).collect();
        set_thread_groups(&groups)?;
    }
    // This thread is the one that starts the program anew, and only the
    // rights of that one count.
    set_thread_gid(Gid::from_raw(group))?;
    set_thread_uid(Uid::from_raw(user))?;
    Ok(())
}

/// Who may open the graphics devices that the container was given. These
/// groups belong to the machine and have no names in here. Root's is left
/// out.
fn groups_of_graphics() -> impl Iterator<Item = u32> {
    let devices = [("/dev/dri", "renderD"), ("/dev", "nvidia")];
    let devices = devices.into_iter().flat_map(|(folder, start)| {
        let all = fs::read_dir(folder).into_iter().flatten().flatten();
        all.filter(move |entry| {
            entry.file_name().to_string_lossy().starts_with(start)
        })
    });
    devices
        .filter_map(|device| fs::metadata(device.path()).ok())
        .filter(|about| about.file_type().is_char_device() && about.gid() != 0)
        .map(|about| about.gid())
}

/// Gives a folder to a user, with everything in it that is not theirs yet.
fn hand_over(folder: &Path, user: u32, group: u32) -> io::Result<()> {
    let theirs = |about: &Metadata| (about.uid(), about.gid()) == (user, group);
    fs::create_dir_all(folder)?;
    if !theirs(&fs::metadata(folder)?) {
        chown(folder, Some(user), Some(group))?;
    }
    // Everything in a folder of theirs is theirs as well, so a large cache is
    // not searched at every start.
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !theirs(&entry.metadata()?) {
            give(&entry.path(), user, group)?;
        }
    }
    Ok(())
}

/// A folder comes after everything in it, so that one which was not finished
/// is found again. A link is given away, and not what it points at.
fn give(path: &Path, user: u32, group: u32) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        for entry in fs::read_dir(path)? {
            give(&entry?.path(), user, group)?;
        }
    }
    lchown(path, Some(user), Some(group))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_theirs_already_needs_no_rights() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("backups")).unwrap();
        std::os::unix::fs::symlink("/nowhere", folder.path().join("link"))
            .unwrap();
        let about = fs::metadata(folder.path()).unwrap();
        hand_over(folder.path(), about.uid(), about.gid()).unwrap();
        // Nobody but root can give something away.
        if !geteuid().is_root() {
            let other = about.uid() + 1;
            hand_over(folder.path(), other, about.gid()).unwrap_err();
        }
    }
}
