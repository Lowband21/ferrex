---
title: Direct connections and discovery
description: Configure optional relay-assisted setup or a signed address directory and diagnose a direct connection.
sidebar:
  order: 5
  label: Direct connections
---

First [enable direct access](/operator/direct-remote-access/). A full connection link with a reachable address works on its own. The two optional services solve different problems.

| Service | Purpose |
| --- | --- |
| Setup relay | Helps two endpoints find a direct path through their routers. |
| Signed directory | Lets clients look up a changed address and introduces servers via short-lived code links. |

## Optional relay-assisted setup

A setup relay can help when a router can't forward a port. Both endpoints connect out to the relay, which sees their public addresses and when they connect. The QUIC handshake and router traversal messages can travel over the relay.

Ferrex waits for a direct UDP path before checking server identity or sending application data. Each stream, including retransmissions, stays on that path. If the path closes, the client reconnects. If it can't find a direct path within about eight seconds, it reports **No direct route**.

For a self-hosted `iroh-relay` 1.x service, use a trusted HTTPS certificate and allow UDP 7842 for address discovery. Set the relay URL on the Ferrex server.

```dotenv
FERREX_DIRECT_RELAY_URL=https://relay.example.org:8447
```

On NixOS, set `services.ferrex.direct.relayUrl`. Restart Ferrex to register the listener. Keep `FERREX_DIRECT_ADDRESSES` if you have a reachable address too. With a relay, that list is optional.

Update clients before sharing links that include a relay. These links use version 2. A client can keep its account when you import an updated link for the same server. Version 1 links still work with a reachable address. Unset the relay URL and restart to issue version 1 links again.

## Optional signed directory and code links

Use `ferrex-connect-directory` when viewers need short links or their saved server's address can change. It stores signed address records and temporary codes. Stopping it leaves active connections working.

### Run the directory

Take the server's **public** endpoint key from `ferrex-server direct status` or the full connection link. Keep the private identity file on the server. Supply one to 512 approved keys and a private, persistent state directory.

```sh
ferrex-connect-directory \
  --bind 127.0.0.1:33211 \
  --state /var/lib/ferrex-connect-directory \
  --allow-key PUBLIC_ENDPOINT_KEY
```

Use one process per state directory. The service user must own it with mode `0700`. Terminate HTTPS at a reverse proxy. Preserve `/v1/records`, `/v1/servers/{key}`, `/v1/join/{code}` and `/health`. Disable proxy caching for records and codes.

On NixOS, import `nixosModules.ferrex-connect-directory` and supply its package through the Ferrex overlay or `package` option.

```nix
services.ferrex-connect-directory = {
  enable = true;
  approvedKeys = [ "PUBLIC_ENDPOINT_KEY" ];
};
```

The module uses a dynamic user, `/var/lib/ferrex-connect-directory` and loopback port 33211. Configure the HTTPS proxy separately.

### Publish addresses

Enable [direct access](/operator/direct-remote-access/) with explicit advertised addresses or gateway mapping. On the media server, set the directory URL and enable publication.

```dotenv
FERREX_DIRECT_DIRECTORY_URL=https://directory.example.org
FERREX_DIRECT_PUBLISH=true
```

On NixOS, use `services.ferrex.direct.directory.url` and `services.ferrex.direct.directory.publish`. Ferrex resolves hostnames and publishes up to eight globally routable IP addresses. LAN addresses can appear in full links but are excluded from directory records.

- Each signed record includes the server ID, public key, sequence number, addresses and expiry. The directory remembers the sequence across restarts. Players check updates against the server identity saved on the device.
- Ferrex refreshes the five-minute record every two minutes or when a gateway lease changes. If no public address is ready at startup, it retries after two seconds and backs off on repeated failures. Publication attempts are at least 11 seconds apart.

With the default key file, `remote.publication/` holds the reserved sequence number and publication receipt. `remote.status.json` describes the running listener. When checking a restored server, verify its [identity and key](/operator/direct-remote-access/#backup-recovery-and-identity-changes) before asking anyone to pair again.

### Share a code link

Once publication succeeds, export a code link.

```sh
ferrex-server direct share --format code
```

Paste the complete HTTPS link ending in `/ferrex-connect/join/CODE` into the player. The link tells Ferrex where to look up the code. Opening it in a browser won't enroll a device. Codes expire after ten minutes or a directory restart. The CLI checks the code before displaying it.

The first lookup trusts the directory to identify the server. For an independent identity check, ask the owner for a full connection link. Either way, the player saves that identity and the viewer still has to sign in.

### Directory limits

| Limit | Value |
| --- | --- |
| Request body | 16 KiB |
| Publications per server key | 6 per minute |
| Requests across all clients | 600 per minute |
| Requests per peer IP | One counter per minute. Code lookups stop at 20, other requests at 60. |

The directory ignores forwarded IP headers. Viewers behind one proxy share its allowance. If a storage error makes `/health` report unavailable, repair the storage and restart the directory.

## Probe timings

Use [`ferrex-server direct probe`](/operator/direct-remote-access/#verify-from-the-viewers-network) from the network you want to test.

| Field | What it measures |
| --- | --- |
| `link_ms` | Time to parse the link and resolve a directory code, if present. |
| `elapsed_ms` | Time from dialing through direct path selection and server identity verification, or to failure. |
| `total_ms` | Time from reading the link until the result, including local endpoint setup. Both connection timings exclude shutdown. |
| `relay_enabled` | Whether the link names a relay. A `no_direct_route` result means the relay reached the server but a direct path could not form. |

## When a connection changes

Leave the saved server selected through short interruptions. A usable network change prompts Ferrex to refresh the direct endpoint and wake pending recovery. Streams can stay on a healthy path even if another path becomes slightly faster. After suspension, iOS may need to recreate its local listener. While the app is in the foreground it can retry even if the network stays the same.

| What happened | What to expect |
| --- | --- |
| The server closed the connection | Clients that used the connection start one shared replacement. If the listener is still restarting and refuses the handshake, the bridge waits 125–250 ms and retries once. An unused replacement cannot start a loop. |
| UDP went silent | The idle timeout is five seconds. The first unanswered keepalive can add another 1.5 seconds before loss is detected. Reconnecting takes additional time. A relay can help find a new direct route but never carries application traffic. |
| A saved address is stale | The client tries LAN and public hints together. If the attempt fails or is still pending after 500 ms, a configured directory can supply a newer signed address. The bridge allows 12 seconds for discovery, connection and identity checks together. An identity mismatch stops the attempt. |
| Artwork is loading during playback | The server queues excess requests once 64 handlers on a connection are busy. Desktop limits direct artwork downloads to 48 to leave room for other requests. |

Once it confirms a lost connection, the bridge may repeat a bodyless `GET` or `HEAD` once. It skips ticket requests and WebSocket upgrades. It never replays a dispatched write.

An interrupted original file can continue at the next byte if the server authorizes the new request and confirms the same file generation, representation and remaining range. The bridge allows another recovery after at least 30 seconds and 256 KiB of progress since the last retry. A changed file, expired credentials, transcoded media or missing file validator can require the player to make a new request.

To investigate a delay, compare the probe timings above with the debug fields `quic_ms`, `path_ms` and `identity_ms`. The end of a connection records `reason` and `open_ms`. Keep connection links, tokens and loopback URLs private.
