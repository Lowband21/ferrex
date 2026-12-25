---
title: "Other programs"
description: "Keys for programs that use a Ferrex server, and messages to a phone, a Discord channel, an email address or a webhook when something happens on it."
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

## Notifications

Ferrex can tell you what happens while nobody looks at the console. Add a place under **Connections** and choose what it hears of:

| Choice | When a message comes |
| --- | --- |
| Something needs somebody | A folder is gone, a disk is full, a key is refused, a backup failed. The same trouble is told once |
| It is well again | What was told before is over |
| A backup failed | Only that, for whoever does not want the rest |
| Sign-in on a new device | Somebody signs in on a device, or in a browser, that the server does not know |
| New titles | New films and episodes, as one message when a scan is done. Private libraries are left out |

**Try** sends a message and says why if it does not arrive. Later on, a message that cannot be delivered is tried again for a day, and the console says that somebody should look at it. Ferrex follows no redirects, so enter the address that the program really has.

### ntfy

Choose a topic, subscribe to it in the ntfy app, and enter its address, such as `https://ntfy.sh/a-topic-that-nobody-guesses`. Whoever knows a topic on a public server can read it. For a topic that asks for a sign-in, enter a name and a password, or only an access token as the password.

### Discord

In the settings of a channel, open **Integrations**, then **Webhooks**, make a new one and copy its address.

### Email

Enter your provider's mail server with its port, such as `mail.example.org:587` or `mail.example.org:465`. Ferrex only sends over an encrypted connection. Many providers want a password that you make for one app instead of your own.

### Webhook

Ferrex sends a `POST` with JSON to the address. A password without a name goes along as `Authorization: Bearer`, with a name as `Basic`. Every answer from 200 to 299 counts as received.

```json
{
  "event": "needs",
  "title": "A folder of Films does not answer",
  "text": "/media/films cannot be scanned. Its titles stay in the library for now, but they do not play.",
  "urgent": false,
  "at": "2026-12-25T18:42:00Z",
  "about": "folder:0193fbd2-6a1c-7e40-9b1d-52f6c0a7e318:0"
}
```

`event` is `needs`, `well`, `backup`, `device`, `titles` or `test`. `about` stays the same for a trouble and its end, and is `null` otherwise.

### Certificates of your own

Ferrex trusts the usual certificate authorities and those that its machine knows. If your home has one of its own, add it there. In a container, `SSL_CERT_FILE` names a file with it.

## The file

Keys and places for messages lie in `connections.toml` in the server's own folder, not in the database, so they still work after the database was lost. Only the server's own user can read the file, because it also has passwords in it. You can edit it: Ferrex notices within seconds. Remove a table to revoke its key.

```toml
[keys.homepage-k3f9]
name = "Homepage"
may = "look" # or "scan", or "everything"
hash = "sha256:0f1e…"

[notify.phone-7abc]
name = "Phone"
by = "ntfy" # or "discord", "email", "webhook"
address = "https://ntfy.sh/a-topic-that-nobody-guesses"
wants = ["needs", "well", "device"] # also "backup" and "titles"
```

Notifications can also have `user` and `password`, and emails `from` and `to`. To add a key of your own, write its hash there: `printf %s "$KEY" | sha256sum`. Use a long random one. If an entry has a mistake, the console says which line, and the server goes on with what it had.
