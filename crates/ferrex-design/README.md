# Native design contracts

`ferrex-design` owns the versioned interchange contract between design authoring
and the desktop/Android preview adapters. It has no renderer or server dependency.
The canonical example is `design/tokens.json`; generated JSON is a preview input,
not a second place to author tokens.

## Supported subset

Schema version 1 supports flattened named tokens with `$type`, `$value` and an
optional `$description`. Supported types are sRGB `color` (`#RRGGBB` or
`#RRGGBBAA`), `dimension` (`{value, unit: "logical"}`), `number`, `duration`
(`{value, unit: "ms"}`), and one `fontFamily` string. Whole-value `{token.name}`
aliases must have the same type as their targets. Cycles, missing aliases,
unknown properties, unsupported units/types and out-of-range numbers are rejected
with a token-specific diagnostic. Expressions and composite typography/shadow
tokens must be normalized deliberately by the authoring adapter.

This is a bounded DTCG-style contract, **not full DTCG conformance**. Logical
dimensions map to desktop logical pixels and Android dp; Android typography
bindings map `font.size.*` to sp. Platform overrides preserve base token types and
resolve before aliases, so aliases follow platform-specific values. The four
platforms are `desktop`, `desktop_tenfoot`, `android_mobile`, and `android_tv`.

Resolved bundles contain `colors`, `dimensions`, `numbers`, `durations_ms`, and
`font_families` maps. Colors are normalized to uppercase **RGBA**, with alpha
last; an Android adapter must reorder channels when producing ARGB. Values can
be valid interchange tokens without being supported by a particular renderer.
Adapters must show supported/ignored properties and keep the last valid state
when an input is invalid. A valid export is not visual acceptance.

## CLI and library

Run Cargo through the repository's canonical Nix development shell and shared
heavy-job guard. Once built, the CLI has no runtime dependency on Nix:

```text
ferrex-design validate design/tokens.json
ferrex-design export design/tokens.json android_mobile /tmp/mobile-design.json
ferrex-design validate BUNDLE.json MANIFEST.json STORY.json...
ferrex-design publish BUNDLE.json MANIFEST.json PREVIEW_DIR STORY.json...
```

`DesignBundle::load` validates every platform. `resolve(Platform)` returns a
`ResolvedDesignBundle`, which has typed lookup helpers and `expect_revision`.
`PublishedDesign::load(directory, platform)` follows `current.json`, checks
provenance/revisions, validates the story manifest, and confirms the resolved
artifact matches the original bundle. Direct `ResolvedDesignBundle::load` is
available for standalone exports; consumers must also check the selected platform.

Publication writes all artifacts to an immutable `snapshots/<revision>` directory
before atomically replacing `current.json`. A failed validation leaves the last
pointer untouched. Repeating identical publication is safe; reusing a revision
for changed data is rejected. An exclusive `.publish.lock` serializes publishers;
after a killed publisher, check its recorded PID before removing a stale lock.
Readers do not need that lock. `unsupported_properties` in the manifest is an
honest list of excluded fast-path features and is informational; unsupported
values submitted as active tokens are rejected.

`StoryContract` identifies intent, platform input actions, states, component
mappings, events and acceptance criteria. Validation checks unique IDs, initial state, valid deterministic
transitions, graph reachability and component coverage. Its transitions are an
acceptance/specification graph, not an implementation of application behavior.
`DesignManifest` binds the exact story set and source provenance to a bundle
revision. Its optional component mappings link Penpot object IDs, native source,
fixtures, captures and a code revision; missing links remain explicit empty
lists. JSON Schemas live in `design/schemas`; cross-reference and alias
validation is performed by the Rust implementation.

The experimental v1 story contract also preserves optional recovery notes and
named authority rules (`authority_contract`, an object of nonempty text lists).
Transitions may carry a `recovery` effect identifier and a paired `kind` /
`reviewer_only` classification: `user` / `false` or `reviewer-outcome` / `true`.
Omission leaves a transition unclassified; it must not be interpreted as proof
of user input or backend execution. Contradictory classifications are rejected.
These annotations describe the study and never execute commands. Component
mappings may include a nonempty `boundary` to qualify their evidence coverage.
The publisher retains all these fields in immutable snapshots and revision
identity. Unknown fields are still rejected. Earlier v1 readers that predate
these optional fields reject annotated packages and retain their previous
valid revision; rebuild the preview reader before publishing one to it.

Shared overlays use `guard: {"history_previous_state": "caller-id"}` on their
return transitions. The guard must equal the destination and name a caller with
an entry into that overlay. The same event may have multiple targets only with
distinct guards; mixing guarded and unconditional targets is rejected. A walker
pops the actual caller frame. It must never expose every return as a free choice
or construct a caller after a direct jump. Legacy string-labelled guards remain
in older studies; newly structured guards carry the condition explicitly.
