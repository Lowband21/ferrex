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

## How does playback work on macOS and Windows?

The Apple silicon app includes libmpv and MoltenVK. Video stays under the controls in the Ferrex window. PQ and HLG titles use the active screen's extended dynamic range when available. On SDR displays Ferrex tone maps them to SDR. If the embedded renderer cannot start, Ferrex displays a playback error. Installing a separate copy of mpv will not fix this error.

Windows supports the cross‑platform backend and the “Open with MPV” hand‑off.

## How does MPV hand‑off preserve position and status?

The player communicates with mpv via IPC (Unix) or a named pipe (Windows) and keeps watch state synchronized with the server. You can override the mpv path on Windows using `FERREX_MPV_PATH` if auto‑detection fails.

## How do we watch together on different screens?

Sign in to the same Ferrex server on each screen. You can use separate accounts
or the same account on several devices. Up to ten screens can join. Each
screen needs access to the same copy of the movie or episode. The **User**
role includes the required permissions. For custom roles, grant `media:read`
and `media:stream` with `sync:create` for hosts and `sync:join` for viewers.

1. Open **Watch party** while browsing and choose **Start a party**. To share
   a movie or episode you’re already watching, choose **Start a party here**
   in the player. Playback pauses at that scene while people join.
2. On another screen, open **Watch party**. Pick the room under **On your
   devices** or enter the host’s six-character code. A late arrival catches
   up automatically.
3. Use **People** to share the code, see who’s watching and change hosts.
   Choose **Play for all** to resume, or open **Queue** to pick a new title.

| Device | Where to find Watch party |
| --- | --- |
| Desktop or TV mode | Open Now Playing from the cast icon, or Devices in the player. |
| Android phone | Open the navigation drawer or Now Playing in the player. |
| Android TV | Use the sidebar or the people icon in the player. The remote can enter all six characters. |
| iPhone | Use the people icon at the top of the main screen or player. |

Everyone can play, pause and seek until the host chooses **Switch to host only**.
Audio tracks, subtitles and volume are personal. People in the party see your
display name, the type of screen and its playback status. Share the code only
with people you want to invite.

## How do we keep watching together?

Open **Queue** and choose **Find a title** or **Channels**. Anyone can add
a movie, episode or channel. The queue holds 32 entries. The host can move
or remove an entry, or choose **Play for everyone** to start it immediately.
When a title finishes, the next one starts automatically. An empty queue
leaves the party open. If a title can’t play on every screen, check access
or pick another title.

A channel plays its own lineup before the rest of the queue. The party uses
a copy of the channel’s current schedule. A personal channel includes the
current turn and its available forecast. The channel owner needs to stay
in the party. The personal channel keeps its own position.

| Action | What happens |
| --- | --- |
| Back or close the player | Everyone else keeps watching. When all screens are browsing, playback pauses. Choose **Return to playback** to catch up, or browse until the next title opens. |
| **Stop for everyone** | The host stops playback on all screens. The party, code and queue stay ready. |
| **Leave party** | Only this screen leaves. If the host leaves, another eligible screen takes over. Without one, the party ends. |
| **End for everyone** | The host pauses all screens and closes the party. |

Each account keeps its own watch history. Two screens on one account
finishing the same title together count as one viewing. Playing it again
in the same party can earn another viewing.

A party closes after 24 hours or a server restart. If you see only
**Start a party here**, check that the server and clients have the update
for continuous parties. Rooms created with older clients cover a single title.

## What if one screen falls behind?

When you join or start another title, the player may pause briefly to get
in sync. If one screen buffers, the others keep playing. *Best effort* means
the player can’t confirm a close match to the party clock. Once playback is
steady again, it gradually adjusts speed or skips ahead if it fell far behind.
Choose **Resync here** to request a fresh alignment on that screen.

If a screen loses its connection to the party, it can keep playing as long
as it has video. The server saves its seat for 30 seconds after detecting the
disconnect. If the seat expires, join again with the code.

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
