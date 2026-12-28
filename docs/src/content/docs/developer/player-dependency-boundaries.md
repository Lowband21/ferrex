---
title: Desktop player dependencies
description: Decide where player state, Iced widgets, API calls and native video integration belong.
sidebar:
  order: 3
  label: Player boundaries
---

Start with the [desktop crate map](/reference/rust-api/#desktop-player). Keep the code that decides how a feature behaves independent of its Iced controls and video backend.

## Where to make a change

| Change | Where it belongs |
| --- | --- |
| Startup, root state, tasks or subscriptions | `ferrex-player-app` |
| Player pages, image handles, themes, shaders or remote focus | `ferrex-player-ui` |
| Reusable Iced controls shared with the desktop console | `ferrex-player-kit`. Pass data and messages into the controls. The only workspace crate it may use is `ferrex-design`. |
| A color of the interface, or what a wallpaper looks like | `ferrex-design`, in `palette.rs` and `wallpaper.rs`. Pages read colors from `ferrex_player_kit::{tone, word}` each time they are built. |
| A server console action | Shared logic in `ferrex-console`, desktop rendering in `ferrex-player-console` and browser rendering in `ferrex-web` |
| A shared decision such as what to play next | `ferrex-presentation`. Supply time and inputs explicitly. Keep I/O in the host. |
| API transport, repository updates or feature state | `ferrex-player-api`, `ferrex-player-repository` or the relevant domain crate |
| A playback operation | `ferrex-player-playback`. Keep raw libmpv access in `ferrex-player-mpv`. |

For example, put a search state transition in `ferrex-player-search`. Test it there with plain Rust values. Let the UI turn an input event into a message and display the resulting state. Route work involving several domains through the app.

## Dependency rules

- Keep `ferrex-player-foundation` small. Shared primitives must work without Iced, playback libraries or Ferrex domain crates.
- API, authentication, repository, library, media, metadata, search and settings code must stay independent of UI and playback runtimes.
- Give a new surface, line or word a tone of the [palette](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-design/src/palette.rs), not a color of its own. All of them follow from one color that somebody picks, and the palette's tests keep them readable with every one. Fixed colors are for pictures and for what identifies a channel.
- Import types from the crate that owns them. Keep desktop application and UI dependencies out of lower layers.
- Keep the default player build usable without linking native mpv. Test the linked renderer in the [native build](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-player/README.md).

## Rules for playback

- Start a title with a `PlaybackMessage`, from every page and menu. They all lead to `start` in `playback_ui/update.rs`, which asks an open watch party, takes the screen from other devices and closes a running channel. A page that sends the player a title itself skips all three.
- Expect the local library to hold one episode of a series and nothing else, or not even that. It is empty again whenever Ferrex reads the libraries anew, for example after one was edited, also while something plays. `RepositoryError::NotLoaded` means that it can't tell yet, not that there are no more. `domains/library/series.rs` says how far a series is loaded and is the only place that loads one.
- Ask `activity` whether this screen plays alone, with a party, after another device or from a channel. Each of those keeps its own state, and none of them can answer for the whole screen.
- Give each new way to start an episode a row in `journeys.rs`. The test starts one on a player that was just launched and follows it to the last episode.

## Check a change

Run from the repository root in `nix develop .#ferrex-player`. The presentation check includes an Android target.

```sh
./scripts/check-player-crate-boundaries.sh
./scripts/check-native-mpv-boundaries.sh
cargo check --locked -p ferrex-player
cargo test --locked -p ferrex-player-ui --lib journeys::
just test-playback
just check-player-native
```

The [crate check](https://github.com/Lowband21/ferrex/blob/main/scripts/check-player-crate-boundaries.sh) inspects manifests, imports and dependency trees. The [mpv check](https://github.com/Lowband21/ferrex/blob/main/scripts/check-native-mpv-boundaries.sh) checks native bindings and headless playback. For a UI change, also [capture or replay the affected view](/developer/ui-testing-workflow/).
