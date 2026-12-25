---
title: "Install Ferrex"
description: "One container for Unraid, TrueNAS, Synology or any machine with Docker, or a few lines for NixOS. What it needs, how to update it and what to back up."
sidebar:
  order: 1
  label: "Overview"
---

The server runs in one container and brings its own database. There is nothing else to install, no password to invent and no file to edit. It needs an x86-64 machine, two folders and one port:

| In the container | What it is for |
| --- | --- |
| `/config` | Everything that Ferrex keeps: accounts, history, settings, artwork and backups. Use a disk of the machine itself, best an SSD, and not a network share |
| `/media` | Your films and series. Ferrex only reads them |
| Port 3000 | Browsers and the apps |

If you later turn on [direct access from anywhere](/operator/direct-remote-access/), publish the UDP port 33111 as well.

Choose your system: [Unraid](/install/unraid/), [TrueNAS](/install/truenas/), [Synology](/install/synology/), [Docker Compose](/install/compose/) or [NixOS](/install/nixos/).

## The first account

Open `http://ADDRESS:3000` with the address of the machine. The first time, it takes a few minutes until this page appears, because the machine has to get the image, about 1 GB, and unpack it. Your guide says how to see that it is still working. Ferrex then asks for a setup code, which proves that the server is yours. It is in the container's log:

```text
This server has no accounts. Its setup code is 7KQM-X2HD-9TRB. Enter it in Ferrex to create the first one.
```

## What you can set

| Variable | Default | What it does |
| --- | --- | --- |
| `PUID`, `PGID` | `1000` | The user and the group that own the files in `/config`. They must be allowed to read your media |
| `UMASK` | `022` | What others may not do with new files |
| `TZ` | UTC | Your time zone, such as `Europe/Berlin`. The daily backup is made at 4 in the morning there |
| `DATABASE_URL` | empty | [A PostgreSQL of yours](#a-postgresql-of-yours) instead of the one inside |

Everything else is in the console. Every setting also has [a variable of its own](/operator/settings/), which the console then shows but cannot change.

If your films are in several places, map each one below `/media`, such as `/media/films` and `/media/series`.

Artwork and backups can go to another disk. Map a folder for them first, such as `/backups`, and choose it in the console. Ferrex writes there as the same user. It takes over an empty folder, but never changes the owner of what is already in one. So if you change `PUID` later, you have to do that yourself.

If the folder for artwork cannot be used when the server starts, for example because its disk is missing, Ferrex uses `/config/cache` until the next start. Backups go nowhere else in such a case. The console tells you about both.

## Update

Get the new image and start the container again. Your guide says where to press. When a new version changes the database, Ferrex makes a backup first.

## Back up

Back up the folder that you mapped to `/config`. Ferrex puts a backup of everything into `/config/backups` every day, so you can copy the folder while the server is running and lose a day at most.

You can leave out two folders in it: `cache` is made again from the internet, and `postgres` is the database at work, whose files are of no use when they are copied from a running server. If `postgres` is missing, Ferrex restores the latest backup by itself. [More about backups](/operator/backups/).

## A PostgreSQL of yours

Any PostgreSQL from version 15 on will do. It needs no extensions beyond those that belong to it. Alpine packages these as `postgresql-contrib`. Make a user that owns its database:

```sql
CREATE ROLE ferrex LOGIN PASSWORD 'choose-one';
CREATE DATABASE ferrex OWNER ferrex;
```

Then set `DATABASE_URL` to `postgresql://ferrex:choose-one@192.168.1.5:5432/ferrex`. The database inside the container stays off.

You can change over at any time and in both directions. Make a backup in the console first: Ferrex restores the latest one into an empty database when it starts. Before you go back to the database inside, delete its folder `postgres` in `/config`, which still has the contents of that time.
