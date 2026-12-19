---
title: "FAQ"
description: "Common Ferrex platform, playback, configuration, SQLx, demo, and UI-testing questions."
sidebar:
  order: 6
---

> **Drift-prevention:** This Starlight page is the canonical docs-site version. The legacy `docs/*.md` path now points here instead of carrying a second copy.

Common questions about platforms, playback, and workflows.

## Why is HDR Wayland‑only today?

Ferrex’s native zero‑copy HDR path depends on Wayland subsurfaces and recent HDR metadata handling in GStreamer. This combination enables passing HDR surfaces to the compositor without expensive copies. Other platforms currently lack an equivalent path in this project.

## Will HDR come to Windows/macOS?

That’s a goal. A cross‑platform native HDR path will require platform‑specific work and maturing dependencies. Until then, Windows/macOS can use the cross‑platform backend or the “Open with MPV” hand‑off.

## How does MPV hand‑off preserve position and status?

The player communicates with mpv via IPC (Unix) or a named pipe (Windows) and keeps watch state synchronized with the server. You can override the mpv path on Windows using `FERREX_MPV_PATH` if auto‑detection fails.

## How do we watch together on different screens?

Sign in to the same Ferrex server on each screen. You can use separate accounts
or the same account on several devices. Each screen needs permission to stream
the same copy of the movie or episode. The server’s **User** role allows
creating and joining parties by default. For a custom role, grant
`sync:create` to hosts and `sync:join` to viewers alongside `media:stream`.

1. Play the title in Ferrex on one screen. Open **Watch party** and choose
   **Start a party here**. Playback pauses at that scene.
2. On another screen, open **Watch party**. Pick **On your devices** if you
   see the party there, or enter the host’s six-character code. You can join
   directly from browsing. Ferrex finds the title for you.
3. Check the list of people and screens, then choose **Play for all**.
   Someone arriving later catches up to the group.

| Device | Where to find Watch party |
| --- | --- |
| Desktop or TV mode | Open Now Playing from the cast icon, or Devices in the player. |
| Android phone | Open the navigation drawer or Now Playing in the player. |
| Android TV | Use the sidebar or the people icon in the player. The remote can enter all six characters. |
| iPhone | Use the people icon at the top of the main screen or player. |

Everyone can play, pause and seek until the host chooses **Switch to host only**.
Audio tracks, subtitles and volume are personal. People in the party see your
display name, the type of screen and its playback status. Share the code only
with people you want to invite. A party holds up to ten screens for one title.

Each account keeps its own watch history. If two screens on your account
finish the same title together, the party counts as one viewing. Leaving the
party and starting a new viewing on your own counts separately.

## What if one screen falls behind?

Choose **Resync here** on that screen. *Best effort* means the player is
following the shared clock but cannot verify tight alignment. If a screen
that was playing keeps buffering, the group pauses and resumes together when
it recovers. The host can choose **Play anyway**. A screen that loses its
connection pauses locally and tries to reconnect. The server saves its place
for 30 seconds after detecting the disconnect. If that expires, join again
with the code.

Use **Leave party** to leave on one screen. If the host leaves, another
eligible screen takes over. With no eligible replacement, the party ends.
The host can also choose **End for everyone** to pause all screens. To watch
another title together, start a new party. A party closes after 24 hours or
when the server restarts.

## What’s the default server port?

`3000` (HTTP). Configure via `SERVER_PORT` (and `SERVER_HOST`) in `.env`. See [Configuration](/operator/configuration/) for more.

## Where do I configure environment variables?

`.env`. Generate or refresh it with `just config` or `just start`. A reference lives at `.env.example`.

## Why is compilation failing with hundreds of sqlx errors?

As the errors describe, sqlx needs a database connection during compilation in order to validate queries.
To bypass this requirement using cached queries, include `SQLX_OFFLINE` in your environment.
For example, run `export SQLX_OFFLINE=true` to add to your current session or ensure the variable is set in `.env`.

> Note: `SQLX_OFFLINE=true` is automatically included in `.env` during initial configuration.

## How do I adjust server logging verbosity?

Use `--rust-log` when starting the stack, e.g.:

```bash
just start --rust-log 'sqlx=trace,ferrex=debug'
```

Or set `RUST_LOG` in `.env`.

## Is there a quick way to try Ferrex without real media?

Yes. Use the feature‑gated Demo Mode to seed a disposable library. See [Demo mode](/operator/demo-mode/) for enabling flags and env.

## How do I record and run UI tests?

The player ships with a tester overlay and a headless emulator. See [UI testing workflow](/developer/ui-testing-workflow/) for the full workflow.

## Where can I report issues or check known issues?

Use GitHub Issues. For transient caveats and ongoing problems, check open issues with relevant labels (e.g., `bug`, `known-issues`).
