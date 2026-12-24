<div align="center">

# Ferrex

<p><em>Native media server and desktop player with embedded mpv and low-latency browsing.</em></p>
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
Ferrex pairs a self-hosted Rust media server with a native desktop player. Browse your library, play a title and resume it on another device.

- Feels local, because it is: batched rendering of custom UI primitives keeps latency spikes in check as you fling through high‑DPI posters.
- Embedded mpv renders video in the Ferrex window. The controls, subtitles and watch progress stay with the current session.

Status: pre-alpha (0.1.0-alpha). Expect rapid changes while core surfaces continue to stabilize.

## Why it exists

Existing home media tools are flexible but often not fast in the ways that feel satisfying and enjoyable to use. Ferrex is an experiment in interactive performance as a first class feature.

## Who it’s for

Ferrex is for people who host their own libraries and want responsive browsing and playback in one desktop app.

## Highlights

- [Personal channels and lineups](https://ferrexmedia.org/start/channels/) for following shows, mixing series and planning movie nights.
- Responsive UI across sorting, filtering, and searching large libraries.
- Animated poster grids that stream in as fast as your GPU can swallow textures.
- Keyboard driven and animated UI navigation/scrolling.
- Vulkan playback on Linux with AMD RADV under Wayland or X11, and on Apple silicon via MoltenVK.
- Watch progress and resume positions synchronized with your server.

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

The server converts films that a device cannot play. To let it use Intel, AMD or NVIDIA graphics, see [Converting films](https://ferrexmedia.org/operator/conversion/).

Unraid note: see the [Unraid deployment notes](https://ferrexmedia.org/operator/unraid/) for recommended paths and `PUID`/`PGID` support.

### Development (build from source)

Run `just test-playback` for fast session and input tests without a GPU or native player libraries. Use `cargo check --locked -p ferrex-player` to include the desktop UI. In the Linux development shell, `just check-player-native` also checks the embedded renderer. See the [player build notes](crates/ferrex-player/README.md#build-prerequisites).

For Linux development, `nix develop` and `nix develop .#ferrex-player` provide the same shell. Use `nix develop .#server` for server and core work. Without Nix, see the [CI package list](.github/workflows/ci.yml) for Rust validation dependencies.

Start the server stack with `just` or `ferrexctl`.

```bash
just start
# equivalent: ferrexctl stack up
```

### Start the player

The Linux and Apple silicon packages supply the patched Iced compositor and matching LGPL libmpv. To run local edits in the Linux development shell, use `just run-player`.

```bash
nix run .#ferrex-player
```

More options (profiles, logging, tailscale, host vs docker server): see [Configuration](https://ferrexmedia.org/operator/configuration/) and the [Contributing Guide](.github/CONTRIBUTING.md).

## Packaging and Release

Ferrex provides `ferrexctl` commands for packaging and release automation:

```bash
# Run preflight checks (fmt, clippy, tests, deny, audit)
ferrexctl package preflight --scope=workspace

# Create a release (builds binary, docker image, GitHub release)
ferrexctl package release-init 0.1.0-alpha --dry-run

# Inspect Windows development packaging in the windows-cross shell
ferrexctl package windows --dry-run

# Build Flatpak bundle
ferrexctl package flatpak
```

See `ferrexctl --help` for all packaging options.

## Platform Support

**Play** and **Resume** use embedded mpv. Ferrex reports a playback error in the app if the renderer cannot start. No separate player installation is required.

| Desktop | Embedded mpv support |
|---|---|
| Linux | Playback on Wayland or X11 requires an AMD GPU using Mesa’s RADV Vulkan driver. X11 output is SDR. |
| macOS on Apple silicon | The app includes MoltenVK and uses the active screen’s extended range when available. See [Mac playback](crates/ferrex-player/README.md#macos-playback). |
| Windows | Vulkan integration is in progress. [Cross-builds and VM checks](docs/windows-validation.md) are for development. |

## Security notes

Ferrex is under active development.

- Prefer running on an internal network, behind a reverse proxy, or via the Tailscale sidecar.
- Avoid exposing the server directly to the public Internet for now.

See [Security Policy](.github/SECURITY.md) for details.

## Architecture

See [Architecture](https://ferrexmedia.org/developer/architecture/) for the diagram and component responsibilities (server, player, core, embedded mpv, and UI stack).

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

Thanks to the Iced, mpv and Vulkan communities for the UI and video tools behind Ferrex.

Attribution: This product uses the TMDB API but is not endorsed or certified by TMDB. See [Trademarks](.github/TRADEMARKS.md).
