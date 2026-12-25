//! What Ferrex does first in a container.
//!
//! A home server starts a container as root and says in `PUID` and `PGID` who
//! should own its files. The programs of Ferrex see to that by themselves:
//! the server hands its folder over and goes on as that user in the same
//! process. So nothing else has to run before it, and nothing of root stays
//! behind. A command that somebody runs in the container goes on as the same
//! user, but leaves the folders as they are.

use crate::{
    folders::patiently,
    loader,
    models::sources::EnvConfig,
    store::{self, Store},
    util::{is_mapped, mapped_places, mounts},
};
use anyhow::{Context, bail, ensure};
use ferrex_settings::catalog::{backup, folders};
use rustix::{
    fs::Mode,
    process::{Gid, Uid, geteuid, getgroups, umask},
    thread::{set_thread_gid, set_thread_groups, set_thread_uid},
};
use std::{
    collections::BTreeSet,
    env,
    fs::{self, Metadata},
    io, iter,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, chown, lchown},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
};

/// What a group is called whose number has no meaning in here.
const NOBODY: u32 = 65_534;
/// Whatever is mapped below these belongs to the system.
const SYSTEM: [&str; 4] = ["/dev", "/proc", "/run", "/sys"];

/// Goes on as the user that `PUID` and `PGID` name, if root started this
/// program. Call it before anything else happens: it starts the program anew.
/// Only the server makes its folders ready before. A command does not, least
/// of all the one that asks twice a minute whether the server is well.
///
/// Only a container's settings have a `PUID`. Everywhere else this does
/// nothing.
pub fn enter(is_server: bool) -> anyhow::Result<()> {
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
    if is_server {
        make_ready(&home, user, group);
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

/// Hands the server's own folder over, and makes those that somebody chose
/// elsewhere.
fn make_ready(home: &Path, user: u32, group: u32) {
    let settings = Store::open(home.to_owned()).settings();
    let mounts = mounts().unwrap_or_default();
    let env = EnvConfig::gather();
    let cache = loader::cache(&env, &settings, home, Some(&mounts));
    // Nobody but Ferrex keeps anything in the older folder for the cache.
    let older = loader::older_cache(&mounts).filter(|older| {
        let folder = older.clone();
        cache.root == *older && patiently(|| fs::metadata(folder)).is_some()
    });
    for own in iter::once(home).chain(older.as_deref()) {
        // A share can refuse this and still be writable for the user.
        if let Err(error) = hand_over(own, user, group) {
            eprintln!(
                "warning: {} does not belong to user {user} and group \
                 {group}, and that cannot be changed: {error}",
                own.display()
            );
        }
    }
    let review = cache.review();
    let mut wanted = vec![
        cache.root,
        cache.images,
        cache.transcode,
        cache.thumbnails,
        review,
    ];
    wanted.extend(settings.get(&backup::FOLDER));
    wanted.retain(|folder| folder.is_absolute() && !folder.starts_with(home));

    let media = settings.get(&folders::MEDIA);
    wanted.extend(to_choose(&mounts, media.as_deref()));
    // The user tries out afterwards what works. A share that never answers
    // must not keep the server from starting.
    patiently(move || {
        for folder in wanted {
            make(&folder, &mounts, |new| chown(new, Some(user), Some(group)))
                .ok();
        }
    });
}

/// The folders from outside that somebody may still choose in the console. By
/// then nobody in here is root any more, who could hand a new one over.
fn to_choose(mounts: &str, media: Option<&Path>) -> Vec<PathBuf> {
    let others = mapped_places(mounts).filter(|place| {
        let of_system = SYSTEM.iter().any(|system| place.starts_with(system));
        !of_system && media.is_none_or(|media| !place.starts_with(media))
    });
    others.collect()
}

/// Makes a folder that somebody chose, and gives away what is new.
///
/// Everything that was there before keeps its owner. It can be anybody's, even
/// in a folder that is called `images`.
fn make(
    folder: &Path,
    mounts: &str,
    mut give: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let (mut above, mut missing) = (folder, Vec::new());
    let mut place = loop {
        // A path that leads back up from a missing folder has no name.
        match (fs::canonicalize(above), above.file_name(), above.parent()) {
            (Ok(place), ..) => break place,
            (Err(error), Some(name), Some(parent))
                if error.kind() == io::ErrorKind::NotFound =>
            {
                missing.push(name);
                above = parent;
            }
            (Err(error), ..) => return Err(error),
        }
    };
    let from_outside = is_mapped(mounts, &place);
    if missing.is_empty() {
        // Docker makes the folder for a mapping by itself, as root.
        let is_new = fs::metadata(&place)?.uid() == geteuid().as_raw()
            && fs::read_dir(&place)?.next().is_none();
        if from_outside && is_new {
            give(&place)?;
        }
        return Ok(());
    }
    // Root's programs look for libraries in folders of the image. Nobody may
    // get one of those by choosing it.
    if !from_outside && place != Path::new("/") {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    for name in missing.into_iter().rev() {
        place.push(name);
        fs::create_dir(&place)?;
        if let Err(error) = give(&place) {
            // A share can refuse this and still let the user make one.
            fs::remove_dir(&place)?;
            return Err(error);
        }
    }
    Ok(())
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
    use std::os::unix::fs::symlink;

    /// What the user gets when somebody chooses a folder. Only `disk` comes
    /// from outside of the container.
    fn given(disk: &Path, folder: &Path) -> io::Result<Vec<PathBuf>> {
        let mounts = format!("9 8 8:1 / {} rw - ext4 sda rw", disk.display());
        let mut given = Vec::new();
        make(folder, &mounts, |new| {
            given.push(new.to_owned());
            Ok(())
        })?;
        Ok(given)
    }

    #[test]
    fn whatever_was_in_a_chosen_folder_keeps_its_owner() {
        let all = tempfile::tempdir().unwrap();
        let disk = fs::canonicalize(all.path()).unwrap();
        let images = disk.join("images");
        fs::create_dir(&images).unwrap();
        fs::write(images.join("anna.jpg"), "a picture").unwrap();

        let nothing: [PathBuf; 0] = [];
        assert_eq!(given(&disk, &disk).unwrap(), nothing);
        assert_eq!(given(&disk, &images).unwrap(), nothing);
        let (new, backups) = (disk.join("ferrex"), disk.join("ferrex/backups"));
        assert_eq!(given(&disk, &backups).unwrap(), [new, backups.clone()]);
        // This is how Docker leaves a folder that it makes for a mapping.
        assert_eq!(given(&disk, &backups).unwrap(), [backups]);
    }

    #[test]
    fn nobody_gets_a_folder_of_the_image() {
        let all = tempfile::tempdir().unwrap();
        let all = fs::canonicalize(all.path()).unwrap();
        let (disk, image) = (all.join("disk"), all.join("image"));
        fs::create_dir(&disk).unwrap();
        fs::create_dir(&image).unwrap();
        symlink(&image, disk.join("link")).unwrap();

        assert!(given(&disk, &image).unwrap().is_empty());
        assert!(given(&disk, &disk.join("link")).unwrap().is_empty());
        for way in ["../image/lib", "link/lib", "new/../../image/lib"] {
            given(&disk, &disk.join(way)).unwrap_err();
        }
        assert!(fs::read_dir(&image).unwrap().next().is_none());
    }

    #[test]
    fn a_mapped_folder_can_be_chosen_later() {
        let mounts = "\
            7 6 0:5 / /dev/shm rw - tmpfs shm rw\n\
            8 6 8:1 /films /media/films rw - ext4 /dev/sda1 rw\n\
            9 6 8:1 /new /backups rw - ext4 /dev/sda1 rw\n";
        let all = to_choose(mounts, Some(Path::new("/media")));
        assert_eq!(all, [Path::new("/backups")]);
    }

    #[test]
    fn a_folder_that_is_theirs_already_needs_no_rights() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("backups")).unwrap();
        symlink("/nowhere", folder.path().join("link")).unwrap();
        let about = fs::metadata(folder.path()).unwrap();
        hand_over(folder.path(), about.uid(), about.gid()).unwrap();
        // Nobody but root can give something away.
        if !geteuid().is_root() {
            let other = about.uid() + 1;
            hand_over(folder.path(), other, about.gid()).unwrap_err();
        }
    }
}
