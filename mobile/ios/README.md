# Ferrex for iPhone

The iPhone app targets **iOS 17** and uses Swift 6, Rust and UniFFI. To watch on an installed app, [connect to a server](https://docs.ferrexmedia.org/start/). A physical iPhone requires a signed build.

## Find the code

| Directory | Contents |
| --- | --- |
| [App/FerrexApp](App/FerrexApp/) | SwiftUI entry point, app metadata and resources |
| [Sources/FerrexClient](Sources/FerrexClient/) | Navigation, accounts, library, search, playback and watch parties |
| [Sources/FerrexDesign](Sources/FerrexDesign/) | SwiftUI controls, fonts and shared design tokens |
| [Sources/FerrexFoundation](Sources/FerrexFoundation/) | Session and connection ownership, contracts, storage and playback transport |
| [rust](rust/) | One native library linking the Rust presentation and connectivity bindings |
| [AppTests](AppTests/) | Product tests hosted by FerrexApp |
| [EngineeringApp](EngineeringApp/) and [Tests](Tests/) | Separate host and tests for shared components |

The **Server** page checks for the web console before opening it in a browser. A direct connection needs a separate web address in the server's health response. See [server console access](https://docs.ferrexmedia.org/operator/console/).

Read [Client internals](Client.md) for lifecycle, caching, playback and retry behavior. See [native client contracts](../../docs/client-contracts.md) for behavior shared with Android.

## Check a change

From the repository root, run the checks that match your change. The Python suite exercises the build scripts. The Swift binding check needs `flatc` 25.12.19. The Rust checks use the [development toolchain](https://docs.ferrexmedia.org/developer/).

```sh
python3 -m unittest discover -s mobile/ios/scripts -p 'test_*.py'
./mobile/shared/codegen/generate-swift.sh --check
cargo check --locked -p ferrex-apple-ffi
cargo test --locked -p ferrex-flatbuffers
```

For changes to library responses, check the [library fixtures](AppTests/Data/LibraryGoldens/README.md) and [client response fixtures](AppTests/Data/ClientCoreCorpus/README.md). For playback changes, use the [media compatibility tests](Tests/MediaCompatibility/README.md).

## Build on a Mac

[build.py](scripts/build.py) generates the Xcode project, stages sources, builds native libraries and produces the requested app or test suite. A fresh checkout lacks the staged bindings and frameworks needed to open the app directly in Xcode.

The project builder requires a managed checkout with `FERREX_DEV_COMMIT` matching the exported Git revision, a writable `CARGO_TARGET_DIR` and a new `--out` directory outside the checkout. Apple builds require macOS, Xcode with iOS SDKs, at least 8 GiB free, and Rust 1.92.0 with `aarch64-apple-ios`, `aarch64-apple-ios-sim` and `x86_64-apple-ios` targets. [Package.swift](Package.swift) pins the FlatBuffers runtime and [VLCKit](Dependencies/VLCKit.md).

| Builder mode | Result |
| --- | --- |
| `host-bindings` | Generates Swift bindings and checks C headers on the host |
| `host-tests` | Adds portable Swift tests with Swift 6 |
| `client-test --simulator UUID` | Runs `FerrexClientTests` on the selected simulator and writes `ClientTests.xcresult` |
| `client-test --simulator UUID --device-build` | Also builds the unsigned device app |
| `client` | Builds only the unsigned FerrexApp for a generic iOS device |
| `apple` or `apple-test --simulator UUID` | Builds the engineering app or runs its hosted tests |
| `release --version X.Y.Z --version-code N` | Produces the unsigned app archive and [release files](scripts/release_archive.py) |

Use a simulator UUID from `xcrun simctl list devices available`. For a clean diagnostic build, `--rust-cache off` bypasses native output reuse and `--xcode-state fresh` isolates simulator build state. The builder creates a temporary copy of the project. Make source edits in the checkout.

## Distribution

The product bundle ID is `app.ferrex.client`. Release versions and build numbers come from the release record. Keep the manifest, symbols and entitlements with the unsigned IPA. Signing, provisioning and installation are separate steps. Test playback and account recovery on a physical device before reporting device compatibility.
