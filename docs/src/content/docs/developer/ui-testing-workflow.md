---
title: Test the player interface
description: Capture desktop and TV layouts, replay a recorded flow and diagnose renderer failures.
sidebar:
  order: 4
  label: UI tests
---

Use the screenshot command to render a known player state without signing in. Run it from the repository root in `nix develop .#ferrex-player`. The TV presets exercise the desktop player's TV layout. For the Android TV app, use the [Android project](https://github.com/Lowband21/ferrex/blob/main/mobile/android/README.md).

## Capture a screenshot

```sh
just screenshot-list
just screenshot-desktop-720
just screenshot-first-run-900
just screenshot-tv-1080
just screenshot-tv-800p
```

Each capture writes a PNG and a `.metadata.json` file under `target/ui-screenshots/`. The metadata records the preset, viewport, scale, mode and timing. Compare images captured with the same settings.

For a custom size, choose a name from `just screenshot-list`.

```sh
just screenshot --preset TenFootDetail --viewport 1920x1080 \
  --scale-factor 1 --mode Immediate --settle-ms 200 \
  --output target/ui-screenshots/detail.png
```

`--viewport` sets the logical layout. A scale factor of 2 doubles the output dimensions. `--text-scale 1.5` draws text and controls at 150%. Use `Immediate` for static states, or `Patient` for a flow that waits on UI events.

A capture starts with the default settings. It does not read or change the settings of your own player.

## Replay a recorded flow

```sh
just screenshot --ice crates/ferrex-player-app/tests/ui/register_admin.ice \
  --output target/ui-screenshots/after-registration.png
```

The [recordings](https://github.com/Lowband21/ferrex/tree/main/crates/ferrex-player-app/tests/ui) supply their own viewports, modes and optional presets. Explicit values must agree with the recording. Use `FERREX_SCREENSHOT_TRACE=1` for a trace if a replay stalls.

## Run tests

```sh
cargo test --locked -p ferrex-player-app --test ui_end_to_end
cargo test --locked -p ferrex-player-app --test screenshot_smoke -- --nocapture
```

The smoke test can skip capture when no graphics adapter is available. Check the output and open an actual PNG before treating the layout as verified. On Linux, try `WGPU_BACKEND=vulkan` with a working Vulkan driver. See [platform requirements](/start/players/) for native playback checks.

## Review a layout

If you changed colors, spacing or typography, [check the generated design tokens](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-design/README.md) before reviewing screenshots.

- Try a narrow window, a typical laptop and a wide screen. Check that long titles, localizations, missing artwork and empty lists leave the primary actions reachable.
- On a TV layout, move with directional keys, open a detail page and return. Check where focus lands and whether the selected row scrolls into view.
- Check playback controls with a real stream in the [native build](/developer/#run-the-desktop-player). A static capture cannot show dropped frames or changes in HDR output.
