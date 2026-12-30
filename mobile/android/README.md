# Ferrex for Android and Android TV

The `mobile` and `tv` variants share the [app module](app/), Rust bindings and [FFmpeg audio decoder](decoder-ffmpeg/README.md). Both require Android 9 (API 28) or later. For setup on an existing device, see [Connect a player](https://docs.ferrexmedia.org/start/).

## Build debug APKs

Use the Gradle wrapper with JDK 17. The [Android CI job](../../.github/workflows/android.yml) uses SDK 35, build tools 35.0.0, NDK 28.2.13676358, Rust 1.92.0, cargo-ndk 4.1.2 and `flatc` 25.12.19. Start at the repository root with the SDK command-line tools on your path and `ANDROID_HOME` set to your SDK directory.

```sh
sdkmanager "platforms;android-35" "build-tools;35.0.0" "platform-tools" "ndk;28.2.13676358"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
cargo install cargo-ndk --locked --version 4.1.2
./mobile/shared/codegen/generate-kotlin.sh
cd mobile/android
./gradlew -Pferrex.rustBuild=direct :app:assembleMobileDebug :app:assembleTvDebug
```

Find the APKs under `app/build/outputs/apk/mobile/debug/` and `app/build/outputs/apk/tv/debug/`. Use the matching flavor for each device. The TV application ID ends in `.tv`.

## Check a change

From `mobile/android/`, run the unit tests and lint for both variants.

```sh
./gradlew -Pferrex.rustBuild=direct \
  :app:testMobileDebugUnitTest :app:testTvDebugUnitTest \
  :app:lintMobileDebug :app:lintTvDebug
```

See [mobile bindings](../shared/codegen/README.md) for schema changes, [the native client contract](../../docs/client-contracts.md) for shared behavior, and the [optional test cache](gradle/test-cache/README.md) for offline Gradle and Robolectric runs.

### Rust libraries for JVM tests

The presentation and connectivity tasks share `android-host-ffi` under Cargo's target directory.
Each builds just its host cdylib with dev assertions, then uses the same pinned UniFFI generator.
The Android libraries still use `cargo ndk` and the `android-ffi` profile.

In direct builds on the queue, Gradle can restore the host library and Kotlin bindings together
from the slot's build cache. The key covers the host toolchain, build scripts, workspace settings
and files in both the library's and the generator's local Cargo dependencies. A new dependency on
a file outside these packages belongs in [native_inputs.py](scripts/native_inputs.py).
Both JVM variants track the libraries that JNA loads. The landing gate runs the tests on cache hits.

Fresh queue slots can also share the [UniFFI generator](../../nix/android-bindgen.nix) in the
Linux Nix store. To prepare it or refresh it after a generator or dependency change, run
`nix build --no-link .#ferrex-android-bindgen` from the repository root. Use a persistent
`--out-link` in place of `--no-link` to retain the tool through Nix garbage collection.

The queue looks up the current package offline and checks its dependency versions and features
against Cargo's locked workspace. Each slot asks Nix to keep the last verified package while
the slot's cache exists. The slots share one copy in the store. Gradle keys both host tasks on
the selected tool. If the package is missing or the dependencies differ, Cargo builds the
generator in the slot as usual. Local and release builds keep using Cargo.

Run `python3 -m unittest discover -s scripts -p 'test_*.py'` from this directory to check dependency
discovery, compiler options and library changes across checkouts. The tests use a small local Cargo
workspace and need no SDK or network.
