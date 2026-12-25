---
title: "Backups"
description: "What a Ferrex server backs up, when, and how to bring everything back on the same or another machine."
sidebar:
  order: 4
---

Ferrex backs up by itself. A backup holds the whole database and the files in the server's own folder: accounts, watch history, collections, channels, uploaded artwork, libraries with their titles, settings, and keys. It also holds the key for [direct remote access](/operator/direct-remote-access/#backup-recovery-and-identity-changes), even if you keep that somewhere else. It does not hold films or artwork that Ferrex can download again.

## When one is made

| Backup | When | How many stay |
| --- | --- | --- |
| Daily | At 4 in the morning, or as soon as the server runs again | 14 |
| Before an update | When a new version is about to change the database | 5 |
| Before a restore | So that a restore can be undone | 5 |
| Before starting from nothing | So that this can be undone | All, until you delete them |
| By hand | In the console under **Backups**, or with `ferrex-server backup make` | All, until you delete them |

[Settings](/operator/settings/#backups) change the hour, the number and the folder. By default that is `backups` in the server's own folder, which is on the same disk as the database on many machines. Choose a folder on another disk if you can. If a backup fails, the console says so and why, and the server tries again an hour later. It also says when the backups are gone: probably their disk is not connected, and new ones would go to the wrong place.

Ferrex makes no backup when it could fill the disk, because a full disk stops the database as well.

## Restore

Choose a backup in the console and press **Restore**. The server first backs up how it is now, starts again, and restores before anything else happens. Either everything is back afterwards or nothing has changed, and the page then says why. That also holds if the power fails in between, and the next start then tries again. Until the restore is complete, the database needs room for both.

Everything is as it was then, even what somebody changed since for a good reason: a deleted account is back, an old password works, and so does a [key](/operator/connections/#keys) that was revoked. The [record of changes](/operator/auth-security/#record-of-changes) names the keys that came back, so that you can revoke them again.

Without the console, for example when the server does not start:

```bash
ferrex-server backup list
ferrex-server backup restore ferrex-20261225-040000-schedule.tar
```

Then restart the server.

A backup from an older version goes through all updates since. One from a newer version cannot be restored: update the server first.

## If the database is lost

When Ferrex starts with a new, empty database and finds backups, it restores the latest one by itself. Settings, libraries and accounts also lie in files of their own, which are newer, so those files win.

The database of a container is in `/config/postgres`. If a broken disk damaged it, stop the container, rename that folder, and start the container again: Ferrex makes a new database and restores the backup.

If the backups cannot be reached at that moment, for example because their disk is not connected, the server starts with a new history. The Overview in the console then says what is missing and which backup to restore:

1. Connect the disk. Restart the container if you use one, because it does not see a disk that was connected later.
2. Restore the backup on the page **Backups**. The server first backs up how it is now.

Until then the server deletes no backup from before. If you would rather go on with the new history, press **Keep what is there now** on that page.

To begin with an empty server on purpose, [start from nothing](#start-from-nothing) instead of deleting the database.

## Start from nothing

This deletes every account and library, and everything that anybody did: what they watched, their collections, their channels and their devices. In the console it is under **Backups**. Your films and their folders stay as they are.

1. The server makes a backup. If that fails, it deletes nothing and says why.
2. Scans end, and so does everything that plays.
3. The database is emptied in one step, which either works or changes nothing. The [files with accounts and libraries](/operator/server-folder/) follow.
4. The server starts again and asks for its first administrator. That takes the new [setup code](/operator/auth-security/#the-first-account) from its log, or the setup token that you chose.

The settings stay, because they belong to the machine. So does the record of changes, which tells who did this. [Programs that bring films and series, and places for messages](/operator/connections/), stay connected, but keys for other programs stop working, because whoever made them is gone. Only a key that you [added to `connections.toml` yourself](/operator/connections/#a-key-of-your-own) works again once there is a new administrator, so remove it there if nobody should use it. The server also keeps its identity, so paired devices still find it, but everybody signs in anew.

To get everything back, restore the backup from step 1. If nobody should be able to do that, delete the backups as well. They still hold everything, and a server that loses its database restores the latest one by itself.

## Move to another machine

1. Copy the server's own folder to the new machine: `/config` for a container, `/var/lib/ferrex` on NixOS. Leave out `postgres` in it, which is the database of a container at work. Or download a single backup in the console and put it into the `backups` folder there.
2. Start Ferrex with an empty database. It restores the backup by itself.
3. If your media lies in another place there, change the folders of your libraries.

If the new server is running already, choose **Bring one in** on its Backups page instead, take the backup you downloaded, and then **Restore**. Everything that was on the new server is replaced.

The server keeps its identity, so paired devices find it again once they can reach it.

Passwords only work with the key they were set with. A server that made this key up by itself has it in its folder and in every backup, so there is nothing to do. A server that was started with an `AUTH_PASSWORD_PEPPER` uses that instead, and then the new one needs the same:

- Every NixOS server has one, in `/var/lib/ferrex/secrets.env` unless you use `secretsFile`. If you move there from a server without one, set it to the `password_pepper` in the old server's `keys.toml`, which every backup contains as `home/keys.toml`.
- A container only has one if you set it, for example in the `.env` file of an older version.

With another key nobody could sign in. Ferrex therefore refuses such a backup and says which value it needs.

## Keep them safe

A backup holds password hashes and keys, and a short `AUTH_PASSWORD_PEPPER` can be guessed from it. Only the server's own user can read the files. Copy them only to a place that is just as private.

Each one is an ordinary `tar` archive. `about.json` says what is in it, `tables/` has the rows of every table as compressed text, and `home/` has the server's files.
