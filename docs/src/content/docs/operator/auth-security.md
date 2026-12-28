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

Sign in with a password or a linked identity provider for a full session. Administration and TV approval still require the usual rights and device checks. A PIN session is for viewing, even for an administrator.

## Two-factor authentication

Each person can turn on an authenticator app for their own password sign-ins. Existing accounts keep working after an upgrade. Update any older players first so they can ask for a code.

1. Open Ferrex in a browser over HTTPS. Sign in and choose **Account security** in the header. Viewers without console access go straight there. You can also open `/#security` on the server.
2. Select **Set up two-factor authentication**. Scan the QR code or enter the setup key in a TOTP app. The setup expires in ten minutes and belongs to this session.
3. Enter your Ferrex password and the six digits from the app. Until that works, your sign-in stays as it was.
4. Save the ten recovery codes somewhere safe and separate from the app. Ferrex displays them once. All devices, including the browser, are now signed out. Wait for the next code before signing in again.

Use the current code after your password or enter an unused recovery code in the same field. Codes change every 30 seconds. Keep the phone and server clocks synchronized. The server allows one interval of clock drift in either direction and rejects a code from an interval already used.

**Replace recovery codes** invalidates the previous set. **Turn off** requires the password and a current authenticator or recovery code and signs out all devices. An ordinary password reset leaves the authenticator in place.

### If the authenticator and recovery codes are both lost

Verify the person's identity first. On the server, use the service account with the same server folder, environment and database as the service. Replace `anna` with the Ferrex username. For the standard Compose installation, prefix the command with `docker compose exec ferrex`.

```sh
ferrex-server reset-2fa anna
```

This removes the authenticator and unused recovery codes, ends existing sessions and clears trusted devices. It records the affected account and the command-line action in **People → Changes**. If that record cannot be written, the reset fails. There is no administrative reset in the console or API. The password, playback PIN and provider link stay intact. Have the person sign in again and enroll a new authenticator.

## OpenID Connect

You can offer one provider alongside local sign-in. Keep a local administrator available during provider outages and configuration changes. **Set the MFA policy at the provider.** Ferrex accepts a verified provider sign-in without asking for a local authenticator code, even on a linked account that uses two factors for its password. Require MFA on both paths if you need it for every sign-in.

Register a web client for the authorization code flow with PKCE S256, the `openid` and `profile` scopes and the exact callback `https://media.example.org/api/v1/auth/oidc/callback`. Substitute the HTTPS origin of your console. Give the service these environment variables and restart it. For a reverse proxy, [configure trusted headers](/operator/configuration/#network-and-https) so Ferrex knows that the public connection uses HTTPS.

```dotenv
FERREX_OIDC_ISSUER=https://id.example.org/realms/home
FERREX_OIDC_PUBLIC_URL=https://media.example.org
FERREX_OIDC_CLIENT_ID=ferrex
FERREX_OIDC_CLIENT_SECRET_FILE=/run/secrets/ferrex-oidc
FERREX_OIDC_NAME=Household
FERREX_OIDC_AUTO_CREATE=false
FERREX_OIDC_ALL_LIBRARIES=false
```

Use the exact discovery issuer, including its path and trailing slash if any. The public URL is an origin without an application path. Plain HTTP is accepted only on loopback for local testing. The name labels the sign-in button. Use a readable secret file or set `FERREX_OIDC_CLIENT_SECRET` directly. Ferrex uses HTTP Basic for a confidential client and supports `client_secret_post` when the provider advertises it without Basic. Leave both unset for a public client that requires PKCE. An invalid configuration disables provider sign-in and leaves local sign-in available. Provider settings and secrets are managed outside the console.

By default, sign in with your existing Ferrex password at that public address first. Under **Account security**, select **Link**, choose the right provider account and confirm with your Ferrex password and any required code. Ferrex binds the exact issuer and subject. A matching name or email never links an account. One identity can belong to only one Ferrex account. To change it, unlink it with local credentials first. Unlinking signs out all devices.

| Account settings | First sign-in with an unlinked identity |
| --- | --- |
| `FERREX_OIDC_AUTO_CREATE=false` (default) | Refused until the person links an existing account. |
| `FERREX_OIDC_AUTO_CREATE=true` | Creates an ordinary viewer with no library access. Assign libraries under **People → Accounts**. |
| Both `FERREX_OIDC_AUTO_CREATE=true` and `FERREX_OIDC_ALL_LIBRARIES=true` | Creates a viewer with access to all current and future non-private libraries. Private libraries still require explicit membership. |

Restrict who may use the client at your provider before enabling account creation. The first administrator must already exist. The switches apply only during creation. Provider group or role claims never grant administrator rights. A new viewer gets a generated Ferrex username and no usable local password. An administrator can set one later. Disable an account to suspend access. Deleting it while automatic creation remains on can let the same identity start over with a fresh account.

On a player, select **Use provider**. Open the indicated page in a browser, complete provider sign-in and enter the player code within two minutes. You can also choose **Get a player sign-in code** on the Ferrex sign-in page. Use a code only on a device you control. Codes work once. You have five minutes to complete the browser redirect. Ferrex keeps both redirects and player codes in memory, so restarting cancels them. If you run several instances, route all steps of a sign-in to the same one, including requests from the browser and player.

Signing out of Ferrex does not end the browser's provider session. On a shared device, sign out of the provider too.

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

Your account PIN works on enrolled, trusted devices. After a change that clears trust, sign in fully again, choose to remember the device and enter the same PIN. This verifies the new device for playback and leaves the PIN unchanged. See the [device sign-in protocol](/reference/mobile/device-auth-flatbuffers/) for implementation details.

## Limits on guessing

The server limits failed sign-ins from one network address over a rolling five minutes. Ten failed password or verification attempts across the browser and players, or twenty PIN failures, trigger a wait. These network counts reset on server restart. Five consecutive failures of the password or second factor also lock that account for fifteen minutes. Behind a proxy, the server sees the proxy's address unless you [configure trusted headers](/operator/configuration/#network-and-https).

## Lockout, revoke, and recovery

- **Locked or forgotten PIN** — By default, three failed attempts lock the PIN for five minutes. Password sign-in still works. Use it to set a new PIN.
- **Lost device** — Revoke it in account settings to end its sessions and trust. Remove its registration when you retire it. A new sign-in requires full verification.
- **Temporary suspension** — Disable sign-in for that person. Disabling an account or resetting its password signs that person out on every device. Deleting an account removes its history, collections and channels too.
- **Everybody lost access after a move** — Check that the original keys and any external password pepper came with the [server folder](/operator/server-folder/#back-up) before resetting accounts.

[Report security issues privately](/reference/project-policies/#security-policy).
