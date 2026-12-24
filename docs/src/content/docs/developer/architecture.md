---
title: "Architecture"
description: "Component map for the Ferrex Rust server, desktop player, core crates, embedded mpv, and UI stack."
sidebar:
  order: 2
---

> **Drift-prevention:** This Starlight page is the canonical docs-site version. The legacy `docs/*.md` path now points here instead of carrying a second copy.

This document gives a bird’s‑eye view of Ferrex’s components and how they fit together. It complements the top‑level README and links out to deeper docs where relevant.

## Workspace Layout

Ferrex is a Rust workspace with these primary crates:

- `ferrex-server` – HTTP/WS API, scanning/orchestration, persistence (Axum + Postgres + Redis).
- `ferrex-player` – Desktop client binary/facade that keeps the installed `ferrex-player` command name and historical imports.
- `ferrex-player-app` – Desktop application shell (bootstrap/config, state composition, root update/view/subscription wiring, Iced daemon/application construction, presets, and runtime hooks).
- `ferrex-player-ui` – Desktop UI/presentation crate (Iced views/widgets, Iced subscription/task adapters, design tokens, shader widgets/WGSL assets, and 10-foot surfaces).
- `ferrex-player-api` – Player-facing API adapters, service traits, and DTO re-exports used by desktop and future clients.
- `ferrex-player-auth`, `ferrex-player-repository`, `ferrex-player-library`, `ferrex-player-media`, `ferrex-player-metadata`, `ferrex-player-search`, `ferrex-player-settings`, and `ferrex-player-user-admin` – Extracted player data/domain crates. These crates avoid UI and playback runtime code (settings only shares `iced_core` color/point DTOs) and expose dependency-light state machines, selectors, streams, or contracts for the UI crate to adapt.
- `ferrex-player-playback` owns the embedded playback session, controls and overlay helpers. `ferrex-player-mpv` wraps libmpv.
- `ferrex-player-foundation` – Dependency-light player primitives and contracts that must not depend on UI/video/domain crates.
- `ferrex-core` – Shared domain types, services, and orchestration runtime.
- `ferrex-api-types` – Serde wire types of the HTTP API (routes, request/response DTOs, query expressions), shared by the server and its clients and re-exported by `ferrex-core`.
- `ferrex-model` – Shared data models and DTOs.
- `ferrex-contracts` – API contracts and schema glue.

Related docs:
- Scan/orchestration runtime details: [scanner orchestration runtime README](https://github.com/Lowband21/ferrex/blob/dev/crates/ferrex-core/src/domain/scan/orchestration/runtime/README.md)
- Phase 1 backend intelligence foundation: [Phase 1 intelligence foundation](/developer/intelligence-foundation/)
- Player specifics and platform notes: [ferrex-player README](https://github.com/Lowband21/ferrex/blob/dev/crates/ferrex-player/README.md)
- Player crate dependency boundaries: [Player dependency boundaries](/developer/player-dependency-boundaries/)
- Demo mode: [Demo mode](/operator/demo-mode/)
- UI testing workflow: [UI testing workflow](/developer/ui-testing-workflow/)

Crate-boundary and baseline validation commands:

```bash
./scripts/check-player-crate-boundaries.sh
./scripts/check-native-mpv-boundaries.sh
cargo check --locked -p ferrex-player
cargo fmt --all --check
nix develop .#ferrex-player --command cargo check --workspace --all-targets

# The ferrex-core lib suite includes #[sqlx::test] cases that need DATABASE_URL.
# Use the disposable SQLx database's admin URL: sqlx::test creates a database per test.
nix develop .#ferrex-player --command ./scripts/dev/sqlx-db.sh start
set -a; source .env.sqlx; set +a
nix develop .#ferrex-player --command env SQLX_OFFLINE=true DATABASE_URL="$DATABASE_URL_ADMIN" cargo test -p ferrex-core --lib
```

## High‑Level Diagram

```
   +------------------------+            HTTP/WS             +------------------------+
   |     ferrex-player      |   <----------------------->    |     ferrex-server      |
   | (app shell + Iced UI)  |                                |   (Axum + Postgres)    |
   |                        |  watch stat, metadata, images  |                        |
   +-----------+------------+                                +------+----------+------+
               |                                                    |          |
       Embedded libmpv                                          Postgres     Redis
               |                                                 (state)  (rate limits)
      Vulkan + Iced controls
         Ferrex window
```

## Components

### Server (`ferrex-server`)
- Frameworks: Axum (HTTP/WS), SQLx (Postgres), Redis.
- Responsibilities:
  - Scan and index libraries, fetch metadata/artwork, derive and cache image variants.
  - Expose REST/WS endpoints for authentication, library content, watch progress/events.
  - Orchestrate background jobs (scan, analyze, enrich, index) with durable leases and retries.
  - Maintain bounded backend intelligence read models, artifact summaries, and run/tool-call audit surfaces for future LLM features without invoking model providers.
- Orchestration runtime:
  - Worker pools per JobKind; jobs leased with TTL and renewed pre‑expiry.
  - Expired leases are resurrected by housekeeping.
  - Queue invariants: `state = 'ready'` and `available_at <= NOW()` gate eligibility; partial unique index on `dedupe_key` enforces de‑dup across relevant states.
  - See `crates/ferrex-core/src/domain/scan/orchestration/runtime/README.md` for specifics.

### Player (`ferrex-player` + `ferrex-player-app` + `ferrex-player-ui`)
- Binary/facade: `ferrex-player` keeps the installed command name and historical `ferrex_player::*` imports by delegating to `ferrex-player-app`.
- App shell: `ferrex-player-app` owns runtime bootstrap/config, state/domain composition, cross-domain routing surfaces, root update/view/subscription wiring, Iced daemon/application construction, presets, and logger/profiling hooks.
- UI/presentation: `ferrex-player-ui` owns the Iced views/widgets, Iced task/subscription adapters, design tokens, shader widgets, WGSL assets, and 10-foot surfaces.
- Data/API crates: `ferrex-player-auth`, `ferrex-player-repository`, `ferrex-player-library`, `ferrex-player-media`, `ferrex-player-metadata`, `ferrex-player-search`, `ferrex-player-settings`, `ferrex-player-user-admin`, and `ferrex-player-api` own player data-domain behavior and service contracts without pulling in UI and playback runtime code; settings only shares `iced_core` color/point DTOs. Async work crosses this boundary through `ferrex-player-foundation` domain tasks or dependency-light streams that the UI crate wraps.
- `ferrex-player-playback` coordinates the embedded mpv session and exposes its state and commands to the UI. The app owns the Vulkan device, window and Iced compositor.
- Focus: smooth, low‑latency poster grids and animated navigation.

### Core (`ferrex-core`)
- Domain types and services shared across server and player.
- Orchestration runtime primitives (QueueService, EventBus, leases, and backoff).
- Long‑term: candidate surface for FFI (Swift/Kotlin) bindings.

### Embedded playback

`ferrex-player-mpv` owns libmpv handles, events and the Vulkan render context.
Video and controls share a Vulkan surface on Wayland and X11. On Apple silicon
the player uses MoltenVK. Windows support is in development. The X11 surface
uses SDR. On displays that report color capabilities, the player can switch
from HDR to SDR within a session. Renderer failures go to the active session.

Nix and Flatpak enable `mpv-vulkan-composited` and apply the Iced compositor
patch. The default Rust check exercises playback logic without linking libmpv.

## Data & Messaging
- Transport: HTTP/WS between player and server; opaque access/refresh tokens (no JWT) returned on password login.
- Ferrex reports watch progress from the active playback session to the server.
- Caching: image variants and derived assets live under `cache/` on the server side.

## Security & Deployment Notes
- Active development: do not expose the server directly to the public Internet yet; prefer internal networks or a reverse proxy.
- For remote access, consider the Tailscale sidecar in `docker-compose.tailscale.yml`.
- See the [project security policy](/reference/project-policies/#security-policy) for the project security policy.
