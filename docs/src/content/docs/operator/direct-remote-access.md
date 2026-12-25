---
title: "Direct remote access"
description: "Connect native Ferrex clients without a tailnet or a media relay; configure UDP reachability, sharing, signed discovery, and recovery."
sidebar:
  order: 3
---

Direct access lets the desktop player, Android phone app, and Android TV app browse and stream from a Ferrex server without joining a VPN or tailnet. The media connection uses encrypted QUIC directly between the client and server. There is no relay fallback. Existing HTTP/HTTPS server addresses remain supported.

The client needs a direct UDP path to the server. It can come from a reachable public IPv4 or IPv6 address, a manual router forward, an explicitly enabled gateway mapping, or [relay-assisted setup](#optional-relay-assisted-setup), where a relay you run helps both ends punch through their NATs. In every case Ferrex data travels only on the direct path; a relay never carries it. Some networks (strict firewalls, some carrier-grade NAT) allow no direct path at all, and a viewer network that blocks UDP cannot use this transport.

Remote access, gateway mapping, and directory publication are off by default. Finish initial server setup using the existing local HTTP/HTTPS path. Remote direct ingress does not accept setup/bootstrap mutations. Viewers use the server's existing accounts and permissions; a connection link does not sign anyone in.

## Enable a reachable listener

Choose a fixed UDP port and turn the listener on, either in the console under *Away from home* or with variables:

```dotenv
FERREX_DIRECT_ENABLED=true
FERREX_DIRECT_BIND=0.0.0.0:33111
FERREX_DIRECT_ADDRESSES=media.example.org:33111
FERREX_DIRECT_MAP_PORT=false
FERREX_DIRECT_PUBLISH=false
```

Replace the example DNS name with the server's reachable address. Address candidates are `host:port`, separated by commas, with at most eight entries. Literal IPv6 addresses require brackets, for example `[2001:db8::10]:33111` (this documentation address is not routable). Use `[::]:33111` for an IPv6 listener and make the host/edge firewall permit the chosen UDP port.

For IPv4 behind a router, reserve the server's LAN address and forward the chosen external **UDP** port to its listener. Include the external port in `FERREX_DIRECT_ADDRESSES`. In a VM or container, the UDP path must also cross its virtual network or port mapping, such as `33111:33111/udp` in Compose. An HTTPS reverse proxy for the ordinary Ferrex API does not forward this QUIC listener.

The server creates its identity on the first enabled start and binds it to the UUID in the existing database. It is the file `remote.json` in the server's own folder, mode `0600`. `FERREX_DIRECT_KEY_FILE` names another place, which must be writable by the server and live outside caches, release directories, and disposable containers. Keep that key across restarts.

The NixOS server module exposes the same settings:

```nix
services.ferrex.direct = {
  enable = true;
  port = 33111;
  addresses = [ "media.example.org:33111" ];
  openFirewall = true;
  mapPort = false;
};
```

Import the existing Ferrex server module and package/overlay as in the deployment's normal configuration. Its key path is `/var/lib/ferrex/direct/identity.json`. `openFirewall` opens the host UDP port only; it does not change the router or VM network. Applying this configuration and restarting the service are operator actions.

### Optional gateway mapping

Set `FERREX_DIRECT_MAP_PORT=true` (NixOS: `direct.mapPort = true`) to request a UDP mapping for the listener using the local gateway's supported mapping protocol. Only enable this when the owner wants Ferrex to manage that mapping. The listener uses one mapper; it observes address changes, removes its previous advertised mapping, and requests cleanup on shutdown.

A gateway response is not proof that a remote viewer can reach the server. Double NAT, carrier-grade NAT, and upstream firewalls can still prevent access. Mapping is for an IPv4 listener; use explicit IPv6 reachability for IPv6. Manual forwarding remains a useful fallback.

With no explicit advertised addresses, sharing can use a fresh matching runtime report's public candidates. A mapping attempt with no public candidate cannot produce a usable link; configure an explicit reachable address or wait for the lease. Publication can likewise use a mapped public address when mapping is enabled.

## Optional relay-assisted setup

A relay removes the need for a router forward on most networks. Both the server and the client connect out to it; it reports each side's public address and passes the encrypted QUIC handshake and NAT traversal messages between them. Once the two ends hole-punch a direct UDP path, every Ferrex request and response is pinned to that path:

- Nothing is sent before a direct path exists, including the server identity check.
- Each stream is restricted to the direct path before its first byte, retransmissions included. The server accepts these connections with passive path migration disabled, so a path cannot move onto the relay.
- If the direct path is lost, the client closes the connection and reconnects with a fresh hole punch. If no direct path forms within about eight seconds, the client reports **No direct route to the server from this network** instead of using the relay.

The relay therefore sees which endpoints connect and when, and carries a few tens of kilobytes of setup traffic per connection. Run your own: an `iroh-relay` 1.x server with a publicly trusted HTTPS certificate on any TCP port, and UDP 7842 open for address discovery (clients always use 7842). Per-client rate limits of tens of KB/s are ample. Then set the relay URL on the Ferrex server:

```sh
FERREX_DIRECT_RELAY_URL=https://relay.example.org:8447
```

NixOS: `services.ferrex.direct.relayUrl = "https://relay.example.org:8447";`. The listener registers with the relay at start. Keep `FERREX_DIRECT_ADDRESSES` if you also have a forward or reachable address; clients try those directly as well. With a relay, an address list is optional.

Links shared while a relay is configured are version 2. Apps from 0.24.0 read them; older apps reject them, so update clients first. Version 1 links stay valid, and a saved server keeps its account when you switch it to a version 2 link of the same server. Unset the relay URL to return to version 1 links.

## Share and connect

Run owner commands with the same configuration and database environment as the server, as a user permitted to read its identity file. The command reads the existing database UUID and identity; it does not initialize an account, start a listener, or create a mapping.

```sh
ferrex-server direct status
ferrex-server direct share
ferrex-server direct share --format svg > ferrex-connection.svg
ferrex-server direct share --format qr
```

`direct descriptor` is an alias for the full-link export. `share` defaults to a full `ferrex://connect/v1/...` link containing the public key, server UUID, address candidates, and the optional directory and relay addresses. It contains no account credentials, session token, playback ticket, or client loopback capability. It can expose the server's network addresses, so give it to intended viewers.

Only the apps can open such a link. The [console in a browser](/operator/console/) needs a web address: the one at home, one in a VPN, or that of a reverse proxy.

Use the SVG QR export when a terminal is too narrow for the terminal QR. QR codes contain the full descriptor and work without a directory. If a descriptor is too large for QR, share its text link; it is never silently truncated.

- **Desktop and ten-foot mode:** choose Change server and paste the full link or code link into the server address field.
- **Phone:** paste the link, or scan the full QR with the phone's scanner and open it in Ferrex. Scanning opens and fills the chooser; press Connect to accept it.
- **Android TV:** set it up from a phone that already uses the server (below), or type the link into the server chooser.

### Set up an Android TV with a phone

The TV's server chooser shows a QR code under the address field. Scan it with the camera of a phone that has Ferrex connected to the server, on the same Wi-Fi network as the TV:

1. The phone opens **Set up this TV?** and names its server. Nothing is sent until you tap **Set up TV**.
2. The phone sends its saved server link (a connection link or HTTP address) directly to the TV over the local network. The TV connects as if the link had been typed.
3. The TV starts its phone-assisted sign-in, and the phone opens its TV sign-in review with the TV's code filled in. Review and approve it as usual.

The QR code names only the TV: a temporary key, a secret and its local addresses. It carries no server or account information. The TV shows a new code every ten minutes and refuses the old one. The phone checks the TV's key; the TV accepts only a phone that presents the secret it is showing. No relay or directory is involved, so the phone and TV must reach each other on the local network. On guest Wi-Fi or other networks that isolate devices, type the link on the TV instead. A TV with no local network address shows only the address field.

A directory code lookup happens before a server or account changes. Cancel remains available during lookup. A canceled or replaced lookup cannot select a server later. A valid link is discovery information; the client still verifies the pinned key and server UUID and then uses normal Ferrex sign-in and content permissions.

Do not save or share a URL containing `/__ferrex_connect/`. That is a temporary local playback route owned by one running client. The chooser refuses it. Saved direct profiles use the public descriptor and scope account/cache state to the server UUID and key, rather than a local port. Updating addresses for the same pin retains the account for revalidation; selecting a different server establishes a different scope. Old URL-based sessions are not automatically merged into direct profiles.

## Verify from the viewer's network

`direct status` reports configuration and the last local listener report, including a requested, active, unavailable, or disabled gateway mapping. Reports older than 90 seconds are not recent. It always labels external reachability unverified: binding a socket or obtaining a lease is not a remote connectivity test.

On a machine on the viewer's network with the server CLI available:

```sh
ferrex-server direct probe 'ferrex://connect/v1/PASTE_THE_FULL_DESCRIPTOR'
```

The probe also accepts a directory code link. It verifies the endpoint key and server UUID without viewer credentials or database configuration. The result applies **from that machine**. Login, content access and sustained playback need separate checks.

| Field | What it measures |
| --- | --- |
| `link_ms` | Time to parse the link and resolve a directory code, if present. |
| `elapsed_ms` | Time from dialing through direct path selection and server identity verification, or to failure. |
| `total_ms` | Time from reading the link until the result, including local endpoint setup. Both connection timings exclude shutdown. |
| `relay_enabled` | Whether the link names a relay. A `no_direct_route` result means the relay reached the server but a direct path could not form. |

Finish acceptance in the actual client: sign in, browse artwork, start authorized media, seek forward/back, pause/resume, stop, and reconnect. For a useful streaming trial, watch at least 30 minutes of representative high-bitrate media on desktop and TV and complete a film on one client. Record the network, bitrate, stalls, and seek results. Loopback or synthetic fault tests do not qualify an ISP path or a physical Android device.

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

## Optional signed directory and code links

A separate `ferrex-connect-directory` process serves signed, expiring address records and short connection codes. It has no Ferrex account database, media route, proxy, or arbitrary tunnel. A full descriptor with a working address does not require it, and an established connection continues without it.

The operator supplies one to 512 approved **public** endpoint keys, a private persistent directory, and HTTPS termination:

```sh
ferrex-connect-directory \
  --bind 127.0.0.1:33211 \
  --state /var/lib/ferrex-connect-directory \
  --allow-key PUBLIC_ENDPOINT_KEY
```

The state directory must be private (`0700`), owned by the service user, and used by one directory process. Serve its HTTP listener through an operator-configured HTTPS reverse proxy; do not expose plaintext HTTP as the client directory URL. It serves `/v1/records`, `/v1/servers/{key}`, `/v1/join/{code}`, and `/health`. Preserve those paths under the selected base URL, avoid proxy caching of mutable records/code responses, and restrict public proxy request sizes and timeouts consistently with the service.

NixOS module:

```nix
services.ferrex-connect-directory = {
  enable = true;
  approvedKeys = [ "PUBLIC_ENDPOINT_KEY" ];
};
```

Import `nixosModules.ferrex-connect-directory` and supply its package through the Ferrex overlay or `package` option. The module uses a dynamic user, `/var/lib/ferrex-connect-directory`, loopback port 33211, and no firewall opening. HTTPS host/certificate/proxy configuration is separate. The key is shown in the full descriptor or the local status report; never give the directory the server's private identity file.

On the media server, configure the directory URL and independently enable publication:

```dotenv
FERREX_DIRECT_DIRECTORY_URL=https://directory.example.org
FERREX_DIRECT_PUBLISH=true
```

NixOS equivalents are `services.ferrex.direct.directory.url` and `.publish`. Publication requires direct access plus explicit advertised addresses or requested mapping. Owner DNS candidates are resolved to globally routable IP literals for signed publication. Private, loopback, link-local, carrier-grade NAT, multicast, documentation, and transition ranges are excluded; explicit owner descriptors can still contain LAN addresses for local use.

The server refreshes a five-minute record approximately every two minutes. A gateway lease change wakes the publisher early. If no public address is ready at startup, the server checks again after two seconds and backs off on repeated failures. It spaces publication requests at least 11 seconds apart to stay within the directory limit.

Records bind the UUID, public key, sequence, addresses, and expiry with the transport key's signature. The directory durably remembers the sequence, and a saved client checks every update against its pinned identity. Address discovery cannot replace that pin. Clients try a saved route first, then a bounded directory lookup when needed. Total direct dialing is bounded.

Once a fresh publication exists:

```sh
ferrex-server direct share --format code
```

This returns a shorter **HTTPS code link** for pasting into the native chooser. A bare code has no directory location and is not enough. The `/ferrex-connect/join/CODE` URL is native input, not a browser enrollment page. Codes expire after ten minutes and are invalidated by directory restart; export a new one when necessary. The CLI checks that the directory still recognizes the code before displaying it.

The first code lookup trusts that HTTPS directory to introduce the intended server. Obtain the code link from its owner; use a full owner-supplied descriptor when an independently supplied key pin is required. Once selected, the pin is retained. Neither a code nor a valid record grants account access.

The directory caps request bodies at 16 KiB, signed records at eight public addresses, and uses bounded publication and lookup rates. It ignores forwarded client-IP claims, so a reverse proxy's users share its per-IP budget (60 ordinary or 20 code requests per minute), alongside the global 600/minute budget and six publications/key/minute. Size deployment expectations accordingly. Storage errors make it fail closed until repaired/reopened; health then returns unavailable. Stopping the directory must not be treated as a way to stop an already established media connection.

## Backup, recovery, and identity changes

[The server's backups](/operator/backups/) include the database and the identity, also if `FERREX_DIRECT_KEY_FILE` names another place for it. Backups that earlier versions of Ferrex made only have it if it was in the default place.

A restore puts the identity into the server's own folder as `remote.json`. If you chose another place and nothing is there, the server copies it there when it starts. If the identity of another server is there, for example because the new server had already made its own, the one from the backup counts, and the log says which file to move away. The server never changes an identity file that exists.

For `remote.json`, publication state is `remote.publication/` and runtime status is `remote.status.json`. Publication state includes the reserved sequence and last public receipt. Without it, the server continues with a sequence above all earlier ones. Runtime status is only an observation and is not authority to re-pair a client. Protect backups like other server secrets.

After ordinary restart, retain the same database UUID and identity key. If the host address changes, update the advertised address/DNS or mapping and publish a fresh signed record. A client can retry or reopen the same profile; directory lookup supplies a new address without replacing the pin. With no directory, give viewers an updated full descriptor containing the same UUID/key.

If only the database is lost, a new one gets the same UUID back from [the server's folder](/operator/server-folder/), so the key still fits. Without that, the key belongs to another UUID: the server starts, but direct access stays off and the log says so.

If a key is lost or deliberately replaced, clients must explicitly import a new owner-supplied descriptor and sign in again. The same UUID with a different key does not prove continuity. To replace a key on purpose, stop the server and remove its file. If you chose another place for it, also remove `remote.json` from the server's own folder, or the old key comes back from there. Do not overwrite a mismatching identity file or silently reset a corrupt publication sequence. Restore a consistent backup; if the directory has already accepted a higher sequence, reconcile its durable state or explicitly rotate/re-pair instead of replaying an older record.

To disable the feature, set direct access and publication off and apply the normal service configuration. Remove an owner-created manual forward when it is no longer wanted. Preserve the database/key/profile records so re-enabling does not accidentally create a different identity. Existing HTTP/HTTPS configuration remains usable. This rollback does not require clearing application data or restoring the whole database.

## Troubleshooting

| Observation | Next step |
| --- | --- |
| Listener disabled or no recent report | Check the enabled setting, persistent key permissions, bind conflict, service logs, and that the CLI uses the running service's configuration. |
| Mapping requested/unavailable | Give the gateway time to answer, verify mapping is supported/allowed, or use a manual UDP forward. Mapping cannot repair upstream carrier-grade NAT. |
| Mapping active, remote probe fails | Check VM/container, host and router UDP paths, double NAT, public address/port, IPv6 firewall, and viewer UDP restrictions. Test from outside the server LAN. |
| No public candidates to share/publish | Configure a reachable owner address or obtain a public gateway lease. Private/doc/example IPs cannot be published. |
| Code lookup fails or expires | Ask the owner for a fresh code link or use the full descriptor. Check HTTPS, directory allowlist/state/health and rate limits. |
| Saved pin/UUID is refused | Verify the intended server and its backed-up database/key. Re-pair explicitly only after confirming an intentional identity change. |
| Setup rejected remotely | Complete initial setup on the existing local HTTP/HTTPS path; remote bootstrap mutations are disabled. |
| Login works but media is refused | Check the existing account permissions, session expiry/revocation, playback ticket, and media availability. A direct connection grants no content authority by itself. |
| "No direct route to the server from this network" | The relay worked but hole punching failed, typically a strict firewall or carrier-grade NAT on one side. Try another network, or add a manual forward and keep it in `FERREX_DIRECT_ADDRESSES`. Ferrex will not relay the data. |
| Relay link rejected by the app | Version 2 links need app 0.24.0 or newer. Update the client, or share without a relay. |
| Connection fails after network change | Retry the selected server; restore a reachable address and seek/resume. With a relay, the client reconnects with a fresh hole punch. There is no media relay fallback or guaranteed seamless handoff. |

For controlled transport fault tests, use the repository's process-owned UDP proxy fixture rather than altering a live host firewall. Check direct path loss, cancellation, new range refusal, pinned reconnect, and directory outage independently. Developer builds/tests on the managed workstation run only through `ferrex-dev check`; client packages come from the automatic release channel.
