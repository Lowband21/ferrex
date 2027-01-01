---
title: HTTP and WebSocket API
description: Find sign-in, catalog, playback, remote control and administration endpoints for a Ferrex client.
sidebar:
  order: 2
  label: API map
---

All HTTP paths below start at `/api/v1`. This is a guide to common operations. For a particular build, check the [server router](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/routes/v1.rs), [route constants](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/routes.rs) and [payload types](https://github.com/Lowband21/ferrex/tree/main/crates/ferrex-api-types/src/api/types) at the same revision.

## Start a session

1. `GET /setup/status` reports whether the server needs its first administrator. Complete setup through the [console](/operator/console/).
2. Use `POST /auth/device/login` for a native device session. Send the access token as `Authorization: Bearer <token>` on protected requests. See [device sign-in formats](/reference/mobile/device-auth-flatbuffers/) for PIN login and refresh.
3. Use `GET /native-capabilities` for client features and `GET /users/me/permissions` for the account's permissions. The server checks access on each request.

## Additional sign-in methods

For `POST /auth/login`, `POST /auth/browser/login` and `POST /auth/device/login`, HTTP 428 after a correct password means a second factor is needed. No session has been issued. Resubmit the credentials with `two_factor_code` set to the current six-digit string or a recovery code. For a FlatBuffers `/auth/login` request, send the code as `X-Ferrex-OTP`. Never put a code in a URL or retry a consuming request automatically.

A full session can inspect its own `GET /auth/security`. For cookie-authenticated writes, send `X-Ferrex-Console: 1`. PIN sessions and integration keys cannot manage sign-in methods. Treat enrollment and recovery responses as secrets. Avoid storing them in logs or browser storage.

| Request | Use |
| --- | --- |
| `POST /auth/security/enroll` | Get the setup secret, QR image, authenticator URI and a ten-minute ticket bound to the session. |
| `POST /auth/security` | Send `action`, `password` and, if enabled, `two_factor_code`. Actions are `enable` (also send the ticket and first code), `disable`, `replace_codes`, `link` and `unlink`. Check `signed_out` and display any new `recovery_codes` once. |
| `GET /auth/oidc` | Check for a configured provider. The response contains `provider: null` when unavailable. |
| `POST /auth/oidc/login` or `POST /auth/oidc/link` | With the console header, start browser sign-in or link a full session. Navigate to the returned URL in that browser. |
| `GET /auth/oidc/callback` | Reserved for the provider. A linking callback still requires confirmation on the original full session. |
| `GET /auth/oidc/player` | Open in a browser to obtain a [single-use player code](/reference/mobile/device-auth-flatbuffers/#additional-sign-in-methods). |

See [account security](/operator/auth-security/) for the provider settings, device trust and recovery procedure.

## Browse and organize

| Request | Use |
| --- | --- |
| `GET /libraries` | List libraries visible to the account |
| `POST /search` | Search for titles or people |
| `POST /media/query` | Browse media with filters |
| `GET /watch/continue` | Find items to resume |
| `GET /media/{id}/trailers` | List the trailers of a movie or series. Each `id` plays like any other file |
| `GET /media/{id}/from` | Name the [source](/operator/sources/) that plays a title, unless this server does |
| `POST /discovery/connections` | [Trace credits or compare titles](#explore-connections) in the viewer's libraries |
| `POST /discovery/interests` | Follow or unfollow a topic for the signed-in account |
| `GET /discovery/pipeline-capabilities` | Check whether [draft generation](/developer/semantic-discovery/) is available |

The [collections contract](https://github.com/Lowband21/ferrex/blob/main/docs/collections-api.md) covers edits, previews and interrupted saves. The [channels contract](https://github.com/Lowband21/ferrex/blob/main/docs/channels-api.md) covers lineups, ordering and playback state.

### Explore connections

For a walkthrough in the player, see [Explore connections](/start/connections/). For request examples, ranking and access checks, see the [media connections API](/developer/connections/).

Send a [`ConnectionRequest`](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/types/connections.rs) with a work, person or collection as `source`. The server can find shared credits, trace paths between people, suggest a film between two choices or explain patterns in a collection. It uses the local catalog and the viewer's library access. These requests work without a model provider.

Use the returned actions for navigation. Browsing leaves the account unchanged. To follow or unfollow a topic, send the group's `interest` object to `POST /discovery/interests` only after the viewer chooses that action. Keep its `expected` value so the server can reject a stale request. PIN sessions can explore. Saving an interest requires a full session.

For external programs and webhooks, see [administrative connections](/reference/connections/).

## Play and control

- `POST /stream/{id}/playback` requests a playback plan for a file and device. Use the returned plan and the [client contract](https://github.com/Lowband21/ferrex/blob/main/docs/client-contracts.md) for stream credentials, renewal and access checks.
- If a title has several [sources](/developer/sources/), the plan lists them in `sources`. Send `pick` with the file that the viewer chooses. Send `together: true` where others watch along or a channel sets the time, so that everybody gets the same cut. If the plan has `starts_at`, begin there, because the file is another cut than before.
- `POST /watch/viewings` starts a viewing. See [watch routes](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/routes.rs) for observations and progress.
- `POST /story/preview` requests a replay from the parts a viewer has played since opting in. See the [Story protocol](/developer/story/) for interval reporting, authenticated range reads and portable edits.
- `DELETE /stream/{id}/playback/{playback}` releases the playback session.
- Upgrade `GET /remote` to a WebSocket for [screen control](/start/devices/) and [watch parties](/start/watch-parties/). This requires a device session. See [remote protocol types](https://github.com/Lowband21/ferrex/tree/main/crates/ferrex-remote-core/src).

## Administration

Use a full session with the required permissions. The [console](/operator/console/) uses [shared console types](https://github.com/Lowband21/ferrex/tree/main/crates/ferrex-console/src) and [settings messages](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-settings/src/wire.rs).

| Request | Use |
| --- | --- |
| `GET /admin/health` | Server health checks |
| `GET /admin/people` | Accounts and devices |
| `GET /admin/users/{id}/content-access` | An account's library access |
| `GET /admin/libraries` | Library configuration |
| `GET /admin/origins` | Providers and friends' servers that [titles come from](/operator/sources/) |
| `GET /admin/shares` | What friends' servers may use |
| `GET /admin/playback` | Playback activity |
| `GET /admin/settings` | [Settings](/operator/settings/) and their sources |
| `POST /admin/settings/check` | Check proposed changes |
| `GET /admin/backups` | Available backups |
| `GET /admin/changes` | Administrative changes, newest first |

For example, `GET /api/v1/admin/changes?action=library.&limit=20` requests recent library changes. Filter by `person`, `target_kind`, `target_id`, `since` or `until`. Send the previous page's `next_cursor` as `cursor` to continue. See [change history types](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/types/server_changes.rs).

## Connections

Use an administrator's full session at `/api/v1/admin/connections` to manage keys, alerts and media importers. A program reporting files sends updates to its own `/api/v1/connections/{id}/events` URL.

[Set up a connection](/operator/connections/) or see [requests, webhook payloads and file formats](/reference/connections/).
