---
title: Install a Ferrex server
description: Choose Docker Compose, Unraid, TrueNAS, Synology or NixOS, then create your first administrator and add media.
sidebar:
  order: 1
  label: Choose an installation
---

Already have a server? [Connect a player](/start/).

## Choose your system

| System | Guide |
| --- | --- |
| Linux or Docker Desktop | [Docker Compose](/install/compose/) with one container, or [a separate database](/install/compose/#separate-database-container) |
| NAS | [Unraid](/install/unraid/), [TrueNAS](/install/truenas/) or [Synology](/install/synology/) |
| NixOS | [Ferrex service and local PostgreSQL](/install/nixos/) |

The x86-64 container includes the server, the browser console, FFmpeg and PostgreSQL. Reserve local disk space for `/config`, mount your films and series read-only at `/media` and make TCP port `3000` available to your trusted network. [Direct remote access](/operator/direct-remote-access/) is optional and uses a separate UDP port.

The host needs a few minutes to download the container image, about 700 MB, and unpack it to about 2 GB. Your installation guide explains where to check progress.

## The first account

Look for a message like this in the container log. Use the code from **your own server**.

```text
This server has no accounts. Its setup code is 7KQM-X2HD-9TRB. Enter it in Ferrex to create the first one.
```

1. Open `http://localhost:3000` on the host or `http://ADDRESS:3000` on another device, replacing `ADDRESS` with the server's LAN name or IP address.
2. Enter the **setup code** from the latest server log and create the first administrator. A restart generates a new code while there are no accounts. If you configured `FERREX_SETUP_TOKEN`, use that instead. [NixOS generates a token](/install/nixos/).
3. On **Overview**, follow **Titles and artwork** to add a TMDB API key for matching films and series. Then [add separate libraries](/operator/libraries/) and check the first scan.
4. [Connect a player](/start/) with your server address and account. Open a title, play a few seconds and check that you can resume it.

Keep the code private. If you expected an existing server and see the setup form, **stop before creating an account**. Check that you mounted the right [server folder](/operator/server-folder/) and connected to the right database.

## What you can set

| Container variable | Default | Use |
| --- | --- | --- |
| `PUID` and `PGID` | `1000` each | User and group that own `/config` and can read the media |
| `UMASK` | Inherited | Permission mask for new files |
| `TZ` | `Etc/UTC` in Compose | Daily backups run at 04:00 in this time zone |
| `DATABASE_URL` | Unset | Connect to [your own database](#external-postgresql) |

For artwork, conversions, cache or backups on another disk, mount the folder into the container **before starting it**. For example, mount `/srv/ferrex/backups:/backups` and choose `/backups` in the [console](/operator/console/). Ferrex takes ownership of empty folders on startup. After changing user IDs, check write access to existing files yourself.

If the artwork disk is missing on startup, Ferrex uses `/config/cache` until the next start. Backups wait for their configured folder. Check [Overview](/operator/console/#when-something-needs-you) before filling a smaller disk.

## Update

Check that you have a recent backup, then follow your installation guide to update. Ferrex attempts a backup before applying a database migration. Check **Overview** for problems afterward.

## Back up

Back up the folder that you mapped to `/config`. Check the latest [backup archive](/operator/backups/) and keep an off-machine copy. Back up your media separately.

When copying the [server folder](/operator/server-folder/) while Ferrex is running, skip `cache` (replaceable files) and `postgres` (the live database). Keep the archives in `backups`, including any held on a separate disk. When the database is empty, Ferrex restores the latest backup by itself.

<span id="a-postgresql-of-yours"></span>

## External PostgreSQL

Use PostgreSQL 15 or later with its standard extensions available. On distributions that split them out, install the matching contrib package. Create a role that owns the database. **Replace `choose-one` with a unique password** before running this example as a database administrator.

```sql
CREATE ROLE ferrex LOGIN PASSWORD 'choose-one';
CREATE DATABASE ferrex OWNER ferrex;
```

In the container settings, set `DATABASE_URL` to `postgresql://ferrex:choose-one@192.168.1.5:5432/ferrex`. Substitute your server address and URL-encoded password. The bundled database stays off when this variable is set.

Before switching databases, [make and download a backup](/operator/backups/) in the console. Stop Ferrex, point it at an **empty** database and keep the backup in the configured folder. To return to bundled PostgreSQL, unset `DATABASE_URL` and move the old `postgres` folder out of `/config` while stopped. Keep the old data until you verify the restored accounts, libraries and watch history.
