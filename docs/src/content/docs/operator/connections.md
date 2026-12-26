---
title: "Other programs"
description: "Programs that bring films and series, keys for other programs that use a Ferrex server, and messages to a phone, a Discord channel, an email address or a webhook when something happens on it."
sidebar:
  order: 5
---

Everything here is on the page **Connections** of the [console](/operator/console/). Only administrators see it.

## Programs that bring films and series

If another program downloads films or series for you, records them or copies them from discs, connect it under **Programs**. What it brings is then in the library within seconds instead of with the next scan. It does not matter which program it is. It only has to say which file or folder is new. Many programs can do that with a webhook, which is a message that they send to an address of your choice when something happens. There are two ways to set that up.

### By Ferrex

Many programs that fetch films or series let others set them up. Enter the [address](#which-address) of the program and its API key, which is often in its settings under **General**. **Look** shows what is there before anything is saved, and Ferrex does the rest:

- It works out what the folders of the program are called here. In a container, the same folder often has another name. Ferrex looks where a few files lie, shows what it found, and you can correct it. If it does not find a folder or cannot tell two apart, enter the path that the folder has in its library, such as `/media/films`. It looks again when you add a library.
- It adds a webhook to the program, which is called Ferrex there and has a key that opens nothing else. The program then tells Ferrex about every file that it brings, replaces, renames or deletes, and Ferrex looks only at the folder of that title.
- It remembers which title lies in which folder. Somebody chose the title there, so Ferrex need not guess it from a name. What you decide under **Review** still comes first. If a number in a name, an NFO file or `.plexmatch` is of another title, or if you had chosen another film for an earlier file in the folder, Ferrex goes by the program, and **Review** asks you whether that is right.

Ferrex looks after the connection. If the program loses the webhook, it gets a new one. If the program does not answer for ten minutes, or does not accept the key any more, the console says so, and the regular scans go on without it. **Try** looks at once whether it works. **Disconnect** takes the webhook away again. If the program cannot be told, the console says what to delete there.

If Ferrex cannot set a program up, **Look** says so. Connect it by hand then.

### By hand

This works with every program that can send a webhook, and with your own scripts. Choose **By hand** and give the program a name. You get an address with a key in it that opens nothing else. Enter it in the settings of the program, often under **Webhook** or **Notifications**, and choose **POST** if it asks for a method. If it can send a test, do that: the details of the connection say when the last message came and what it was about. If none comes, the program does not find Ferrex [at that address](#which-address).

You see the address only once. If you lose it, **New address** makes another one, and the old one stops working.

A message has to name the new file or its folder with the whole path. If it does not, the details say so. Everything else about it is up to the program. JSON of any shape will do:

```json
{
  "event": "finished",
  "file": "/media/films/Heat (1995)/Heat.mkv",
  "movie": { "title": "Heat", "tmdb": 949 }
}
```

So will a form, lines of text with a path in each, or `path=` in the address. A script needs only this, with the address in `$FERREX`:

```bash
curl --data-urlencode "path=/media/films/Heat (1995)" "$FERREX"
```

Ferrex takes no message at its word. It looks at the disk, and only at the folders that belong to a library:

- **New files.** Ferrex looks at the folder of that title. If the file is not there yet, because a share is slow, it waits for it for up to a minute.
- **Other names for folders.** If the program calls a folder by another name, Ferrex looks for the end of the path in your libraries. If only one place fits, it remembers the name, and you see it in the details. If several fit, it looks at all of them and remembers nothing. If nothing fits, the details list the folder. Enter there what it is called here, or leave it out. What you enter counts more than what Ferrex found out.
- **The right title.** `tmdb`, `tvdb` or `imdb` beside the path say which title it is, also as `tmdbId` or `tmdb_id`. Numbers of episodes, seasons and collections are ignored, and so are those of a series that only stand beside one of its files. Ferrex cannot ask such a program for a list of its titles, so it only knows the numbers that came in messages.
- **Deleted files.** If a message says that a file was deleted and nothing took its place, the title goes at once. Everything else that is missing stays for the [usual time](/operator/settings/#scanningmissingkeep), in case it comes back.
- **Tests, and downloads that have only begun,** change nothing.

Ferrex cannot repair such a connection. After **Disconnect**, delete the address in the program as well.

### Folders that are in no library

If a folder of a program is in no library, the console offers to add one with it. **Leave it out** if it is meant to stay out of Ferrex.

### Which address

The address of a program is mostly the one at which you open it in your browser. Ferrex sometimes needs another one, because it looks for the program from its own machine or container:

- `localhost` is only that machine or container itself. Enter the address that other devices use, such as `http://192.168.1.5:8080`.
- A name that your browser knows may be unknown there. Enter the IP address instead or, between two containers in the same network, the name of the container, as in `http://film-finder:8080`.
- A proxy with a sign-in of its own lets only people through. Enter the address of the program behind it.

The program has to find Ferrex as well. Ferrex tries the address at which you opened the console, unless that is `localhost`, the one that its own machine or container has on the way to the program, and the **Web address** from the page **Network**. If none of them works, enter another one under **It finds Ferrex at**, such as `http://192.168.1.5:3000`, or `http://ferrex:3000` between two containers. If that is right and it still does not work, look for a firewall in between.

By hand, Ferrex cannot try any of them. It proposes one, and the address that you get begins with it. If no message comes, choose **New address** and enter another one there.

## Keys

A dashboard, a script or any other program uses Ferrex with a key instead of an account. Make one for each program under **Keys**, so that you can revoke one without touching the others. Programs that bring films and series get theirs when you connect them. Ferrex shows a key once and keeps only its hash.

| The key opens | What a program can do with it |
| --- | --- |
| Look | See whether the server is well, who is watching, what it works on and which libraries it has |
| Look and scan | The same, and have libraries scanned |
| Everything | What an administrator may do, except change accounts and how people sign in, make keys, restore a backup and erase the server. It can download backups, which have passwords and keys in them |

A key is not an account, so nobody can watch anything with it.

The program sends the key in the header `X-Api-Key`:

```bash
curl -H "X-Api-Key: $KEY" http://ferrex.local:3000/api/v1/admin/health
```

If it can only change the address, `?apikey=` works as well. Ferrex never writes the key to its log, but a proxy in front of it may. If it can only send a name and a password, use any name and the key as the password.

### What to ask

Each answer is JSON with what you asked for in `data`, or why it was refused in `error.message`. If a scan cannot be started, `error` itself says why.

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

To start a scan, the program also has to say that it sends JSON:

```bash
curl -H "X-Api-Key: $KEY" -H "Content-Type: application/json" -d '{}' \
  http://ferrex.local:3000/api/v1/libraries/$ID/scans:start
```

### Who stands behind a key

A key belongs to the administrator who made it. The program sees what they may see, and the key stops working when they are no administrator any more. The console says so, and which program needs a new one.

What a program changes is recorded under the name of its key. The console shows when each key was used last, from which address and by what.

Whoever tries many wrong keys has to wait before the next one. A program that goes on using a key you revoked does not lock out others on the same machine.

## Notifications

Ferrex can tell you what happens while nobody looks at the console. Add a place under **Messages** and choose what it hears of:

| Choice | When a message comes |
| --- | --- |
| Something needs somebody | A folder is gone, a disk is full, a key is refused, a backup failed. The same trouble is told once |
| It is well again | What was told before is over |
| A backup failed | Only that, for whoever does not want the rest |
| Sign-in on a new device | Somebody signs in on a device, or in a browser, that the server does not know |
| New titles | New films and episodes, as one message when a scan is done. Private libraries are left out |

**Send a test** says at once why if it does not work. Later on, a message that cannot be delivered is tried again for a day, and the console says that somebody should look at it. Ferrex follows no redirects, so enter the address that the place really has. In your own network, the same counts as for [the address of a program](#which-address).

A message also leads to the page of the console that it is about, once the server knows where browsers find it. Enter that on the page **Network** as **Web address**. Only new titles have no link, since the console says nothing about them.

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
  "about": "folder:0193fbd2-6a1c-7e40-9b1d-52f6c0a7e318:0",
  "link": "https://films.example.org/#libraries"
}
```

`event` is `needs`, `well`, `backup`, `device`, `titles` or `test`. `about` stays the same for a trouble and its end, and is `null` otherwise. `link` opens the console. It is `null` for `titles`, and as long as the server does not know its web address.

### Certificates of your own

Ferrex trusts the usual certificate authorities and those that its machine knows. If your home has one of its own, add it there. In a container, `SSL_CERT_FILE` names a file with it.

## The file

Keys, places for messages and connected programs lie in `connections.toml` in the [server's own folder](/operator/server-folder/), not in the database, so they still work after the database was lost. Only the server's own user can read the file, because it also has passwords in it. You can edit it: Ferrex notices within seconds, and records what is different. Remove a table to revoke the key, end the messages or disconnect the program that it is about. If the server is off at that moment, it does that when it starts. A program that it cannot reach then keeps the webhook until you delete it in its settings.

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

[programs.film-finder-5ij2] # by Ferrex
name = "Film finder"
address = "http://nas:8080"
key = "0123456789abcdef0123456789abcdef"
folders = { "/movies" = "/media/films" } # its name for it, and the one here

[programs.tv-recorder-k2fe] # by hand
name = "TV recorder"
hash = "sha256:52c7…"
```

Every field here has to be there, except `folders`. There are a few more:

- **Messages** can have `user` and `password`. An email needs `from`, and `to` with a list such as `["anna@example.org"]`.
- **Programs** can have `folders` and `reach`, which is where they find Ferrex. Ferrex works both out and writes them down, like the `hash` of the key that it gave to a program. An empty name leaves a folder out, as in `"/movies-4k" = ""`.
- **Keys** from the console have `made_at` and `made_by`. Whoever is in `made_by` [stands behind the key](#who-stands-behind-a-key).

### A key of your own

You can also make up a key yourself, for example if a script sets up both sides. Its `hash` is `sha256:` and the 64 digits that this prints:

```bash
KEY="ferrex_$(openssl rand -hex 20)"
printf %s "$KEY" | sha256sum
```

The administrator who was there first stands behind it. A program that sends it as a password needs one that begins with `ferrex_`.

The `hash` of a program that you connect by hand is made in the same way. The program then sends its messages to this address, with the name of its table from the file and the key:

```
http://ferrex.local:3000/api/v1/connections/tv-recorder-k2fe/events?apikey=ferrex_…
```

### If an entry has a mistake

The console says in which line it is, and the other entries go on. Until the mistake is corrected, the server goes on with the entry as it was before, also after a restart. So to be rid of an entry, remove all of it. What you wrote stays as it is, unless somebody changes the same entry in the console.

If the file as a whole cannot be read, everything goes on as before, even what you removed from it. Nothing in it can be changed in the console until it is corrected.

For that, the server keeps what it uses in `.connections-in-use.toml` beside the file. Do not edit that one, since the server writes over it.
