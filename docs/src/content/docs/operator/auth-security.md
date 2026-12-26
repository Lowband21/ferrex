---
title: Accounts, permissions and sign-in
description: Create an administrator, give people library and playback access, manage trusted devices and review administrative changes.
sidebar:
  order: 6
  label: Accounts and access
---

Give each viewer an account so they can keep separate progress, collections and channels. Create accounts under [People → Accounts](/operator/console/#people-and-their-rights). Keep server administration on a trusted network or use [HTTPS](/operator/configuration/#network-and-https).

## The first account

The first account is an administrator. On a new server, get the latest setup code from `docker compose logs ferrex` or the service log. Restarting before the first account exists replaces the generated code. A configured `FERREX_SETUP_TOKEN` takes its place. [NixOS](/install/nixos/) generates a token by default.

Finish [initial setup](/install/#the-first-account) locally. A direct connection link identifies a server and gives no account privileges.

## Password login and full scope

Use a password for administration, account changes and approving a TV. A PIN session is for viewing, even when the person is an administrator. If an action is unavailable, first sign in with a password, then check the role and any overrides.

## Who may administer

Administrators can manage the entire server. Only administrators can manage [connections](/operator/connections/) or other administrators, grant the administrator role, or download, import, delete or restore a backup. Other accounts can hold individual rights. You can only grant rights you hold. If you create an account without having `users:manage_roles`, it starts with access only to libraries you can see.

| Task | Relevant right |
| --- | --- |
| Play a title | Access to the library and **Play films and series** (`media:stream`) |
| Start or join a [watch party](/start/watch-parties/) | Streaming plus `sync:create` for hosting or `sync:join` for joining |
| [Share with selected people](/start/collections/#share-a-collection-or-channel) | `users:share_with` reveals names and usernames |
| Manage accounts or libraries | The corresponding `users:` or `libraries:` rights, such as `libraries:scan` |
| View or change server settings | `server:read_settings` or `server:update_settings` respectively |
| Run jobs, test hardware, make backups or stop a stream | `server:manage_tasks` |
| Read the log, reports and record of changes | `server:read_logs` |
| [Start from nothing](/operator/backups/#start-from-nothing) | `server:reset_database` |

For automated tools, [issue a separate API key](/operator/connections/#keys) with the minimum access needed.

Library restrictions still apply. Treat log access as sensitive because logs can include information from across the server.

## Record of changes

Open **People → Changes** to see who made an administrative change, when, from which device or address and which values changed. Secrets are omitted. For direct edits to server settings and connections files, the record shows what changed without identifying a person. Restoring a backup or resetting the server preserves the record. The [administration API](/reference/api/#administration) supports filtered reads.

## Remembered devices and PINs

Only remember a device you control. The default trust window is 30 days from last use. Change trust duration, password rules and PIN limits under **People → Sign-in rules**. The [settings reference](/operator/settings/#signing-in) lists the defaults.

A PIN is tied to the remembered device. Use your password to sign in again after losing the device's saved key or letting trust expire. See the [device sign-in protocol](/reference/mobile/device-auth-flatbuffers/) for implementation details.

## Limits on guessing

The server limits failed sign-ins from one network address over a rolling five minutes. Ten password failures or twenty PIN failures trigger a wait. The counts reset on server restart. Behind a proxy, the server sees the proxy's address unless you [configure trusted headers](/operator/configuration/#network-and-https).

## Lockout, revoke, and recovery

- **Locked or forgotten PIN** — By default, three failed attempts lock the PIN for five minutes. Password sign-in still works. Use it to set a new PIN.
- **Lost device** — Revoke it in account settings to end its sessions and trust. Remove its registration when you retire it. A new sign-in requires the password.
- **Temporary suspension** — Disable sign-in for that person. Disabling an account or resetting its password signs that person out on every device. Deleting an account removes its history, collections and channels too.
- **Everybody lost access after a move** — Check that the original keys and any external password pepper came with the [server folder](/operator/server-folder/#back-up) before resetting accounts.

[Report security issues privately](/reference/project-policies/#security-policy).
