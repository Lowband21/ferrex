plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.kotlin.android) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.kotlin.serialization) apply false
}

// The processor types this build is for. A released APK runs on ARM devices only: x86 and x86_64,
// for emulators and a few Chromebooks, were nearly half of the download. Every other build keeps
// all four: debug and benchmark APKs also run on emulators, and Google Play sends each device
// only its own part of the bundle.
val releasedApk = Regex("(:app:)?assemble(Mobile|Tv)?Release")
val requested: List<String> = gradle.startParameter.taskNames
extra["abis"] = listOf("arm64-v8a", "armeabi-v7a") +
    if (requested.isNotEmpty() && requested.all(releasedApk::matches)) listOf() else listOf("x86", "x86_64")

// Only the queue has a controlled toolchain and a Gradle home scoped to the
// build slot. Keep host artifacts local to that environment and always run tests.
if (providers.environmentVariable("FERREX_DEV_COMMIT").isPresent &&
    !providers.environmentVariable("FERREX_SOURCES_DATED").isPresent &&
    !providers.gradleProperty("ferrex.heavyRoot").isPresent &&
    providers.gradleProperty("ferrex.rustBuild").orNull == "direct"
) {
    fun hostInput(option: String) = providers.exec {
        workingDir(rootDir.resolve("../.."))
        commandLine("python3", rootDir.resolve("scripts/native_inputs.py"), option)
    }.standardOutput.asText.map { it.trim() }

    extra["rustHostIdentity"] = hostInput("--host-identity")
    // Resolve once for both libraries. The path keyed by Gradle is the one
    // used by the generators, even if a cache is warmed during the build.
    extra["rustHostGenerator"] = hostInput("--cached-bindgen")
}
