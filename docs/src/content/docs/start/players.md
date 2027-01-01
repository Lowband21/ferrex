---
title: Choose a Ferrex player
description: Check desktop graphics requirements, Android versions, iPhone support and LG TV requirements before connecting to your server.
sidebar:
  order: 2
  label: Players and platforms
---

Ferrex is in active development. Check the assets attached to the [release you use](https://github.com/Lowband21/ferrex/releases). The repository includes builds for more platforms than a given release may offer.

## Desktop

Packaged players include mpv. Installing a separate video player won't enable playback in a build that lacks the renderer.

| System | What you need |
| --- | --- |
| Linux | AMD graphics with Mesa RADV, Vulkan 1.3 and access to the GPU's render device. Wayland can display HDR with a compatible compositor and screen. X11 uses SDR. |
| Windows x86-64 | The installer or the complete portable ZIP, with a Vulkan 1.3 driver from NVIDIA, AMD or Intel. Keep the bundled DLLs beside the player. |
| macOS | An Apple silicon Mac. The app includes MoltenVK and adapts HDR video to the active screen. |

These requirements apply to **the computer playing the video**. The [server's conversion hardware](/operator/conversion/) can be different.

From a checkout with Nix on Linux or Apple silicon, run the packaged player with `nix run .#ferrex-player`. If you have a Linux Flatpak bundle, run these commands in the download folder with the bundle's filename.

```sh
flatpak install --user ./ferrex-player.flatpak
flatpak run io.github.lowband21.FerrexPlayer
```

If browsing works but the renderer cannot start, check the package and graphics driver first. A plain Cargo build can display the interface without video. See [desktop build notes](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-player/README.md).

## Phone and TV

- **Android 9 or later** has separate builds for phones and Android TV. Choose the TV build for remote navigation. You can [set up a TV with your phone](/start/#set-up-android-tv).
- **LG C6H with webOS 26** uses the native [LG TV player](/start/lg-tv/). Install through Homebrew Channel and sign in with a phone.
- **iPhone** requires iOS 17 or later and a signed build. The [Apple client guide](https://github.com/Lowband21/ferrex/blob/main/mobile/ios/README.md) covers building and testing from source.

For Android build instructions see the [Android client guide](https://github.com/Lowband21/ferrex/blob/main/mobile/android/README.md). Once installed, [connect to your server](/start/).

## Colors and background

In the desktop app, open **Settings → Appearance**. Pick one color and what goes with it, and the surfaces, buttons and lines follow. Choose the background there as well.

The choice belongs to your account on this server. Ferrex on your phone and TV takes it over within seconds, and the [server console](/operator/console/) in a browser within a minute. Other accounts keep their own.
