plugins {
    alias(libs.plugins.android.library)
}

val nativeConfig = providers.fileContents(layout.projectDirectory.file("native-config.json")).asText.get()
val pinnedMedia3 = Regex("\"media3\": \"([^\"]+)\"").find(nativeConfig)!!.groupValues[1]
val pinnedNdk = Regex("\"ndk\": \"([^\"]+)\"").find(nativeConfig)!!.groupValues[1]
val nativeNdk = providers.environmentVariable("ANDROID_NDK_HOME")
    .orElse(providers.environmentVariable("ANDROID_NDK_ROOT"))
    .orElse(provider { android.sdkDirectory.resolve("ndk/$pinnedNdk").absolutePath })
val abis: List<String> by rootProject.extra
val generatedJni = layout.buildDirectory.dir("generated/jniLibs")
check(libs.versions.media3.get() == pinnedMedia3) {
    "Update the vendored FFmpeg extension with the Media3 dependency; their versions must match."
}

val buildAudioNative by tasks.registering(Exec::class) {
    (gradle.extra.properties["ferrexAndroidTestCache"] as? File)?.let { cache ->
        environment("FERREX_ANDROID_TEST_CACHE", cache.absolutePath)
    }
    inputs.files("native-config.json", "scripts/build-native.py")
    inputs.dir("src/main/jni")
    inputs.property("abis", abis)
    inputs.property("ndkPath", nativeNdk)
    outputs.dir(generatedJni)
    doFirst {
        commandLine("python3", "scripts/build-native.py", "--ndk", nativeNdk.get(), "--abis", abis.joinToString(","),
            "--build-dir", layout.buildDirectory.get().asFile.absolutePath)
    }
}

// Verify even when a caller explicitly skips compilation to reuse a native cache.
// An APK without the configured ABI payloads must never be a successful build.
val verifyAudioNative by tasks.registering(Exec::class) {
    dependsOn(buildAudioNative)
    doFirst {
        commandLine("python3", "scripts/build-native.py", "--ndk", nativeNdk.get(), "--abis", abis.joinToString(","),
            "--build-dir", layout.buildDirectory.get().asFile.absolutePath, "--verify-only")
    }
}

android {
    namespace = "androidx.media3.decoder.ffmpeg"
    compileSdk = 35
    buildToolsVersion = "35.0.0"
    defaultConfig {
        minSdk = 28
        consumerProguardFiles("consumer-rules.pro")
        testInstrumentationRunner = "androidx.media3.decoder.ffmpeg.AudioDecoderInstrumentation"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets.getByName("main").jniLibs.srcDir(generatedJni)
}

tasks.named("preBuild").configure { dependsOn(verifyAudioNative) }

dependencies {
    implementation("androidx.media3:media3-common:$pinnedMedia3")
    implementation("androidx.annotation:annotation:1.9.1")
    implementation(libs.media3.exoplayer)
    implementation("androidx.media3:media3-decoder:$pinnedMedia3")
    compileOnly("org.checkerframework:checker-qual:3.33.0")
    compileOnly("com.google.errorprone:error_prone_annotations:2.18.0")
}
