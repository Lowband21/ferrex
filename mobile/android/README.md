# Android unit tests

Ferrex can run the mobile and TV unit tests with a read-only snapshot of the Gradle distribution, Maven artifacts, Robolectric framework jars and FFmpeg source. Each slot keeps its own writable Gradle user home. The Android test tasks can resolve these inputs while Maven Central is unavailable.

On a host with the pinned snapshot, the POSIX `./gradlew` launcher selects it for unit tests, unit-test compilation, checks and dependency reports. Gradle settings also recognize these tasks when a runner invokes Gradle directly. The wrapper can supply the distribution itself on an empty worker. Keep the test launcher block when regenerating `gradlew`.

To try another snapshot or use a local checkout on a host without the published version, set `FERREX_ANDROID_TEST_CACHE` to a prepared directory for that command. Leave it unset for packaging and releases. On a host without the snapshot, ordinary local builds keep their usual repositories. Ferrex development slots fail early if the pinned snapshot is missing.

The launcher reports the selected path. A missing dependency or checksum error names the file to replace. A test run with the snapshot enabled never fetches a replacement. The launcher rechecks the Maven files, SDK jars and FFmpeg archive in an explicit staging directory. For the immutable snapshot it checks that the pinned path and required files are present.

The Android SDK and NDK, JDK 17, FlatBuffers generator and Rust toolchain still come from the existing build environment. Generate Kotlin sources with `./mobile/shared/codegen/generate-kotlin.sh` from the repository root before running tests. Cargo uses the normal Rust dependency cache. The decoder verifies its source against `decoder-ffmpeg/native-config.json` as usual.

## Preparation

Run preparation and tests in the queue with Python 3.11 or newer. Use a clean staging directory outside the checkout. Keep the default Gradle and Maven homes available while preparing the snapshot. An empty home is useful for testing it.

```sh
cd mobile/android
stage=$(mktemp -d)
python3 gradle/test-cache/prepare.py --stage "$stage"
```

The preparer verifies the wrapper ZIP against `gradle/wrapper/gradle-wrapper.properties`, the framework jars against `gradle/test-cache/sdks.json`, and the plugins, libraries and metadata against `gradle/test-cache/maven.lock`. It checks the previous snapshot and local caches first. Use `--fetch` in a connected preparation job to fill missing inputs. A failed fetch or checksum mismatch leaves the active snapshot unchanged.

Test a candidate before making it the default. Run the same code generation and environment setup as the Android gate. In that environment, with the candidate staged, run the following from `mobile/android`.

```sh
FERREX_CHANNEL_CAPTURE_DIR="$(mktemp -d)" \
  FERREX_ANDROID_TEST_CACHE="$stage" GRADLE_USER_HOME="$(mktemp -d)" \
  ./gradlew --no-daemon --offline --no-build-cache --rerun-tasks --continue \
  -Pferrex.rustBuild=direct \
  -Pandroid.aapt2FromMavenOverride="$ANDROID_HOME/build-tools/35.0.0/aapt2" \
  :app:testMobileDebugUnitTest :app:testTvDebugUnitTest :connectivity-ffi:testDebugUnitTest
```

The launcher supplies Gradle from the snapshot before the wrapper would download it. Gradle resolves plugins and libraries only from `maven/`. Each app test JVM gets `sdks/` through [Robolectric's local dependency directory](https://robolectric.org/configuring/#system-properties). Gradle's offline flag alone leaves that second resolver independent.

The channel rendering tests write images to `FERREX_CHANNEL_CAPTURE_DIR`. For a full comparison, use the same test JVM heap limit in both runs. The Ferrex checks used 3 GiB per worker to allow both suites to finish writing their XML reports.

## Refresh and rollback

Refresh the lock when Gradle, the Android plugin, dependencies or SDK coverage change. Use the wrapper's pinned Gradle version in a disposable checkout with the snapshot disabled. Generate [verification metadata](https://docs.gradle.org/current/userguide/dependency_verification.html) with `gradle --write-verification-metadata sha256 help` and the same Android environment. This resolves available configurations, which can be incomplete in a partially populated offline home. Review the diff for missing files as well as new checksums.

Convert the resulting file with `python3 gradle/test-cache/prepare.py --lock gradle/verification-metadata.xml`. The lock records Gradle's local filenames. For AndroidX libraries the preparer translates names such as `ui-release.aar` to the published Maven filename. When Gradle selects a `.module` file, the local repository reads it directly without requesting a POM first. Keep the generated XML out of the application project. In Legion use `check --apply` for updates to the tracked lock and cache hash.

For a Robolectric upgrade, check the new release's `DefaultSdkProvider` and update the versions and SHA-256 values in `sdks.json`. Include the compiler SDK and every SDK selected by tests. Framework jars for different APIs share a Maven module name, so each version has its own entry.

Compare the full test reports with the same revision using the original dependencies. Check all case names, failures and skips, including the SDK variants. Investigate any new failure or lost case before publishing. Once verified, run `python3 gradle/test-cache/prepare.py --pin "$stage"` to record the complete Nix archive digest and the store path derived from it in `cache.sha256`.

Publish with `python3 gradle/test-cache/prepare.py --publish "$stage"`. The Nix store makes the snapshot immutable and shares it across slots on the same machine. Publication keeps a separate garbage collection root for each version. To roll back, restore the previous pins and configuration together. If a machine has lost its store object, repeat preparation and publication against the existing pins.

Only the pins and preparation logic belong in Git. Keep the staging directory, Gradle caches and test reports outside version control.
