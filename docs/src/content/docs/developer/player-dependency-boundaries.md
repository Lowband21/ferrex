---
title: "Player dependency boundaries"
description: "Allowed dependency direction, compatibility shims, and guard commands for the decomposed Ferrex desktop player crates."
sidebar:
  order: 3
---

> **Drift-prevention:** This Starlight page is the canonical docs-site version. The legacy `docs/*.md` path now points here instead of carrying a second copy.

Ferrex’s desktop player is split into a small app/facade layer, a UI/runtime
layer, data-domain crates, an API adapter crate, and dependency-light foundation
contracts. Imports must stay acyclic and point from product/runtime code toward
stable lower layers.

## Final crate graph

```text
ferrex-player (binary/facade)
  -> ferrex-player-app (desktop runtime shell)
    -> ferrex-player-ui (Iced views, widgets, subscriptions, presentation adapters)
      -> ferrex-player-kit (square Iced components, knows nothing about the app)
      -> ferrex-player-auth
      -> ferrex-player-repository
      -> ferrex-player-library
      -> ferrex-player-media
      -> ferrex-player-metadata
      -> ferrex-player-playback (embedded playback runtime)
        -> ferrex-player-mpv (libmpv bindings and Vulkan rendering)
      -> ferrex-player-search
      -> ferrex-player-settings
      -> ferrex-player-user-admin
      -> ferrex-player-api
        -> ferrex-player-foundation
```

Supporting crates may depend on `ferrex-player-foundation` and, when they own a
wire/data contract, on `ferrex-core`, `ferrex-model`, or `ferrex-contracts`.
Iced widgets stay in `ferrex-player-app`, `ferrex-player-ui`,
`ferrex-player-kit` and `ferrex-player-playback`, and tasks in all of them but
the kit. Only `ferrex-player-mpv` uses raw libmpv bindings.
The playback adapter and the app’s GPU host use its typed API. The UI reads
playback state and sends commands through the playback domain. `ferrex-player-settings` may use `iced_core` color/point DTOs for shared
accent-color state, but it must not import Iced widgets, tasks, subscriptions,
or video runtime crates.

`ferrex-player-foundation` is the bottom layer. It contains primitives that are
independent of UI frameworks, video backends, and Ferrex domain models:
repository result/error types, unit helpers, stable auth/setup policy DTOs,
generic update/event containers, and dependency-light domain tasks that the UI
shell translates into concrete runtime tasks.

`ferrex-player-kit` holds the square components that the server console and,
page by page, the rest of the desktop app are built from: tones and type, seams
and the workbench, bars, actions, inputs, rows, tables, settings, notices,
instruments and dialogs. It is generic over the message type and takes the text
scale and the accent as one value, which `SizeProvider::kit` makes. It builds
quickly, because it depends on Iced, its icons and nothing else from this
repository. A page that needs a new part adds it there when another page could
use it, and passes in what the part has to know.

The kit has a gallery that lays its parts out as console pages. It opens in a
window, or draws every page in several sizes and at larger text without one:

```bash
cargo run -p ferrex-player-kit --example gallery
mkdir -p target/kit
cargo run -p ferrex-player-kit --example gallery -- --shots target/kit
cargo run -p ferrex-player-kit --example gallery -- --shots target/kit setting
```

Without a graphics card, set `VK_DRIVER_FILES` to Mesa's `lvp_icd` file.

## Crate rules

| Crate/layer | May depend on | Must not depend on |
| --- | --- | --- |
| `ferrex-player-foundation` | `std`, small ecosystem support crates (`serde`, `thiserror`, `rustix` for the suspend-inclusive host clock) | `ferrex-player*`, `iced*`, `iced_aw`, `lucide-icons`, `ferrex-player-mpv`, `ferrex-core`, `ferrex-model`, `ferrex-contracts`, server/domain crates |
| `ferrex-player-api` | `ferrex-player-foundation`, schema/model crates, `ferrex-presentation` (the access-lease validator), HTTP/runtime support | `ferrex-player`, `ferrex-player-app`, `ferrex-player-ui`, Iced, libmpv |
| `ferrex-player-auth` | API/foundation crates plus auth storage/crypto support | Iced widgets/tasks/subscriptions, libmpv, app/UI modules |
| `ferrex-player-repository` | Foundation/core/model crates, `ferrex-presentation` (access grants), repository snapshots and disk cache support | Iced widgets/tasks/subscriptions, libmpv, app/UI modules |
| `ferrex-player-library` | API/foundation/repository crates, library state machine, SSE stream builders | Iced subscriptions/tasks/widgets, libmpv, app/UI modules |
| `ferrex-player-media` | API/foundation/library crates and watch-state selectors | Iced tasks/subscriptions/widgets, libmpv, app/UI modules |
| `ferrex-player-metadata` | Metadata-domain contracts that are independent of UI image handles | Iced image handles/tasks/subscriptions, libmpv, app/UI modules |
| `ferrex-player-mpv` | libmpv bindings and the Vulkan render API | App state, UI widgets and server services |
| `ferrex-player-playback` | API/foundation crates plus embedded playback runtime and overlay helpers | App bootstrap, root state composition, or UI shell modules |
| `ferrex-player-search` | API/foundation/library crates and search data-domain logic | Iced event/key types, tasks/subscriptions/widgets, libmpv, app/UI modules |
| `ferrex-player-settings` | Foundation/domain state, settings validation, section reducers, color utilities, `iced_core` color/point DTOs | Iced widgets/tasks/subscriptions, libmpv, app/UI modules |
| `ferrex-player-user-admin` | User-admin state, sanitized messages, reducer helpers | Iced widgets/tasks/subscriptions, libmpv, app/UI modules |
| `ferrex-player-kit` | Iced, `lucide-icons`, `serde`, `ferrex-design` | Every other crate of this repository, app state, tasks, files and network |
| `ferrex-player-ui` | `ferrex-player-kit`, supporting player data/API crates, Iced and playback, presentation adapters | App bootstrap/daemon construction; lower crates must not import UI/shell code |
| `ferrex-player-app` | `ferrex-player-ui`, extracted player crates, runtime-only shell dependencies (`iced`, logging/profiling hooks) | New reusable domain primitives that belong in lower crates |
| `ferrex-player` binary/facade | `ferrex-player-app` only for runtime code, plus dev-only test helpers as needed | New shell composition, shared primitives, or UI implementation modules |

## Intentional compatibility shims

Existing `ferrex-player` import paths remain available while downstream code
migrates to the extracted crates. The package re-exports `ferrex-player-app`,
which exposes the app shell and compatibility re-exports for UI/domain surfaces.
These lower-level compatibility shims remain intentional:

- `ferrex-player-ui::infra::repository::*` re-exports
  `ferrex_player_repository::*`; repository result/error types continue to come
  from `ferrex_player_foundation::repository` through that crate.
- `ferrex-player-ui::infra::units::ByteSize` re-exports
  `ferrex_player_foundation::units::ByteSize`.
- `ferrex-player-ui::domains::auth::pin_policy::*` re-exports the shared PIN
  helpers.
- `ferrex-player-ui::domains::auth::manager::{PinPolicyResponse,
  DeviceTrustPolicyResponse, DeviceAuthStatus}` and
  `ferrex-player-ui::infra::api_client::SetupStatus` re-export shared auth DTOs.
- `ferrex-player-ui::domains::ui::widgets::{keyboard_action, modal_scope}`,
  `ferrex-player-ui::domains::ui::views::components::primitives::PinnedPanel`
  and `ferrex-player-ui::infra::theme::{accent, colors}` re-export
  `ferrex-player-kit`. The artwork actions that know the desktop menu stay in
  the UI crate, and so does the test for the default palette.
- `ferrex-player-ui::domains::library::messages` re-exports library messages but
  owns the Iced subscription wrappers around dependency-light library streams.

Runtime bootstrap/config, root update/view/subscription composition, Iced daemon
construction, presets, and logger/profiling hooks live under `ferrex-player-app`.
UI-bound auth handlers, the unified image service, Iced image handles, and image
loading subscriptions live under `ferrex-player-ui`; playback/video runtime code
lives under `ferrex-player-playback`. Do not add `#[path = ...]` includes from
lower crates or move Iced widget/image-handle code back into
`ferrex-player-auth`, `ferrex-player-repository`, `ferrex-player-library`,
`ferrex-player-media`, `ferrex-player-metadata`, `ferrex-player-search`,
`ferrex-player-settings`, or `ferrex-player-user-admin`.

When new player crates are created, import from the owning supporting crate
(e.g. `ferrex-player-app` for app-shell wiring, `ferrex-player-ui` for
presentation code, or `ferrex-player-foundation` for foundation primitives)
instead of adding new users of temporary facade shims.

## Guard

Run both guards after changing desktop dependencies or playback selection.

```bash
./scripts/check-player-crate-boundaries.sh
./scripts/check-native-mpv-boundaries.sh
```

The mpv guard checks the lockfile across all targets, keeps raw bindings in
their wrapper and rejects direct launches of a standalone player. It also
checks that `just test-playback` can exercise sessions, subscriptions and
input handling without pulling in windowing, GPU rendering or native
linkage. Use `cargo test --locked -p ferrex-player-playback` to include
the UI tests, or `just check-player-native` in the Linux development
shell to check the compositor integration.

The crate guard fails if non-UI player crates gain direct source imports, direct
manifest dependencies, or normal transitive dependency edges to Iced and playback UI
runtime crates. For `ferrex-player-settings`, it permits only the documented
`iced_core` color/point DTO dependency and rejects all other Iced, libmpv, or
app/UI-layer edges. For `ferrex-player-kit`, it rejects every crate of this
repository except `ferrex-design`. It also keeps lower crates from depending upward on the
`ferrex-player` facade, `ferrex-player-app`, or `ferrex-player-ui`, and keeps
`ferrex-player-foundation` independent of Ferrex core/model/contracts.

The older command remains as a compatibility wrapper:

```bash
./scripts/check-player-foundation-boundaries.sh
```
