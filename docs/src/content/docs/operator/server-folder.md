---
title: "If the database is lost"
description: "What Ferrex keeps in the server's own folder, what a new database gets back from it and what it does not, and what belongs in a backup."
sidebar:
  order: 3
---

Ferrex works with a PostgreSQL database. It also keeps the server's identity, the libraries, the accounts and the titles that you chose for files in a folder of its own. If the database is lost, start the server with an empty one: it puts these back by itself. Paired devices still find the server, and everybody signs in with the password they had.

## The server's folder

| Installation | Folder |
| --- | --- |
| NixOS | `/var/lib/ferrex` |
| Another systemd service | The one that `StateDirectory=` names |
| Container | `/config`. Mount a folder there that the server's account may write |
| Anything else | The one that `FERREX_CONFIG_DIR` names |

Every server needs a folder of its own, and must be able to write there. If it cannot, the log and the Overview in the console say that accounts and libraries are not kept outside the database, and why. The server goes on and tries again every half minute.

| File | What is in it |
| --- | --- |
| `server.json` | The identity by which paired devices know the server |
| `libraries.json` | Libraries with their folders, their scan settings and whom a private one is shared with |
| `people.json` | Accounts with their preferences, roles, permissions and the libraries they may see. Passwords and PINs are hashes |
| `matches.json` | Titles that somebody chose or confirmed for files, and files that somebody ignored |
| `keys.toml` | What the server made up when it first started, so that nobody can guess passwords from a stolen database. Passwords and PINs only work with it |
| `remote.json` | The key for [direct remote access](/operator/direct-remote-access/), once that is turned on. If it has another place, as on NixOS, a restore still puts it here |
| `ferrex.toml` | [Settings](/operator/settings/) that somebody changed |
| `secrets.toml` | Settings that are secret, such as the key for The Movie Database |
| `connections.toml` | [Other programs](/operator/connections/), places that messages go to, and keys |

The first four follow the database: a change is in them about a second later. Do not edit them, since the server writes over what you change. The last three are yours to edit. Files that begin with a dot are only for the server itself. Only the account that the server runs as can read the files.

When accounts, libraries or decisions about titles are deleted, the file from before stays beside the new one, such as `people.previous.json`. If several are deleted within an hour, it is the file from before the first of them.

Ferrex does not use a file that ends in `.old`. A restore gives this ending to what another server left in the folder, and to keys that those from the backup replace.

## What a new database gets back

| What | How it comes back |
| --- | --- |
| The server's identity, libraries, accounts, passwords, PINs, roles and access to libraries | At once |
| Settings and [other programs](/operator/connections/) with their keys | They were never in the database. They lie in the same folder, in files that you may edit |
| Titles, artwork and everything else that Ferrex finds in your folders | After a scan. Libraries that are scanned automatically start by themselves. Titles that you chose count from the first scan on |
| Sign-ins | Everybody signs in again, on every device |
| Watch history, collections, channels and artwork that you added | Only from a backup of the database |

The log says `the database was empty, and everything is back`, with the number of accounts and libraries.

### If nothing comes back

The server also starts if it cannot use the files, and then looks like a new one. Do not set it up again. The files are as they were, and the log names the reason:

| The log says that a file | What to do |
| --- | --- |
| is missing | Put it back from the same backup as the others |
| is damaged | Replace it with the `.previous.json` beside it or with one from a backup |
| cannot be read | Give it to the account that the server runs as |
| has a version that this server does not know | Update Ferrex |
| belongs to another server | This database already has accounts or libraries of its own. To keep them, move the files out of the folder. To get back what is in the files, start with an empty database |

Then restart the server. Until this is settled, nothing new is written to the folder, and the Overview in the console says so.

Direct remote access stays off in the meantime, because its key belongs to the identity in `server.json`.

### After starting from nothing

[Starting from nothing](/operator/backups/#start-from-nothing) empties the files with libraries, accounts and decisions as well, so nothing of what was deleted comes back with the next start. The others stay. If it was a mistake, restore the backup that the server made before.

## Back up

- **The server's folder.** It holds password hashes, and passwords and keys of other programs, so protect the backup like a password.
- **`AUTH_PASSWORD_PEPPER`, if you chose one.** It takes the place of the one in `keys.toml`. Passwords and PINs only work with the value they were set with. With another one all accounts are there, but nobody can sign in until the old value is back. On NixOS it is in `/var/lib/ferrex/secrets.env` unless you use `secretsFile`.
- **The key for [direct remote access](/operator/direct-remote-access/#backup-recovery-and-identity-changes)**, if `FERREX_DIRECT_KEY_FILE` names a place outside this folder. The server's [own backups](/operator/backups/) have it in any case.
- **The database**, for watch history, collections and channels.

To move Ferrex to another machine, copy the folder, set the same `AUTH_PASSWORD_PEPPER` if you chose one, and start the server there with an empty database.
