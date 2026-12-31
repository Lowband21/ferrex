---
title: "Recover from the server folder"
description: Locate the server’s files, recover accounts and libraries after database loss and troubleshoot a failed import.
sidebar:
  order: 10
---

If the database is missing, Ferrex first tries to [restore a backup](/operator/backups/#if-the-database-is-lost). Even without an archive, it can recover the server identity, accounts, library definitions and matching decisions from its own files.

## The server's folder

| Installation | Folder |
| --- | --- |
| NixOS | `/var/lib/ferrex` |
| Another systemd service | First folder in `STATE_DIRECTORY` from the unit's `StateDirectory=` |
| Container | `/config`. Mount a folder there that the server's account may write |
| Anything else | `$XDG_CONFIG_HOME/ferrex-server` or `~/.config/ferrex-server` by default |

`FERREX_CONFIG_DIR` overrides these locations. Each server needs its own writable folder. If the console warns that changes are only in the database, check the folder permissions and available space.

| File | What is in it |
| --- | --- |
| `server.json` | Server identity used by paired devices |
| `libraries.json` | Folders, scan settings, anime matching and access to private libraries |
| `people.json` | Accounts, preferences, roles, permissions, library access and linked identities. Ferrex encrypts authenticator secrets and stores hashes of passwords, PINs and recovery codes |
| `matches.json` | Manually chosen or confirmed matches, local approvals, Music and Anime corrections, ignored files and files kept as trailers |
| `ferrex.toml` and `secrets.toml` | Settings and secret values saved in the console |
| `connections.toml` | [API key hashes, notification credentials and connected programs](/operator/connections/) |
| `live-tv.toml` | [Broadcast sources](/operator/live-tv/), access, guide matches and recording storage. Playlist and guide URLs may contain credentials. |
| `keys.toml` | Generated authentication secrets. Keep these with your accounts |
| `origins.key` | Opens the logins of [sources](/operator/sources/), which lie sealed in the database. No backup has it |
| `remote.json` | The key for [direct remote access](/operator/direct-remote-access/), once enabled. A restore puts it here even for a custom key path |

Keep the folder private. Ferrex rewrites `server.json`, `libraries.json`, `people.json` and `matches.json` from the database. Use the console to change them. You can edit `ferrex.toml`, `secrets.toml` and [`connections.toml`](/reference/connections/#edit-the-file) directly. Leave hidden files to the server.

A [restore](/operator/backups/#restore) can set aside files from another server or replaced keys with a `.old` suffix. Ferrex ignores those files. Keep them private too.

After deleting accounts, libraries or matching decisions, look for a previous copy such as `people.previous.json`. For several deletions within an hour, Ferrex keeps the copy from before the first deletion.

## What a new database gets back

When Ferrex has no archive to restore, it reads the files above.

| Data | Recovery |
| --- | --- |
| The server's identity, libraries, accounts, passwords, PINs, roles and access to libraries | On startup |
| Titles and downloaded artwork | After a scan. Automatic libraries start scanning on their own. Ferrex reuses confirmed matches |
| Settings and [connections](/operator/connections/), including keys | Available from their files in the server folder |
| Sign-ins | Everybody signs in again, on every device |
| Watch and listening history, personal playlists, queues, viewing orders, collections, channels and artwork that you added | Only from a backup of the database |
| Recording schedules, Trash, saved episodes and links to permanent libraries | Restore the database and the matching recording disk. Keep any local playlist and guide files separately. |
| [Music and Anime](/operator/music-and-anime/#back-up-the-library) | Scan the original folders to recover local tags, sidecars and file playlists. A local approval or correction needs a matching source. Look in **Review** for changes |

Check the account and library counts in the startup log and verify that your old password still works.

### If nothing comes back

If Ferrex shows first-time setup even though you restored the folder, **stop before creating an account**. Check the startup log for the reason.

| File problem | What to do |
| --- | --- |
| Missing | Put it back from the same backup as the others |
| Damaged | Replace it with the `.previous.json` beside it or with one from a backup |
| Unreadable | Check ownership and read permissions for the service account |
| Unknown version | Update Ferrex |
| Different server identity | This database already has accounts or libraries of its own. To keep them, move the files out of the folder. To get back what is in the files, start with an empty database |

Restart the server after correcting the problem. Check **Overview** to confirm Ferrex can update the files again.

If the server identity does not match, direct remote access stays off. Its key belongs to the identity in `server.json`.

### After starting from nothing

[Starting from nothing](/operator/backups/#start-from-nothing) also clears the saved accounts, libraries and matching decisions. Ferrex keeps `server.json`. To undo a reset, restore the backup made just before it.

## Back up

Keep the server folder and a recent database archive together. Preserve any external `AUTH_PASSWORD_PEPPER`. If you use direct access, [check the archive for the key](/operator/backups/#keep-them-safe) and preserve it separately when copying files outside the server folder. Without the original pepper, restored accounts cannot use their old passwords, authenticators or recovery codes. Follow [Backups and restore](/operator/backups/#move-to-another-machine) when moving servers.
