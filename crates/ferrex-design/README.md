# Ferrex design tokens and previews

Edit [shipped tokens](../../design/tokens/shipped.json) to change generated Rust, Kotlin or Swift values. [design/tokens.json](../../design/tokens.json) is a separate preview example. The crate also provides the [look](src/look.rs) of all apps of one person, which has [colors](src/palette.rs) and a [wallpaper](src/wallpaper.rs), and the [background generation](src/background/) that the Android app was ported from.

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

## Colors and wallpapers

Somebody chooses a `Look` in the desktop app: `Colors`, the number of a wallpaper and how much of it shows. The server keeps it with the account.

`Palette::from(Colors)` makes every color of the desktop app, and of the console in a browser, from one `Seed` and a `Pairing`. Each tone keeps the brightness that it was drawn with in `Palette::DRAWN`, so words stay readable with every seed. Change a tone there.

`Wallpaper::new` makes the picture behind the pages from a number and three paintings. It holds no colors, only how bright a point is and which color of the palette it takes. The player's shader adds them, so new colors need no new picture. A number has to give the same picture forever, because people keep the one they chose. Add a new kind of light instead of changing an old one.

The apps for phones and televisions read the color tokens by name. `Look::tokens` gives each one its color for a look, and the shipped value for the usual one. A new color token has to say in `Takes::of` where it has its color from, unless it is a surface. These apps get the wallpaper as a finished picture, `Wallpaper::painted`. Count `DRAWING` up when the same look gives another picture, so that they fetch it again.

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
