#!/usr/bin/env bash
# Run by Legion in its clean Android release sandbox. There are no upload
# credentials in this process. The TV app and normal APK recipes stay separate.
set -euo pipefail
[[ ${LEGION_PLAY_PACKAGE:?} == com.ferrex.android.play ]]
: "${LEGION_RELEASE_VERSION:?}" "${LEGION_RELEASE_CODE:?}"
export GRADLE_USER_HOME="$HOME/.gradle" ANDROID_SDK_ROOT="$ANDROID_HOME"
# The FFmpeg helper uses os.cpu_count() to choose make's parallelism.
export PYTHON_CPU_COUNT="${CARGO_BUILD_JOBS:?}"
unset FERREX_ANDROID_TEST_CACHE
mobile/shared/codegen/generate-kotlin.sh
cd mobile/android
# Give Gradle and R8 the same CPU budget the queue assigned to this build.
./gradlew --no-daemon --console=plain --max-workers="$CARGO_BUILD_JOBS" \
  -Dorg.gradle.jvmargs="-Xmx8g -XX:ActiveProcessorCount=$CARGO_BUILD_JOBS -Dfile.encoding=UTF-8" \
  -Pkotlin.compiler.execution.strategy=in-process -Pferrex.rustBuild=direct \
  -Pandroid.aapt2FromMavenOverride="$ANDROID_HOME/build-tools/35.0.0/aapt2" \
  -PferrexVersionName="$LEGION_RELEASE_VERSION" -PferrexVersionCode="$LEGION_RELEASE_CODE" \
  --init-script play.gradle :app:bundleMobileRelease
bundle=app/build/outputs/bundle/mobileRelease/app-mobile-release.aab
bundletool validate --bundle="$bundle"
bundletool dump manifest --bundle="$bundle" | python3 -c '
import os, sys, xml.etree.ElementTree as xml
root = xml.parse(sys.stdin).getroot()
android = "{http://schemas.android.com/apk/res/android}"
expected = (os.environ["LEGION_PLAY_PACKAGE"], os.environ["LEGION_RELEASE_VERSION"],
            os.environ["LEGION_RELEASE_CODE"], "36")
actual = (root.get("package"), root.get(android+"versionName"), root.get(android+"versionCode"),
          root.find("uses-sdk").get(android+"targetSdkVersion"))
if actual != expected or any(root.find("application").get(android+k, "false") != "false"
                             for k in ("debuggable", "testOnly")):
    sys.exit(f"Unexpected Play release manifest: {actual}")
print("Play bundle", *actual)
'
sha256sum "$bundle"
