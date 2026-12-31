---
title: Configure a server
description: Change a setting in the console, edit ferrex.toml, set a container variable or declare NixOS options.
sidebar:
  order: 5
  label: Configuration
---

For a running server, open the [console](/operator/console/), press **Ctrl+K** and search for a setting. Select its name to see the current value, its source and whether it needs a restart. Review the pending changes and choose **Apply**. Use **Undo** for the last change or **Return to** to remove an override.

For every key, accepted value, default and variable name, see the [settings reference](/operator/settings/). The [development stack](/developer/#development-stack) also has its own [environment template](https://github.com/Lowband21/ferrex/blob/main/.env.example).

## Where configuration lives

Ferrex keeps settings in `ferrex.toml` and secret values in `secrets.toml` in the [server folder](/operator/server-folder/). This is `/config` in a container and `/var/lib/ferrex` on NixOS. It picks up edits within seconds. Restart the service for values marked as requiring a restart. **Overview** lists changes that still wait for one.

If an edit is invalid, check the console for the line number. Ferrex keeps the last usable value for that setting across restarts when available. Removing the setting from the file clears its override. If the entire file is unreadable, correct it before making further changes.

| Source | Effect |
| --- | --- |
| Default | Used when nothing else sets the value. |
| Declared setting | A base value, for example `services.ferrex.settings` on NixOS. |
| Console or `ferrex.toml` | Overrides an unlocked base value. Both edit the same settings. |
| Container variable or NixOS lock | Prevents changes in the console. Change the deployment configuration instead. |

A normal [Compose installation](/install/compose/) needs no generated `.env`. The repository's [development stack](/developer/#development-stack) uses one. For a variable ending in `_FILE`, supply the path to a nonempty secret file the service can read. In a container use the path inside the container.

For a single sign-on provider, follow [OpenID Connect](/operator/auth-security/#openid-connect). These service environment variables are read at startup.

## Live TV

The optional [Live TV recorder](/operator/live-tv/) keeps its sources, permissions and disk limits in `live-tv.toml` beside `ferrex.toml`. After saving in **Libraries → Live TV** or editing that file directly, use **Apply saved settings** in the console or restart Ferrex.

## Scanning

The default **Automatic** mode listens for filesystem changes on local disks and checks network folders on a timer. On Linux this includes CIFS, SMB3, NFS, Ceph, GlusterFS and SSHFS. If a container or virtual machine hides changes on the host, try timer mode. The following `ferrex.toml` example checks every two minutes.

```toml
[scanning.watch]
mode = "timer"
every = "2m"
```

Restart the service and check **Libraries** after adding a file. Each library also has its own [regular scan interval](/operator/libraries/#add-and-scan). See [scanning limits](/operator/settings/#scanning) before increasing concurrency on a busy disk.

## Containers

Add variables under the `ferrex` service's `environment` and run `docker compose up -d` to recreate the container. This fragment sets the same timer and locks the two fields.

```yaml
services:
  ferrex:
    environment:
      FERREX__SCANNING__WATCH__MODE: timer
      FERREX__SCANNING__WATCH__EVERY: 2m
```

For secrets, append `_FILE` to the setting's variable name and supply the path of a readable file inside the container. Remove a variable and recreate the container to unlock that setting.

## NixOS

The [NixOS module](/install/nixos/) accepts the same keys. Declare only the ones you want to manage. Use `locked` for values that must stay fixed.

```nix
services.ferrex.settings.scanning.watch = {
  mode = "timer";
  every = "2m";
};
services.ferrex.locked = [ "scanning.watch.mode" ];
```

In this example the console can still change the interval. The module treats its environment variables as base values. Explicit `services.ferrex.settings` take precedence over older module options.

## Command line

Run `ferrexctl` with the server's account, configuration folder and environment. The commands work on local files. Verify the selected folder before editing.

```sh
ferrexctl settings list
ferrexctl settings get scanning.watch.every
ferrexctl settings check /path/to/ferrex.toml
```

Use `ferrexctl settings set scanning.watch.every 2m` to override the interval. Use `ferrexctl settings unset scanning.watch.every` to remove that override.

## Network and HTTPS

Ferrex listens on TCP port `3000` by default. Restrict plain HTTP to a trusted network. For access outside it, see [direct remote access](/operator/direct-remote-access/) for native apps or use HTTPS.

Set **Network → Web address** to the URL you can open from another device, such as `https://films.example.org`. This tells phones and alerts where to find the console. It does not expose a port or set up HTTPS. Away from home, use a VPN or a reachable HTTPS endpoint.

The setting [`network.address`](/operator/settings/#networkaddress) accepts `FERREX__NETWORK__ADDRESS` or `FERREX_SERVER_URL`. Loopback addresses like `http://localhost:3000` count as unset for this purpose. The desktop player reads `FERREX_SERVER_URL` from its own environment and starts with that server. If you choose another one in the player, it keeps that choice for as long as the variable stays the same.

To serve HTTPS from Ferrex, point `TLS_CERT_PATH` and `TLS_KEY_PATH` at readable PEM files for the certificate chain and private key. Restart after changing either file. Behind a reverse proxy, keep the backend reachable only through the proxy before turning on `TRUST_PROXY_HEADERS`. See [network settings](/operator/settings/#network) and [sign-in limits](/operator/auth-security/#limits-on-guessing).

If your proxy requires its own password, browser users still sign in to the console. The browser uses a Ferrex session cookie. Native clients need to send their own `Authorization: Bearer` header through the proxy.

## Optional features

- **Metadata** controls [provider keys](/operator/settings/#metadata), [subtitle indexing](/operator/settings/#subtitle-search) and [discovery](/operator/settings/#discovery). Subtitle indexing stores extracted text. Both indexing and discovery start disabled. Check [provider settings](/developer/semantic-discovery/#provider-settings) before enabling collection drafts.
- [Connections](/operator/connections/) uses `connections.toml` for program keys, notifications and media imports.
- **Playback** controls [conversion hardware and limits](/operator/conversion/).
- **People → Sign-in rules** includes [viewing history](/operator/settings/#viewing-history). Disabling history for statistics keeps resume positions.
- For additional logging, change [Log → Detail or Filter](/operator/settings/#log) in **All settings**. Restore the original value after troubleshooting.
