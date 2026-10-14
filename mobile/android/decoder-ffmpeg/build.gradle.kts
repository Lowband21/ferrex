plugins {
    alias(libs.plugins.android.library)
}

val nativeConfig = providers.fileContents(layout.projectDirectory.file("native-config.json")).asText.get()
val pinnedMedia3 = Regex("\"media3\": \"([^\"]+)\"").find(nativeConfig)!!.groupValues[1]
check(libs.versions.media3.get() == pinnedMedia3) {
    "Update the vendored FFmpeg extension with the Media3 dependency; their versions must match."
}

val buildAudioNative by tasks.registering(Exec::class) {
    inputs.files("native-config.json", "scripts/build-native.py")
    inputs.dir("src/main/jni")
    outputs.dir(layout.buildDirectory.dir("generated/jniLibs"))
    doFirst {
        val ndk = providers.environmentVariable("ANDROID_NDK_HOME").orNull
            ?: providers.environmentVariable("ANDROID_NDK_ROOT").orNull
            ?: android.sdkDirectory.resolve("ndk/28.2.13676358").absolutePath
        commandLine("python3", "scripts/build-native.py", "--ndk", ndk)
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
    sourceSets.getByName("main").jniLibs.srcDir(layout.buildDirectory.dir("generated/jniLibs"))
}

tasks.named("preBuild").configure { dependsOn(buildAudioNative) }

dependencies {
    implementation("androidx.media3:media3-common:$pinnedMedia3")
    implementation("androidx.annotation:annotation:1.9.1")
    implementation(libs.media3.exoplayer)
    implementation("androidx.media3:media3-decoder:$pinnedMedia3")
    compileOnly("org.checkerframework:checker-qual:3.33.0")
    compileOnly("com.google.errorprone:error_prone_annotations:2.18.0")
}
