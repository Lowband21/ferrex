# Ferrex Player

The desktop executable combines an Iced interface and embedded mpv playback. For an installed app, see [platform requirements](https://docs.ferrexmedia.org/start/players/) and [connect to a server](https://docs.ferrexmedia.org/start/).

## Build and run

From the repository root on Linux or Apple silicon, `nix run .#ferrex-player` runs the packaged player with its native renderer. For Linux development use the player shell.

```sh
nix develop .#ferrex-player
just check-player-native
just run-player
```

The [Cargo wrapper](../../scripts/dev/player-cargo.py) selects the patched dependencies and `mpv-vulkan-composited` feature. A plain `cargo check --locked -p ferrex-player` checks the interface without linking mpv. Installing a system player won't add video to that build.

## What to test

- For UI and app changes, [capture a preset or replay a flow](https://docs.ferrexmedia.org/developer/ui-testing-workflow/). Recordings live in [the app tests](../ferrex-player-app/tests/ui/).
- For state and playback changes, run `just test-playback` and the tests of the affected crate. Follow the [dependency checks](https://docs.ferrexmedia.org/developer/player-dependency-boundaries/#check-a-change).
- For renderer changes, verify playback, seeking, controls, resizing and opening another file in the same window on the target platform.

## Native playback

### Linux

The Nix and [Flatpak](https://docs.ferrexmedia.org/release/flathub-submission/) packages require AMD graphics using Mesa RADV, Vulkan 1.3 and access to the matching DRM render node. Wayland HDR depends on the display and compositor. X11 uses SDR with tone mapping for HDR video.

On an unsupported machine, exercise the in-app error by setting `FERREX_MPV_VULKAN_SMOKE_MEDIA` to an absolute video path and `FERREX_MPV_VULKAN_SMOKE_EXPECT_UNAVAILABLE=1` before launching the composited build. The check expects no active session.

### macOS

Apple silicon builds bundle the Vulkan loader, MoltenVK and patched libmpv. VideoToolbox decodes supported formats. PQ and HLG output depends on the current screen's extended range. Use `FERREX_FORCE_SDR=1` to check tone mapping on an HDR display.

The `ferrex-player-macos-smoke` and `ferrex-player-macos-zip-smoke` Nix packages test the app and portable archive on an active Mac desktop with a temporary profile. Use `--auto` for display selection and `--resize-burst` for rapid resize checks. See the [package definitions](../../flake.nix) for renderer and HDR checks.

### Windows

On x86-64 Linux, `nix build .#ferrex-player-windows` cross-compiles the x86-64 ZIP and installer. Test the complete package with a supported Vulkan driver. Keep all bundled DLLs with the executable. See [the cross-build](../../nix/windows/) and [Windows test tooling](../../scripts/qa/windows_vm.py).
