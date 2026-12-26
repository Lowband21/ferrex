---
title: "FAQ"
description: "Common Ferrex platform, playback, configuration, SQLx, demo, and UI-testing questions."
sidebar:
  order: 6
---

> **Drift-prevention:** This Starlight page is the canonical docs-site version. The legacy `docs/*.md` path now points here instead of carrying a second copy.

Common questions about platforms, playback, and workflows.

## Do I need to install a video player?

No. **Play**, **Resume** and **Start over** use the copy of mpv embedded in Ferrex. The app sends your watch progress to the server. You can resume from the saved position on another device.

## Where does desktop playback work?

- On Linux, playback on Wayland or X11 requires an AMD GPU using Mesa’s RADV Vulkan driver. HDR output requires Wayland and a compatible display and compositor.
- On Apple silicon, Ferrex includes MoltenVK. PQ and HLG titles use the active screen’s extended range when available. On SDR displays Ferrex tone maps them to SDR.
- The Windows Vulkan renderer is in development.

If playback cannot start, Ferrex shows the error in the player. Check that you are running a packaged build and that Vulkan is available. Installing a separate mpv executable does not change the renderer.

## How do I play on another device?

Open **Devices** to see the screens signed in to your account on this
server. Start a movie or episode, then choose an action beside a device.

| Action | What happens |
| --- | --- |
| **Add** | The new screen joins you at the current scene. Both screens play together. |
| **Move** | Playback continues on the destination and stops on the selected screen. Other screens keep playing. |
| **Remove** | The named screen stops watching. The others continue. |

If several screens are watching together, use **Select** to choose which
one to move. Look for **Selected** beside its name before you choose **Move**.
If a destination is already playing something, Ferrex asks before replacing it.

| Platform | Where to open Devices |
| --- | --- |
| Desktop or TV mode | Use the cast icon in the header or player controls. |
| Android phone | Choose **Devices** in the navigation drawer or open **Now Playing** in the player. |
| Android TV | Choose **Devices** in the sidebar or the cast icon in the player. |
| iPhone | Use the screen icon at the top of the app or in the player. |

Only available actions appear. For example, a channel can move with its
lineup. To watch a channel together, choose it from a party’s **Queue**.
To start watching on an iPhone, open **Devices** on the phone and choose
the action there. If a screen is offline, open Ferrex on it and check that
it’s signed in to the same account. Older clients may need an update.

## How do I invite someone to watch with me?

Open **Devices** and choose **Watch party**. Guests sign in to the same
Ferrex server with their own accounts. A party can have up to ten screens.
Each screen needs access to the same copy of the movie or episode. The
**User** role includes the required permissions. For custom roles, grant
`media:stream` with `sync:create` for hosts and `sync:join` for viewers.

1. Choose **Start a party** while browsing. To share something you’re already
   watching, choose **Start a party here** in the player. Playback pauses at
   that scene while people join. If you’re already watching together, open
   **People** to find the invitation code.
2. On a guest’s screen, open **Watch party** and enter the host’s
   six-character code. A TV remote can enter all six characters. A late
   arrival catches up automatically.
3. Use **People** to see who’s watching and change hosts. Choose
   **Play for all** to resume, or open **Queue** to pick a new title.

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
| Back or close the player | Everyone else keeps watching. When all screens are browsing, playback pauses. Choose **Watch here** or **Return to playback** to catch up, or browse until the next title opens. |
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

## Why are films behind symbolic links missing?

Ferrex does not follow symbolic links, because one could show somebody files of a library that they may not see. **Review** lists every folder with links to videos or to other folders. Add the folder with the real files to the library, or use hard links.

## What’s the default server port?

`3000` (HTTP). In a container, change the port on the left of the mapping, such as `8080:3000`. On NixOS, set `services.ferrex.port`. Elsewhere, change **Port** on the page **Network** of [the console](/operator/console/).

A server that runs from source reads `SERVER_PORT` and `SERVER_HOST` from `.env`. See [Configuration](/operator/configuration/) for more.

## Where do I configure environment variables?

A server that you installed needs none, because you change its settings in [the console](/operator/console/). In a container, every setting also has [a variable of its own](/operator/settings/), which the console then shows but cannot change.

A server that runs from source reads `.env`. Generate or refresh it with `just config` or `just start`. A reference lives at `.env.example`.

## Why is compilation failing with hundreds of sqlx errors?

As the errors describe, sqlx needs a database connection during compilation in order to validate queries.
To bypass this requirement using cached queries, include `SQLX_OFFLINE` in your environment.
For example, run `export SQLX_OFFLINE=true` to add to your current session or ensure the variable is set in `.env`.

> Note: `SQLX_OFFLINE=true` is automatically included in `.env` during initial configuration.

## How do I adjust server logging verbosity?

In the console, open **All settings** and choose **Detail** under **Log**. It counts at once.

For a server that runs from source, use `--rust-log` when starting the stack, e.g.:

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
