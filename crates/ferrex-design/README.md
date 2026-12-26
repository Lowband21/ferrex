# Ferrex design tokens and previews

Edit [shipped tokens](../../design/tokens/shipped.json) to change generated Rust, Kotlin or Swift values. [design/tokens.json](../../design/tokens.json) is a separate preview example. The crate also provides [background generation](src/background/) for static previews.

## Validate and regenerate

Run from the repository root in a [development shell](https://docs.ferrexmedia.org/developer/).

```sh
cargo run --locked -p ferrex-design -- validate design/tokens/shipped.json
cargo run --locked -p ferrex-design -- gen-tokens --check \
  crates/ferrex-player-ui/src/infra/design_tokens/generated.rs \
  mobile/android/app/src/main/kotlin/com/ferrex/android/ui/theme/generated/FerrexTokens.kt \
  mobile/ios/Generated/FerrexTokens.swift
```

Each generated file starts with its own `gen-tokens` command. After an intentional token change, rerun those commands using `cargo run --locked -p ferrex-design --` in place of `ferrex-design`. Review the diff and repeat the check. Verify [native layouts](https://docs.ferrexmedia.org/developer/ui-testing-workflow/) on each affected platform.

## Format

[Schema version 1](src/lib.rs) supports named tokens with `$type`, `$value` and an optional `$description`. Use sRGB hex colors, logical dimensions, numbers, durations in milliseconds or a single font family. A whole-value alias such as `{color.accent}` must resolve to a token of the same type. Cycles, unknown fields and unsupported units fail validation.

Platforms are `desktop`, `desktop_tenfoot`, `android_mobile`, `android_tv` and `ios`. Overrides apply before alias resolution. Resolved JSON exports use RGBA hex. [Generated constants](src/codegen.rs) use ARGB colors and whole milliseconds. Tokens that differ between requested platforms are emitted per platform.

## Export a preview

```sh
cargo run --locked -p ferrex-design -- export design/tokens.json android_mobile /tmp/mobile-design.json
```

For a preview that includes stories, pass the bundle, manifest and story files together.

```text
ferrex-design validate BUNDLE.json MANIFEST.json STORY.json...
ferrex-design publish BUNDLE.json MANIFEST.json PREVIEW_DIR STORY.json...
```

A `StoryContract` describes states, input actions, transitions and acceptance criteria. Validation checks reachability, unique IDs, transition targets and component coverage. Shared overlays use a `history_previous_state` guard to return to their caller. Optional recovery and review annotations describe expected behavior without executing it. The manifest binds the story set and source revision to the bundle.

[Publication](src/publication.rs) validates all platforms before updating `current.json` to point to an immutable `snapshots/<revision>` directory. Choose a new revision for changed data. `PublishedDesign::load` verifies the snapshot's provenance, story set and resolved values. Keep the previous working revision if loading fails.
