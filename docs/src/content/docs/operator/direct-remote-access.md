---
title: Direct remote access
description: Connect native Ferrex players away from home, share a link and test the route from another network.
sidebar:
  order: 8
---

Direct access lets desktop, Android, Android TV and iPhone players reach your server over an encrypted QUIC connection. You need a working UDP path. The server and viewer do not need a shared VPN. There is no media relay fallback.

Finish [first-time setup](/install/#the-first-account) on your local network. Direct access is off by default. Only native apps can open a connection link. A browser needs [a reachable web address](/operator/configuration/#network-and-https) for the console. A connection link gives a player the server address and identity. Each viewer still needs an account and permission to play the title.

## Enable a reachable listener

1. In the [console](/operator/console/), open **Network → Away from home**. Enable **Reach the server from anywhere**. The default listener is `0.0.0.0:33111`.
2. Under **Addresses for devices**, enter the reachable host and external UDP port, for example `media.example.org:33111`. Replace the example with your own name or address.
3. Allow the chosen **UDP** port through the host firewall. If your router uses NAT, forward that port to the server or use [gateway mapping](#optional-gateway-mapping).
4. Apply the settings and restart Ferrex. For Compose, add the UDP mapping to the existing `ports` list, keep TCP for local access and run `docker compose up -d`.

```yaml
ports:
  - "3000:3000"
  - "33111:33111/udp"
```

An HTTP reverse proxy cannot forward the QUIC listener. Avoid forwarding the plain HTTP port to the Internet. For IPv6 use a listener such as `[::]:33111` and brackets around literal addresses.

Alternatively, declare [remote settings](/operator/settings/#away-from-home) in the service environment. Use up to eight comma-separated addresses.

```dotenv
FERREX_DIRECT_ENABLED=true
FERREX_DIRECT_BIND=0.0.0.0:33111
FERREX_DIRECT_ADDRESSES=media.example.org:33111
```

With the [NixOS module](/install/nixos/), the equivalent configuration also opens the machine's UDP port.

```nix
services.ferrex.direct = {
  enable = true;
  port = 33111;
  addresses = [ "media.example.org:33111" ];
  openFirewall = true;
};
```

### Optional gateway mapping

Enable **Ask the router to forward the port** (`FERREX_DIRECT_MAP_PORT=true`) to request an IPv4 mapping from a compatible router. When no explicit addresses are configured, sharing can use the current mapping. A successful mapping alone cannot confirm that outside devices can connect.

## Optional relay-assisted setup

If a port forward isn't practical, a [setup relay](/reference/direct-access/#optional-relay-assisted-setup) can help both endpoints find a direct route. It sees connection setup traffic. All Ferrex requests and media still require a direct path. A network that blocks UDP needs a different connection method.

## Share and connect

Run these commands with the server's configuration and service account. In the standard Compose installation, prefix them with `docker compose exec ferrex`.

```sh
ferrex-server direct status
ferrex-server direct share
ferrex-server direct share --format qr
ferrex-server direct share --format svg > ferrex-connection.svg
```

Send the full link or QR code privately. It may reveal network addresses. The viewer can [connect and sign in](/start/#sign-in) without a directory. Never share a temporary playback URL containing `/__ferrex_connect/`.

### Set up an Android TV with a phone

The TV's setup QR code is different from the server link. It lets a phone on the same local network [send its saved server address to the TV](/start/#set-up-android-tv). Approving the sign-in is a separate step.

## Verify from the viewer's network

Try a phone on mobile data with Wi-Fi off. Sign in, open a film and seek. A successful local status report only confirms the listener on the server.

With the server CLI installed on another network, you can also check the route and server identity without an account. Replace the example with the whole connection link.

```sh
ferrex-server direct probe 'ferrex://connect/v1/PASTE_THE_FULL_DESCRIPTOR'
```

[Probe timings](/reference/direct-access/#probe-timings) help separate address lookup from connection setup.

## When a connection changes

Reopen the saved server after changing networks. If playback stops, resume the title. If the public address changed, update the advertised address and share a fresh link. Keep the existing server identity.

## Optional signed directory and code links

A [signed directory](/reference/direct-access/#optional-signed-directory-and-code-links) lets clients find a new address and allows short-lived HTTPS code links. Paste the full link in Ferrex. A bare code is insufficient. Codes expire after ten minutes or a directory restart.

## Backup, recovery, and identity changes

On first use, Ferrex creates `remote.json` in the server folder unless you chose a different key file. The NixOS module uses `/var/lib/ferrex/direct/identity.json`.

[Backups](/operator/backups/#keep-them-safe) store the key as `home/remote.json`, even with a custom `FERREX_DIRECT_KEY_FILE`. If the configured file is missing after a restore, Ferrex copies the restored key to that path on startup. If the path holds another server's key, Ferrex can use the restored copy without overwriting the other key. Check the server log and verify the path before moving any keys.

If a saved player reports an identity mismatch, confirm the server and restore the matching key and database. If the administrator deliberately replaced the key, import a new link from them and sign in again.

If you need to replace a lost key, stop Ferrex first. Securely set aside both the configured key and any `remote.json` in the server folder, or Ferrex may recover the previous key. Reconnect each player using a fresh link.

To turn the feature off, disable publication and direct access, restart and remove any manual UDP forward. Keep the identity for future use.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| No recent listener report | Check the bind address, service logs and identity file permissions. Use the running service's environment for `direct status`. |
| No address to share | Configure a reachable address, wait for a gateway lease or configure a setup relay. |
| No direct route | Check the container, host, router and viewer network for UDP restrictions. Double NAT or carrier-grade NAT can prevent a direct connection. |
| Code expired | Export a new code or share the full connection link. |
| Sign-in works but a title won't play | Check [library and streaming access](/operator/auth-security/#who-may-administer) and [conversion](/operator/conversion/). |
