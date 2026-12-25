---
title: "Authentication security model"
description: "Password sessions, device-bound PIN sessions, remember-device trust, lockout, revocation, and recovery behavior for Ferrex clients."
sidebar:
  order: 3
---

> **Drift-prevention:** This Starlight page is the canonical docs-site version. The legacy `docs/*.md` path now points here instead of carrying a second copy.

Ferrex uses password-authenticated full sessions for account and admin work, and device-bound PIN sessions for playback convenience. The server never stores raw device PINs; proof-based device PIN setup/change routes and the device PIN login route accept only client-derived proof material. The current desktop player PIN-login compatibility path still submits the entered secret through the username/password login flow, so the no-raw-PIN guarantee applies to the proof-based device PIN routes rather than that legacy login path.

## The first account

A new server has no accounts. Creating the first one needs a code, so being on the same network is not enough.

- The server makes up a setup code at every start until an account exists, and writes it to its log. Read it with `docker compose logs ferrex`, the log view of your NAS, or `journalctl -u ferrex-server`.
- If you set `FERREX_SETUP_TOKEN`, that token is asked for instead and no code is made up.
- When the last account is gone, for example after [starting from nothing](/operator/backups/#start-from-nothing), a code is asked for again.

## Password login and full scope

- Username/password login creates a full-scope session plus a refresh token.
- Admin-only routes require full scope. Playback/PIN sessions are rejected by admin middleware even when the user has an admin role.
- The default security setting `device_trust_policy.admin_pin_unlock_enabled` is `false`. Attempts to enable it through the settings API are rejected; if this ever changes it must be an explicit persisted setting and UI label.

## Who may administer

- The admin role may do everything. Only somebody who has it can give it to others or take it away, and nobody else can change an administrator, sign them out or remove their devices.
- Other accounts can be given single permissions, and every administrative route asks for its own. Accounts need the `users:*` permissions, libraries and scans need `libraries:*`, and server settings need `server:read_settings` or `server:update_settings`. Jobs, tests and new backups need `server:manage_tasks`, which also shows them. The log and the record of changes need `server:read_logs`.
- Only the admin role may download, upload, delete or restore a backup, because it holds everything. The same goes for [other programs](/operator/connections/), whose keys and passwords the server keeps.
- `media:stream` decides who may play. Without it, an account can look through its libraries, but not open a film or video. The user and guest roles have it, and an account without any role does not.
- Somebody who manages accounts can only pass on permissions that they have themselves. An account that they add without `users:manage_roles` sees no more libraries than they do.
- Restricted library access does not get in the way of administration. Names, folders and files of libraries that the account may not see are left out.

## Record of changes

- The server records every administrative change: who made it, from which address and device, and the values before and after. Passwords and other secrets are left out. If somebody edits the settings or the connections in their files, the record says what is different, but not who it was.
- Ferrex never alters or removes a record, not even when everything is reset, a backup is restored or the account behind it is deleted.
- Read it at `GET /api/v1/admin/changes`, the newest first. `person`, `action`, `target_kind`, `target_id`, `since` and `until` narrow it down; `action=library.` finds everything that was done to libraries.

## Remember device, auto-login, and trust duration

- `remember_device` is a per-device choice. If a device-login request omits it, the persisted `device_trust_policy.remember_device_default` supplies the default.
- Remembered devices must register a device public key. Proof-route PIN login then requires both the client-derived PIN proof and a fresh device-possession signature.
- Device trust uses the `auth_device_sessions.trusted_until` timestamp. Password device login, PIN login, and refresh extend `trusted_until` by `device_trust_policy.trust_duration_days`; device listing and trust-status endpoints report that timestamp.
- Legacy device rows without `trusted_until` fall back to the same configured last-activity window for eligibility.
- Auto-login is local client state plus the user preference; disabling/revoking clears the local/device trust path and requires re-authentication.

## PIN policy and proof-route design

- Official clients enforce the persisted PIN policy before accepting PIN setup or PIN-login input: numeric PINs, length 4-8 by default, no simple sequential values, and no runs longer than two identical digits by default.
- The proof-based device routes (`/auth/device/pin/set`, `/auth/device/pin/change`, and `/auth/device/pin`) use client-derived PIN proof material plus a fresh device-possession challenge. On those routes the server cannot re-check raw PIN length or patterns after derivation, so server-side enforcement is limited to non-empty proof material, registered device ownership, `trusted_until`, max-attempt lockout, and the limits on guessing below.
- The desktop player still has a legacy PIN-login compatibility path that uses username/password login with the entered secret. Until it is migrated to `/auth/device/pin`, do not describe that path as no-raw-PIN.
- Security settings and device-auth responses return `pin_policy` and `device_trust_policy` so clients can display labels and validate raw input consistently.

## Profile listing privacy

- Public/unauthenticated profile discovery should not reveal the full user directory. Known-device profile listing uses the presented device fingerprint and returns lightweight user cards only for a recognized device.
- Official clients cache lightweight user summaries for offline recovery hints, but clear those caches when setup status indicates a different/fresh server or an authorization error.

## Limits on guessing

Every network address may only fail a few times to sign in before it has to wait: ten wrong passwords or twenty wrong PINs within five minutes, and then one more try as each of them grows five minutes old. Signing in successfully never counts. The limits need no setup and no other service, and they start anew with the server.

Behind a reverse proxy every visitor would seem to come from the proxy. Set `TRUST_PROXY_HEADERS=true` there, and only there: Ferrex then uses the last address in `X-Forwarded-For`, which is the one the proxy itself added. It believes `X-Forwarded-Proto` as well, so the proxy may only say `https` there if the browser came over HTTPS. Otherwise the browser throws the sign-in to the console away.

## Lockout, revoke, and recovery

- PIN failures increment the device session counter. At `device_trust_policy.pin_max_attempts` failures, the device is locked until `pin_lockout_minutes` elapses.
- Revoking a device clears trust, disables auto-login for that device, and revokes sessions/refresh tokens bound to the device.
- Password changes revoke existing sessions and device trust. Recovery from forgotten PIN or revoked/expired trust is full password login followed by setting a new PIN on the registered device.
- If local client auth state becomes stale or unrecoverable, clearing cached auth/device state is safe: server-side password login remains the recovery path.
