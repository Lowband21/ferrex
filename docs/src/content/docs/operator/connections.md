---
title: "Other programs"
description: "Keys for programs that ask a Ferrex server something or have it do something, what each kind of key opens, and how to revoke one."
sidebar:
  order: 5
---

## Keys

A dashboard, a script or any other program uses Ferrex with a key instead of an account. Make one in the console under **Connections** for each program, so that you can revoke one without touching the others. Ferrex shows a key once and keeps only its hash.

| The key opens | What a program can do with it |
| --- | --- |
| Look | See whether the server is well, who is watching, what it works on and which libraries it has |
| Look and scan | The same, and have libraries scanned |
| Everything | What an administrator may do, except make keys, sign in on a device, restore a backup and erase the server |

The program sends the key in the header `X-Api-Key`:

```bash
curl -H "X-Api-Key: $KEY" http://ferrex.local:3000/api/v1/admin/health
```

If it can only change the address, `?apikey=` works as well. Ferrex never writes the key to its log, but a proxy in front of it may. If it can only send a name and a password, use any name and the key as the password.

### What to ask

Each answer is JSON with what you asked for in `data`, or why it was refused in `error.message`.

| Address | What it says | Key |
| --- | --- | --- |
| `GET /api/v1/admin/health` | The version, and everything that needs somebody | Look |
| `GET /api/v1/admin/playback` | Who is watching what, and how it is sent | Look |
| `GET /api/v1/admin/machine` | Processor, memory, disk and network over the last minutes | Look |
| `GET /api/v1/admin/jobs` | What works in the background, and what failed | Look |
| `GET /api/v1/admin/backups` | All backups, and when the next one is due | Look |
| `GET /api/v1/libraries` | All libraries with their ids | Look |
| `GET /api/v1/scan/active` | Scans that are going on | Look |
| `POST /api/v1/libraries/{id}/scans:start` with `{}` | Has a library scanned | Look and scan |

### Who stands behind a key

A key belongs to the administrator who made it. The program sees what they may see, and the key stops working when they are no administrator any more. The console says so, and which program needs a new one.

What a program changes is recorded under the name of its key. The console shows when each key was used last, from which address and by what.

Whoever tries many wrong keys has to wait before the next one. A program that goes on using a key you revoked does not lock out others on the same machine.

## The file

Keys lie in `connections.toml` in the server's own folder, not in the database, so they still work after the database was lost. Only the server's own user can read the file. You can edit it: Ferrex notices within seconds. Remove a table to revoke its key.

```toml
[keys.homepage-k3f9]
name = "Homepage"
may = "look" # or "scan", or "everything"
hash = "sha256:0f1e…"
```

To add a key of your own, write its hash there: `printf %s "$KEY" | sha256sum`. Use a long random one. If an entry has a mistake, the console says which line, and the server goes on with what it had.
