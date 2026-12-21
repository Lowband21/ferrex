# Ferrex Player

Ferrex plays video in its desktop window using embedded mpv and Vulkan.

Status: pre-alpha. Expect breaking changes.

Implementation note: the runtime application shell lives in the
`ferrex-player-app` workspace crate and the UI implementation lives in
`ferrex-player-ui`; this package keeps the installed binary name and
compatibility facade.

## Crate graph

Runtime dependencies flow downward from the facade and app shell into the UI
crate, then into dependency-light player data/API crates:

```text
ferrex-player -> ferrex-player-app -> ferrex-player-ui
  -> ferrex-player-auth / ferrex-player-repository / ferrex-player-library
  -> ferrex-player-media / ferrex-player-metadata / ferrex-player-playback
  -> ferrex-player-search / ferrex-player-settings / ferrex-player-user-admin
  -> ferrex-player-api / ferrex-player-foundation
```

The app hosts the Vulkan compositor and the UI presents playback controls.
`ferrex-player-playback` owns each session and `ferrex-player-mpv` isolates
the libmpv API. The data crates remain independent of video and UI runtimes.
See [Player dependency boundaries](https://ferrexmedia.org/developer/player-dependency-boundaries/)
for the guard policy and intentional compatibility shims.

## Build prerequisites

Use `nix run .#ferrex-player` for playback on Linux or Apple silicon.
On Linux, `nix develop` (also `nix develop .#ferrex-player`) provides the
development shell. The lighter `nix develop .#server` is for backend work.

`cargo check --locked -p ferrex-player` validates the desktop UI and session
logic without linking a video library. This configuration also supports
headless screenshots. It reports an unavailable renderer if asked to play.
See the [CI package list](../../.github/workflows/ci.yml) for native build
prerequisites. The workspace requires Rust 1.91 or later.

For quick playback changes, run `just test-playback`. This runs the session,
channel, input and transition tests without compiling the windowing or GPU
stack. Use `cargo test --locked -p ferrex-player-playback` to include the UI.

Playable packages enable `mpv-vulkan-composited` with Ferrex’s Iced
compositor patch and LGPL libmpv with Vulkan render API 2.6. The `mpv`
feature alone enables library linkage for development and probes.

## Running

Start the server stack:

```bash
just start
```

Run the packaged player from the repository root. For Linux development inside `nix develop`, `just check-player-native` checks the renderer and `just run-player` launches the working tree. Both apply the display patches to private copies under the Cargo target directory.

```bash
nix run .#ferrex-player
```

The player connects to `FERREX_SERVER_URL` (defaults to `http://localhost:3000`).

## Headless screenshots

Capture a preset UI state to a PNG and JSON sidecar without opening a desktop
window:

```bash
ferrex-player screenshot \
  --preset FirstRunAuth \
  --viewport 1440x900 \
  --scale-factor 1 \
  --mode Immediate \
  --settle-ms 200 \
  --output ./artifacts/first-run.png
```

Run `ferrex-player screenshot list` to print deterministic scenario names and
short descriptions. The command supports `--ice <PATH>` to replay an existing
`.ice` script before capture. When `.ice` metadata includes `preset`, `viewport`,
or `mode`, explicit CLI values must match it. If headless renderer initialization
fails, the command exits non-zero with suggested `WGPU_BACKEND`,
`WGPU_ADAPTER_NAME`, and software rendering environment variables.

### Theater Plate visual QA matrix

The screenshot harness includes deterministic Theater Plate detail presets for
balanced, bright, busy/text-like, low-detail, missing-backdrop, compact/tall, and
10-foot review. Write captures under `target/` only; PNG baselines are not
committed. For before/after review, run the same command set with `before/` and
`after/` output directories.

```bash
mkdir -p target/theater-plate-visual-qa/before target/theater-plate-visual-qa/after

nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateGood --viewport 1280x720 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/desktop-good-1280x720.png
nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateGood --viewport 1440x900 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/desktop-good-1440x900.png
nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateGood --viewport 1920x1080 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/desktop-good-1920x1080.png

nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateCompact --viewport 390x844 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/compact-390x844.png
nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateCompact --viewport 900x1600 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/tall-900x1600.png

nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateTenFoot --viewport 1280x720 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/tenfoot-1280x720.png
nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateTenFoot --viewport 1920x1080 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/tenfoot-1920x1080.png

nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateBright --viewport 1440x900 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/bright-1440x900.png
nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateBusyText --viewport 1440x900 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/busy-text-1440x900.png
nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateLowDetail --viewport 1440x900 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/low-detail-1440x900.png
nix develop .#ferrex-player --command env cargo run -p ferrex-player -- screenshot --preset TheaterPlateMissingBackdrop --viewport 1440x900 --scale-factor 1 --mode Immediate --settle-ms 200 --output target/theater-plate-visual-qa/after/missing-backdrop-1440x900.png
```

Reject a Theater Plate visual review if any capture looks like raw wallpaper,
shows a hard plate edge, makes title/metadata/action text unreadable, or leaves a
stale poster-depth artifact in the missing-backdrop fixture. If the renderer is
unavailable, record the command output and skip reason in the review packet.

## Validation commands

Use these commands after player crate graph or UI/app changes:

```bash
./scripts/check-player-crate-boundaries.sh
./scripts/check-native-mpv-boundaries.sh
cargo test --locked -p ferrex-player-playback
cargo fmt --all --check
nix develop --command env cargo check --workspace --all-targets
cargo test -p ferrex-player-app --test ui_end_to_end

# The ferrex-core lib suite includes #[sqlx::test] cases that need DATABASE_URL.
# Use the disposable SQLx database's admin URL: sqlx::test creates a database per test.
nix develop --command ./scripts/dev/sqlx-db.sh start
set -a; source .env.sqlx; set +a
nix develop --command env SQLX_OFFLINE=true DATABASE_URL="$DATABASE_URL_ADMIN" cargo test -p ferrex-core --lib
```

For focused extracted-domain checks, run the changed player crates directly, for
example:

```bash
cargo test -p ferrex-player-repository -p ferrex-player-library \
  -p ferrex-player-media -p ferrex-player-search -p ferrex-player-settings \
  -p ferrex-player-user-admin
```

## Linux playback

The Nix and Flatpak packages use embedded mpv on Vulkan. Linux playback
currently requires Wayland, an AMD GPU using Mesa’s RADV driver, Vulkan 1.3
and access to the matching DRM render node. The player renders video and
Iced controls into the same window. Output depends on the display and compositor.
SDR tone mapping keeps the same playback session when HDR is unavailable.
An X11-only session cannot start playback with these packages.

To exercise the error screen on a machine without a supported GPU, set
`FERREX_MPV_VULKAN_SMOKE_MEDIA` to an absolute path to a local video
and `FERREX_MPV_VULKAN_SMOKE_EXPECT_UNAVAILABLE=1` before running the
composited build. The check opens the video once and requires an in-app
error with no active session.

## macOS playback

On Apple silicon the Nix app and portable zip use the same embedded renderer.
The app supplies the Vulkan loader, MoltenVK driver and the patched LGPL
libmpv with render API 2.6. Iced composites the controls over video in the
Ferrex window. The in-process renderer ignores user mpv configuration.
VideoToolbox decodes supported video with copy-back. Direct Metal plane
imports failed Vulkan image validation on the M2 Pro. Rendering and overlay
composition stay on the same GPU device. When the swapchain has a matching
BGRA sRGB view, Iced draws controls directly over the video without allocating
an additional full-window UI texture as the window changes size.

For PQ and HLG content the player samples the window's current screen. It
uses extended linear sRGB on an RGBA16F surface when the display has EDR
headroom. SDR white stays at 1.0 in scRGB and the peak follows current
headroom, bounded by the display's potential. Titles are tone mapped to
SDR when extended range is unavailable. Set `FERREX_FORCE_SDR=1` to keep
SDR output on an EDR display.

A missing device or failed render context shows a playback error in Ferrex.
The Mac app does not launch an external player or allocate a controls window.

The `ferrex-moltenvk-import` derivation checks the device import and the
Metal layer's switch between extended range and SDR without opening a window.
The Darwin Vulkan and HDR test packages run on the Mac builder. Their GPU
check draws Iced over a known FP16 frame and reads back the result.

The `ferrex-player-macos-smoke` and `ferrex-player-macos-zip-smoke`
packages provide interactive checks for the Nix app and portable archive.
Each requires an active Mac desktop and opens local fixtures with a temporary
profile. The smoke run checks validation output, presentation, seeking,
resizing, fullscreen transitions, repeated opens and HDR-to-SDR mapping.
Pass `--auto` to check automatic display selection, including the measured
headroom and final surface values for both HDR test clips. Pass
`--resize-burst` to request 30 sizes at 60 Hz during the H.264 run. The
report counts intermediate frames and times reconfiguration through the
first video presentation at each size. It excludes panel scanout.
A final launch with GPU drivers hidden from the Vulkan loader checks that
playback fails visibly in the same Ferrex window.
It does not install the app or change the active profile.

## Windows playback

The embedded Vulkan renderer is in development. Windows builds report when
the renderer is unavailable. For cross-compilation and the independent GPU
probes, see [Windows validation](../../docs/windows-validation.md).

## Linux Flatpak

When distributed as a Flatpak bundle:

```bash
flatpak install --user ./ferrex-player*.flatpak
flatpak run io.github.lowband21.FerrexPlayer
```
