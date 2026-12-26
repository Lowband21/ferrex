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
