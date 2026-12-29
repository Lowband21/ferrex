---
title: Connections API and configuration
description: Use a Ferrex API key, connect an importer, receive notifications and edit connections.toml.
sidebar:
  order: 3
  label: Connections API
---

## Manage connections

Start with [keys, notifications and incoming media](/operator/connections/). These paths are relative to `/api/v1/admin/connections`. Use an administrator's password session and JSON request bodies. The [request and response types](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-console/src/connections.rs) define all fields.

| Request | Effect |
| --- | --- |
| `GET` on the base path | Read keys, notification targets and connected programs without revealing their secrets |
| `POST /keys`, `DELETE /keys/{id}` | Create a named API key or revoke it |
| `POST /notify/try` | Send a test with `{"id":null,"target":{…}}` before saving. Pass the existing ID to reuse stored credentials. |
| `POST /notify`, `PUT /notify/{id}`, `DELETE /notify/{id}` | Add, update or remove a destination |
| `POST /programs/look` | Preview a connection with `{"id":null,"program":{…}}`. Check the detected URL and folder mapping. |
| `POST /programs`, `PUT /programs/{id}`, `DELETE /programs/{id}` | Connect, change or disconnect a program. On removal, check `data.left` for any manual cleanup. |
| `POST /programs/{id}/try` | Check an existing connection and try to repair it |

## Give a program its own key

Post `{"name":"Home dashboard","may":"look"}` to `/api/v1/admin/connections/keys`. Save `data.key` securely when returned and use it as `X-Api-Key` on `GET /api/v1/admin/health`. Keep `data.id` for revocation.

The `may` field accepts `look`, `scan` or `everything` for the administrative API. With the [Music bridge](/operator/music-and-anime/#connect-music-assistant) enabled, `music:LIBRARY_UUID` issues a read-only key for the OpenSubsonic routes of that one library. These keys cannot call the administrative API. An API key is separate from a device session. Even `everything` gives read-only access to accounts, roles, rights, library permissions, devices and sign-in rules. A key cannot issue or revoke keys, upload or restore backups or reset the server. See the [route access rules](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/handlers/users/auth/key.rs) for exact methods and paths.

### Check access

Use HTTPS and send the key as a header. Replace the example host and supply `FERREX_KEY` from a secret store.

```bash
curl -fS -H "X-Api-Key: $FERREX_KEY" https://media.example.org/api/v1/admin/health
```

If a program only supports HTTP Basic, use a key beginning with `ferrex_` as its password with any username. An `apikey` query parameter also works, but proxies can log the URL. If a key leaks, revoke it under [Connections → Keys](/operator/connections/#keys).

| Request | Result | Minimum access |
| --- | --- | --- |
| `GET /api/v1/admin/health` | Version and health problems | `look` |
| `GET /api/v1/admin/playback` | Active playback and delivery | `look` |
| `GET /api/v1/admin/machine` | CPU, memory, storage and network activity | `look` |
| `GET /api/v1/admin/jobs` | Background work and failures | `look` |
| `GET /api/v1/admin/backups` | Backup list and next scheduled run | `look` |
| `GET /api/v1/libraries` | Library IDs | `look` |
| `GET /api/v1/scan/active` | Active scans | `look` |
| `POST /api/v1/libraries/{id}/scans:start` with `{}` | Start a scan | `scan` |

Send the scan request as JSON. Set `ID` to the library ID and use a key with at least `scan` access.

```bash
curl -H "X-Api-Key: $FERREX_KEY" -H "Content-Type: application/json" \
  -d '{}' "https://media.example.org/api/v1/libraries/$ID/scans:start"
```

Check the HTTP status. Most responses carry `data` on success and `error.message` on failure. A refused scan can return the reason directly in `error`.

## Send a notification

For each target, set `by` to `ntfy`, `discord`, `email` or `webhook`. Choose events in `wants` from `needs`, `well`, `backup`, `device` and `titles`. Inspect `targets` in the connections response for `problem`, `waiting` and `arrived_at`.

A webhook receives a JSON POST. A password alone sends a bearer token. A username with a password uses Basic authentication. Return a 2xx response to acknowledge delivery. The `about` value pairs a problem with its recovery. Other events, including `test`, can have `null` there. The `link` field points to the relevant console page. It is `null` for `titles` or when [the web address](/operator/configuration/#network-and-https) is unset.

```json
{
  "event": "needs",
  "title": "A folder of Films does not answer",
  "text": "/media/films cannot be scanned.",
  "urgent": false,
  "at": "2026-12-25T18:42:00Z",
  "about": "folder:0193fbd2-6a1c-7e40-9b1d-52f6c0a7e318:0",
  "link": "https://films.example.org/#libraries"
}
```

## Receive file changes

For a [manual connection](/operator/connections/#by-hand), send `{"name":"Media importer","reach":"https://media.example.org"}` with your server's address to `POST /api/v1/admin/connections/programs`. Copy the one-time `data.enter` URL to the sender. It includes a key specific to `POST /api/v1/connections/{id}/events`. To replace it, update the program with `renew: true` and install the new address. The previous URL stops working.

Send a full path in JSON, form data, lines of text or the `path` query parameter. The request limit is 16 MiB. For example, set `FERREX_CALLBACK` to the complete URL and send a form.

```bash
curl -fS --data-urlencode "path=/media/films/Heat (1995)" "$FERREX_CALLBACK"
```

In JSON, keep the event, path and [title ID](/operator/libraries/#how-ferrex-chooses-a-title) together for each title. In a batch, put each title in its own object. A shared ID that could refer to several titles applies to none of them.

```json
{
  "event": "finished",
  "file": "/media/films/Heat (1995)/Heat.mkv",
  "movie": { "title": "Heat", "tmdb": 949 }
}
```

- A `204` response acknowledges receipt. Check **Last news** and the library for the outcome. Tests and download starts leave the catalog alone. If an importer reports both a deletion and a replacement for one file, Ferrex checks for the replacement.
- Ferrex checks files inside library folders. A slow share gets up to a minute for a new file to appear. Explicit deletions can remove missing titles immediately. Other missing files follow [the retention setting](/operator/settings/#scanningmissingkeep).
- For different mount paths, Ferrex can remember a unique matching path suffix. If two paths fit, Ferrex checks both without assigning an ID or saving a mapping. Manual folder mappings take precedence.
- Use `tmdb`, `tvdb` or `imdb` for title IDs. Forms like `tmdbId` and `tmdb_id` also work. Episode, season and collection IDs are ignored. Include series IDs with the series folder.

## Edit the file

Protect `connections.toml` in the [server folder](/operator/server-folder/) as a secret. Ferrex reloads it when it changes. An invalid entry keeps its previous working value. Check the console for a line number and [People → Changes](/operator/auth-security/#record-of-changes) for accepted edits. Direct edits record what changed without identifying the editor or exposing secrets.

```toml
[notify.backups]
name = "Backup alerts"
by = "webhook"
address = "https://alerts.example.org/ferrex"
wants = ["backup"]

[programs.films]
name = "Film importer"
address = "http://film-finder:8080"
key = "replace-with-the-importers-api-key"
folders = { "/movies" = "/media/films" }
```

Use your own addresses and credentials.

- **Messages** can include `user` and `password`. Email also requires `from` and a recipient list such as `to = ["alerts@example.org"]`.
- **Automatic programs** require `name`, `address` and `key`. Ferrex can fill in `reach` (the callback host), `folders` and the callback key's `hash`. An empty destination like `"/movies-4k" = ""` excludes a folder.
- **Manual programs** use `name` and `hash` under `[programs.ID]`. Send updates to `/api/v1/connections/ID/events?apikey=KEY` on your server. Keep the entire URL private.
- **API keys** use `name`, `may` and `hash` under `[keys.ID]`. Keys created in the console also have `made_at` and `made_by`.

Remove a whole table to revoke a key, end notifications or disconnect a program. If Ferrex was offline, it tries to disconnect on startup. If it cannot reach the program, remove the webhook there too. See [configuration errors](/operator/connections/#if-an-entry-has-a-mistake).

### Provision a key

Prefer the [console](/operator/connections/#keys) for individual keys. To configure both ends from a script, generate a unique value for each program. The following command prints its hash. Put the original `KEY` in the program's secret store.

```bash
KEY="ferrex_$(openssl rand -hex 20)"
printf %s "$KEY" | sha256sum
```

In `connections.toml`, replace the placeholder after `sha256:` with the 64 hexadecimal digits. A key without `made_by` uses the first administrator, even after [a reset](/operator/backups/#start-from-nothing).

```toml
[keys.dashboard]
name = "Home dashboard"
may = "look"
hash = "sha256:replace-with-the-digest"
```
