<div align="center">

# Ferrex

<p><em>Native media server + desktop player focused on zero‑copy HDR on Wayland and low‑latency animated browsing.</em></p>
</div>

![player grid](https://media.lowband.me/images/grid_fallback.png)

<p align="center">
  <img alt="MSRV" src="https://img.shields.io/badge/MSRV-1.90%2B-orange?logo=rust&logoColor=white&style=flat" />
  <img alt="Rust edition" src="https://img.shields.io/badge/edition-2024-orange?logo=rust&logoColor=white&style=flat" />
  <a href="#license"><img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-informational?style=flat" /></a>
  <a href="https://ferrexmedia.org/"><img alt="Docs" src="https://img.shields.io/badge/docs-ferrexmedia.org-0078D4?style=flat" /></a>
  <a href="https://github.com/Lowband21/ferrex/actions/workflows/ci.yml">
    <img alt="CI" src="https://img.shields.io/github/actions/workflow/status/Lowband21/ferrex/ci.yml?branch=main&label=CI&logo=githubactions&style=flat" />
  </a>
  <a href="https://github.com/Lowband21/ferrex/graphs/commit-activity">
    <img alt="Commit activity" src="https://img.shields.io/github/commit-activity/m/Lowband21/ferrex?style=flat" />
  </a>
</p>

## What is Ferrex?
A Rust‑native media server and player focused on delivering a smooth and low latency experience with hardware‑accelerated playback. Ferrex isn’t a cloud service or web app—it’s a tightly integrated native server + desktop player optimized for high‑refresh UI, zero‑copy video, and smooth animated poster grids.

- Feels local, because it is: batched rendering of custom UI primitives keeps latency spikes in check as you fling through high‑DPI posters.
- Zero‑copy HDR on Wayland: a Wayland‑subsurface path uses current GStreamer stable HDR support to preserve metadata and avoid expensive copies.
- On Apple silicon, Ferrex draws video and playback controls together in its own window.

Status: pre-alpha (0.1.0-alpha). Expect rapid changes while core surfaces continue to stabilize.

## Why it exists

Existing home media tools are flexible but often not fast in the ways that feel satisfying and enjoyable to use. Ferrex is an experiment in interactive performance as a first class feature.

## Who it’s for

Self‑hosters and performance‑minded enthusiasts who value a fluid desktop experience and want to make use of their hardware efficiently—especially on Wayland, where full HDR zero‑copy playback relies on the GStreamer 1.28 stable series for correct HDR metadata passthrough (tested with **GStreamer 1.28.4**). On Apple silicon, Ferrex uses embedded libmpv with Vulkan through MoltenVK. The Windows player supports mpv hand‑off.

## Highlights

- [Personal channels and lineups](https://ferrexmedia.org/start/channels/) for following shows, mixing series and planning movie nights.
- Responsive UI across sorting, filtering, and searching large libraries.
- Animated poster grids that stream in as fast as your GPU can swallow textures.
- Keyboard driven and animated UI navigation/scrolling.
- Wayland HDR pipeline with a subsurface strategy tailored for native output.
- Watch status tracking for both embedded playback and supported mpv hand‑offs.

## Quickstart

### Docker/Podman

- Docker + Docker Compose
- `TMDB_API_KEY` (required for metadata; leave blank to disable)

1) Create `.env` from the template and set at least `MEDIA_ROOT`:

```bash
cp .env.example .env
${EDITOR:-nano} .env
```

Before the first start, also replace the `changeme_*` placeholders and choose an HTTPS mode. With the template values the server exits at startup:

- `AUTH_PASSWORD_PEPPER` and `AUTH_TOKEN_KEY`: random values of at least 32 characters, e.g. `openssl rand -hex 32`.
- `DATABASE_ADMIN_PASSWORD`, `DATABASE_APP_PASSWORD` and `FERREX_SETUP_TOKEN`: your own values. Postgres keeps the passwords from its first start, and Compose puts them into `postgresql://` URLs, so use URL-safe values such as hex. Compose builds the container's database URLs itself; update the `DATABASE_URL*` lines only for host-side tools.
- HTTPS: `ENFORCE_HTTPS` defaults to true outside dev mode, and the server will not start without TLS or a trusted proxy. Uncomment `ENFORCE_HTTPS=false` for plain HTTP on a LAN, set `TRUST_PROXY_HEADERS=true` behind a TLS reverse proxy, or point `TLS_CERT_PATH`/`TLS_KEY_PATH` at certificates mounted into the container.

From a source checkout, `just config` (`ferrexctl init`) can write `.env` with fresh secrets instead. It defaults to dev mode, so turn that off for a real deployment.

2) Start the stack (Postgres, Redis, Ferrex server):

```bash
docker compose up -d
```

Optional performance preset (huge pages + io_uring + larger Postgres buffers):

```bash
docker compose -f docker-compose.yml -f docker-compose.perf.yml up -d
```

Unraid note: see the [Unraid deployment notes](https://ferrexmedia.org/operator/unraid/) for recommended paths and `PUID`/`PGID` support.

### Development (build from source)

Nix users should start with the canonical, player-capable shell:

```bash
nix develop
# equivalent alias for existing workflows:
nix develop .#ferrex-player
```

Use the lean server/core shell when you only need backend crates and want to
skip GStreamer/GPU inputs:

```bash
nix develop .#server
```

Without Nix, install Rust stable 1.90+, just, and Linux GStreamer + FFmpeg
development headers (see the CI workflow for the current package list).

```bash
just start
# equivalent: ferrexctl stack up
```

### And the player:

```bash
just run-player-release
```

More options (profiles, logging, tailscale, host vs docker server): see [Configuration](https://ferrexmedia.org/operator/configuration/) and the [Contributing Guide](.github/CONTRIBUTING.md).

## Packaging and Release

Ferrex provides `ferrexctl` commands for packaging and release automation:

```bash
# Run preflight checks (fmt, clippy, tests, deny, audit)
ferrexctl package preflight --scope=workspace

# Create a release (builds binary, docker image, GitHub release)
ferrexctl package release-init 0.1.0-alpha --dry-run

# Package for Windows (cross-compilation with GStreamer bundling)
ferrexctl package windows --target=x86_64-pc-windows-gnu

# Build Flatpak bundle
ferrexctl package flatpak
```

See `ferrexctl --help` for all packaging options.

## Platform Support

- Linux / Wayland: primary target. Zero‑copy HDR pipeline via GStreamer 1.28 stable and Wayland subsurfaces.
  - Tested environment: Arch Linux (Hyprland WM). Please report results for GNOME/KDE/wlroots compositors.
  - Player specifics and platform notes: see [crates/ferrex-player/README.md](crates/ferrex-player/README.md).

- The macOS app includes its renderer and libmpv. See the [Mac playback notes](crates/ferrex-player/README.md#macos-playback).
- Windows supports the cross‑platform backend or "Open with MPV" from detail views.

### Compatibility

| Platform          | Playback path              | HDR passthrough | Zero‑copy | Status             |
|-------------------|----------------------------|-----------------|-----------|--------------------|
| Linux (Wayland)   | GStreamer + subsurface     | Yes (1.28.x)    | Yes       | Primary, supported |
| Linux (Xorg)      | Alt backend / mpv hand‑off | No              | No        | Works, less ideal  |
| Windows           | Alt backend / mpv hand‑off | No (today)      | No        | Experimental       |
| macOS (Apple silicon) | Embedded libmpv / MoltenVK | EDR or SDR tone mapping | No (VideoToolbox copy-back) | Experimental |

## Security notes

Ferrex is under active development.

- Prefer running on an internal network, behind a reverse proxy, or via the Tailscale sidecar.
- Avoid exposing the server directly to the public Internet for now.

See [Security Policy](.github/SECURITY.md) for details.

## Architecture

See [Architecture](https://ferrexmedia.org/developer/architecture/) for the diagram and component responsibilities (server, player, core, video backend, and UI stack).

## Configuration

See [Configuration](https://ferrexmedia.org/operator/configuration/) for options and workflows, and [`.env.example`](.env.example) for the authoritative reference of environment variables.

## FAQ

See the [FAQ](https://ferrexmedia.org/operator/faq/). Public documentation is built from the Starlight source under [`docs/src/content/docs/`](docs/src/content/docs/).

## Development

See the [Contributing Guide](.github/CONTRIBUTING.md) for local setup, commands, and contribution guidelines.

Dependency updates are handled by Dependabot weekly (Mon 04:00 UTC) across the Cargo workspace, GitHub Actions, and Dockerfiles in `docker/`. Updates are grouped to keep PR noise low—details in the Contributing Guide.

## Roadmap

See the [Changelog](CHANGELOG.md) for highlights and open issues/discussions for upcoming work.

## Contributing

Please read the [Contributing Guide](.github/CONTRIBUTING.md) and [Code of Conduct](.github/CODE_OF_CONDUCT.md) before opening PRs.

## License

Licensed under MIT OR Apache‑2.0.

## Acknowledgements

Standing on the shoulders of giants—especially the Iced and GStreamer communities, whose work makes native UI and high‑fidelity video possible.

Attribution: This product uses the TMDB API but is not endorsed or certified by TMDB. See [Trademarks](.github/TRADEMARKS.md).
