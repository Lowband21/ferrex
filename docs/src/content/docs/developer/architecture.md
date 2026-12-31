---
title: Architecture
description: Trace a file from a library scan to playback and find the code behind the server, console and native players.
sidebar:
  order: 2
---

A Ferrex installation has a server, PostgreSQL and one or more native players. People manage the server through a browser or desktop console. Both consoles share state and actions in `ferrex-console`. The browser uses `ferrex-web` (WebAssembly) and the desktop uses `ferrex-player-console` (Iced).

## From a file to a screen

1. **Index.** An administrator [adds a library](/operator/libraries/). The [scanner](https://github.com/Lowband21/ferrex/tree/main/crates/ferrex-core/src/domain/scan) schedules work, inspects files and matches metadata. `ferrex-core` persists the catalog and account state in PostgreSQL through SQLx.
2. **Browse.** `ferrex-server` serves the [HTTP API](/reference/api/) with Axum. It checks the signed-in account's access before returning library, search or detail results. The server and clients share request and response types in `ferrex-api-types`.
3. **Play.** The server uses the device's capabilities and the source tracks to plan playback. Where needed, `ferrex-transcode` uses FFmpeg for [conversion](/operator/conversion/). Media stays on the server. Players decode and render the stream locally.
4. **Resume.** Players report progress to the server. [Moving playback](/start/devices/) and [watch parties](/start/watch-parties/) also coordinate live sessions through the remote protocol in `ferrex-remote-core`.

## Native clients

The [desktop player](/developer/player-dependency-boundaries/) uses Iced and an embedded mpv renderer. Android, Android TV and iPhone have their own UIs and playback engines. The [mobile bindings](/reference/mobile/) expose Rust code to Kotlin and Swift.

- `ferrex-client-core` decodes responses into values native code can consume. Hosts supply transport, time and caches.
- `ferrex-presentation` handles decisions such as what to play next. It takes explicit inputs and performs no I/O.
- `ferrex-connect` handles [direct connections](/reference/direct-access/). This transport is separate from the remote protocol that lets one screen control another.

Films can also play from a provider or another Ferrex server. [Titles from other systems](/developer/sources/) follows one from there to the screen.

See the [workspace map](/reference/rust-api/) for specific crates and [settings reference](/operator/settings/) for the server's runtime controls.

## Experimental catalog

Normal installations use film and series libraries. The Personal Videos catalog requires a separate test instance, compatible clients and the server's `--catalog-rehearsal` flag. Use an existing absolute directory for `MEDIA_ROOT` and a fresh database and server folder. Keep existing libraries out of the rehearsal. The flag is incompatible with [demo mode](/operator/demo-mode/).
