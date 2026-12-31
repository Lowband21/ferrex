---
title: Back up and restore Ferrex
description: Save your database and server files, restore an archive, move to another machine or start over.
sidebar:
  order: 9
  label: Backups and restore
---

In the [console](/operator/console/), open **Backups → Back up now**. Wait for the new archive to appear, check its date and size, then download a private copy to another machine. Verify you can restore it before retiring the old server.

The archive includes the database and Ferrex's top-level settings and state files. It covers watch history, accounts, libraries, collections, channels, uploaded artwork and the keys Ferrex created. It includes a readable [remote access key](/operator/direct-remote-access/#backup-recovery-and-identity-changes) for this server, even in a custom location.

**Back up your media separately.** Downloadable artwork can be rebuilt.

For [Live TV](/operator/live-tv/), save local playlists and guide files separately. Copy the recording folder, including `.ferrex-dvr-v1`, with hidden files and hard links intact. Do this between recordings. Restore the disk at its original path with the matching database backup. Even programmes you added to a permanent library use this disk.

## Schedule and retention

| Trigger | Default retention |
| --- | --- |
| Daily at 04:00 server time, or on the next start if missed | 14 daily copies |
| Before an update that changes an existing database | 5 copies |
| Before restoring over an existing server | 5 copies |
| By hand, imported or before starting from nothing | Until you delete them |

The default folder is `backups` inside the [server folder](/operator/server-folder/). Use [backup settings](/operator/settings/#backups) to change the hour, retention or destination. Mount the destination if it is outside `/config` in a container.

Use another disk if possible. If a disk disappears, fills up or becomes read-only, **Overview** reports the problem. Ferrex retries failed scheduled backups an hour later. It never redirects backups to a different folder.

Check the latest archive before updating. A migration can proceed even if the pre-update backup failed.

## Restore

A restore replaces the current database, accounts and settings. **Deleted accounts, previous passwords, old authenticators, unused recovery codes, provider links, revoked [API keys](/operator/connections/#keys) and [shares](/operator/sources/#share-with-a-friends-server) that have ended can work again.** Whoever holds a backup can also reach the servers that your friends share with you. A recovery code used after the backup may be usable again. Review links and replace recovery codes after a restore. Allow space for two copies of the database. If the archive comes from a newer server, update Ferrex first. Check the [password key](#use-the-same-password-key) before moving a backup between servers.

1. Select the archive in **Backups**. For a downloaded archive, use **Bring one in** first.
2. Choose **Restore** and confirm. Ferrex restarts and performs the restore before serving requests.
3. Sign in and check the last restore result. Open [People → Changes](/operator/auth-security/#record-of-changes) to see which keys came back. Revoke any you no longer want and check the restored accounts.
4. Check your libraries and a known resume point. To undo the restore, select the pre-restore backup.

Ferrex stages the files before replacing the database. If power fails during the switch, start the server again to finish the restore.

Without the console, run these commands as the service user with the server's configuration. Substitute the exact name from the list.

```sh
ferrex-server backup list
ferrex-server backup restore ferrex-20261225-040000-schedule.tar
```

Restart the server to apply the request. `ferrex-server backup make` creates a backup immediately.

## If the database is lost

A server starting with a fresh database looks for the most recent usable backup in its backup folder. Automatic recovery keeps newer files already present in the server folder. An explicit restore uses the selected archive's files.

If the backup disk was missing during recovery, Ferrex may start with a new history. **Overview** identifies the missing backup. Reconnect the disk and restart the container so it sees the mount. In **Backups**, restore the named archive. Ferrex preserves the earlier backups while you decide.

Choose **Keep what is there now** only if you want to continue with the new history.

If the bundled database is damaged, first preserve the entire server folder and verify that you have an archive. Stop the container, move the `postgres` directory out of the host folder mounted at `/config`, then restart. Keep the old copy until you verify recovery. For an external database, provide a fresh database instead. [What survives without a database backup](/operator/server-folder/#what-a-new-database-gets-back).

If you use [Music or Anime](/operator/music-and-anime/), also check a repeated song in a saved playlist, listening history and an episode bookmark. Compare **Review** with the last scan. Restoring files alone cannot recover account activity. Keep the original backup until you have verified both the server and a signed-in player.

## Move to another machine

1. Make and download a fresh archive. Preserve [external secrets and the remote identity](#keep-them-safe). Stop the old server before bringing its replacement online.
2. On the new machine, copy the server folder without the running database files, or put the archive in the new server's `backups` folder. Match the file permissions and provide the same external secrets.
3. Start with an empty database. Check the restore result and sign in. Update [library folders](/operator/libraries/) if paths changed and check playback. If the new machine already has a configured server, use [Restore](#restore) instead.

### Use the same password key

Ferrex generated the password key unless you supplied `AUTH_PASSWORD_PEPPER`. The password key also protects authenticator secrets and recovery codes. Generated keys travel with a backup. Keep any external [OpenID Connect](/operator/auth-security/#openid-connect) client credentials with your deployment secrets. If you set the environment variable, provide the same value on the new server. Ferrex refuses a restore when the key would leave you unable to sign in.

NixOS normally sets `AUTH_PASSWORD_PEPPER` in `/var/lib/ferrex/secrets.env` or your `secretsFile`. When moving from a server that generated its own key, use `password_pepper` from its `keys.toml`, also stored as `home/keys.toml` in the archive. Keep the value private.

## Start from nothing

**Backups → Start from nothing** erases every account and library, watch history, collections, channels and device sessions. Playback and scans stop. The server keeps your media, settings, identity, connections and administrative record. [API keys](/operator/connections/#keys) created in the console stop working when their administrators are deleted. A [key configured by hand](/operator/connections/#a-key-of-your-own) can work again once you create a new administrator. Remove its table if access should end.

A reset also removes recording rules, upcoming timers and the list of saved recordings. The video stays on disk. Ferrex cannot recreate those entries by scanning the folder. The machine retains `live-tv.toml`. Remove its sources before giving someone else control of the server.

Ferrex makes a backup first and cancels the reset if that fails. After restart, create a new [first account](/operator/auth-security/#the-first-account). To reverse the reset, restore that backup. Existing archives still contain the old accounts and data.

## Keep them safe

Restrict access to backups. Each `tar` archive contains `about.json`, compressed database rows under `tables/` and server files under `home/`. These include password hashes, keys and [integration credentials](/operator/connections/). Save subdirectories, environment files and credentials supplied outside Ferrex separately.

- Save any external `AUTH_PASSWORD_PEPPER`, `AUTH_TOKEN_KEY` and other deployment secrets. On NixOS keep `/var/lib/ferrex/secrets.env` or your configured `secretsFile`.
- Check for `home/remote.json` in the archive before moving a server that uses direct access. Older archives and backups made when the key was unreadable can lack it. In that case, keep a separate private copy of the original key.
- Logins of [sources](/operator/sources/) are sealed in the database, and the key `origins.key` is never part of an archive. After a restore on another machine, copy that file from the old server folder or enter the logins again.
- If you change the backup folder, include that location in your off-machine copies.
