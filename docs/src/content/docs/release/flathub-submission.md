---
title: Flatpak builds and Flathub submission
description: Verify the Linux player bundle and prepare the sources and metadata for a separate Flathub submission.
sidebar:
  order: 3
  label: Flatpak and Flathub
---

The Linux app ID is `io.github.lowband21.FerrexPlayer`. To install a downloaded bundle, see [Choose a player](/start/players/#desktop).

## Check a release bundle

The [Flatpak workflow](https://github.com/Lowband21/ferrex/blob/main/.github/workflows/flatpak.yml) uses the [repository manifest](https://github.com/Lowband21/ferrex/blob/main/flatpak/io.github.lowband21.FerrexPlayer.yml). It builds `ferrex-player.flatpak`, checks the launcher and bundled libraries, and attaches a versioned bundle to a GitHub release on a `v*` tag.

Install the bundle in a test account. Launch it, connect to a test server and play a title. Check keyboard navigation, seek, audio and subtitles. Test HDR on a supported Wayland display and SDR on X11. Verify the actual package before linking to it.

## Prepare a Flathub submission

The repository manifest builds from the parent checkout, reads mpv patches from outside the manifest directory and fetches Cargo dependencies during the build. Copying the YAML alone leaves these inputs behind.

1. Check [Flathub's requirements](https://docs.flathub.org/docs/for-app-authors/requirements). Pin the release source, include the required patches, and supply the Cargo and Git dependencies as reproducible build inputs. Check that the build works without build-time network access.
2. Review the [desktop entry, icons and AppStream metadata](https://github.com/Lowband21/ferrex/tree/main/flatpak). Match the app ID, version, screenshots and license information to the release. Review runtime permissions for server access, audio and graphics.
3. Build, install and lint the prepared manifest and repository using [Flathub's submission guide](https://docs.flathub.org/docs/for-app-authors/submission). Repeat the playback checks on that build.
4. For a new app, follow the submission guide's pull request process. Add an install link to the user guide only after a published build is available.
