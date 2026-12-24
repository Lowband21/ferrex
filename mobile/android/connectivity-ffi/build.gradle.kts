plugins {
    alias(libs.plugins.android.library)
    alias(libs.plugins.kotlin.android)
}

// One NDK pin for every native module.
val nativeConfig = providers.fileContents(rootProject.layout.projectDirectory.file("decoder-ffmpeg/native-config.json")).asText.get()
val pinnedNdk = Regex("\"ndk\": \"([^\"]+)\"").find(nativeConfig)!!.groupValues[1]
val nativeNdk = providers.environmentVariable("ANDROID_NDK_HOME")
    .orElse(providers.environmentVariable("ANDROID_NDK_ROOT"))
    .orElse(provider { android.sdkDirectory.resolve("ndk/$pinnedNdk").absolutePath })
val abis: List<String> by rootProject.extra
val repoRoot = rootProject.layout.projectDirectory.dir("../..")
val generated = layout.buildDirectory.dir("generated")
val hostLib = generated.map { it.dir("hostLib") }
val kotlinBindings = generated.map { it.dir("uniffi/kotlin") }
val jniLibs = generated.map { it.dir("jniLibs") }

// ferrex-dev check and the automatic release builder pass this explicit mode.
val rustBuild = providers.gradleProperty("ferrex.rustBuild")
fun rustCommand(mode: String): List<String> {
    require(rustBuild.orNull == "direct") { "Run Android builds through ferrex-dev check (-Pferrex.rustBuild=direct)." }
    return listOf("python3", layout.projectDirectory.file("scripts/build-rust.py").asFile.absolutePath,
        mode, "--out", generated.get().asFile.absolutePath, "--abis", abis.joinToString(","))
}

fun Exec.rustInputs() {
    // The whole Rust closure: a stale input set would report the task up to date.
    // scripts/build-rust.py (CLOSURE) lists the same crates; keep the two lists equal.
    listOf("crates/ferrex-model", "crates/ferrex-api-types", "crates/ferrex-client-core", "crates/ferrex-connect",
        "crates/ferrex-connect-ffi", "crates/ferrex-uniffi-bindgen", "vendor/iroh").forEach { crate ->
        inputs.files(repoRoot.dir(crate).asFileTree.matching { exclude("target/**") })
    }
    inputs.files(repoRoot.file("Cargo.toml"), repoRoot.file("Cargo.lock"), repoRoot.file("flake.nix"), repoRoot.file("flake.lock"))
    // build-rust.py reads the NDK pin and minSdk (cargo-ndk -P) from here.
    inputs.file(rootProject.layout.projectDirectory.file("decoder-ffmpeg/native-config.json"))
    inputs.file("scripts/build-rust.py")
    workingDir(repoRoot)
}

val buildConnectivityHost by tasks.registering(Exec::class) {
    description = "Builds the host cdylib for JVM unit tests and generates its uniffi Kotlin bindings."
    rustInputs()
    outputs.dir(hostLib)
    outputs.dir(kotlinBindings)
    doFirst { commandLine(rustCommand("host")) }
}

val buildConnectivityAndroid by tasks.registering(Exec::class) {
    description = "Builds the connectivity cdylib for every packaged Android ABI with cargo-ndk."
    rustInputs()
    inputs.property("abis", abis)
    inputs.property("ndkPath", nativeNdk)
    outputs.dir(jniLibs)
    doFirst {
        environment("ANDROID_NDK_HOME", nativeNdk.get())
        commandLine(rustCommand("android"))
    }
    // Two cargo tasks would contend for the shared target, and FFmpeg's make -j
    // must not overlap a cargo build on a memory-limited host.
    mustRunAfter(buildConnectivityHost, ":presentation-ffi:buildPresentationAndroid")
}
listOf(buildConnectivityHost, buildConnectivityAndroid).forEach { task ->
    task.configure {
        mustRunAfter(":decoder-ffmpeg:buildAudioNative", ":decoder-ffmpeg:verifyAudioNative",
            ":presentation-ffi:buildPresentationHost", ":presentation-ffi:buildPresentationAndroid")
    }
}

android {
    namespace = "com.ferrex.connectivity.ffi"
    compileSdk = 35
    buildToolsVersion = "35.0.0"
    defaultConfig {
        minSdk = 28
        consumerProguardFiles("consumer-rules.pro")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    testOptions.unitTests.all { test ->
        test.dependsOn(buildConnectivityHost)
        test.systemProperty("jna.library.path", hostLib.get().asFile.absolutePath)
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    sourceSets.getByName("main") {
        java.srcDir(kotlinBindings)
        jniLibs.srcDir(this@Build_gradle.jniLibs)
    }
}

tasks.named("preBuild").configure { dependsOn(buildConnectivityHost) }
// Only packaging needs the Android libraries; JVM unit tests load the host cdylib.
tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }
    .configureEach { dependsOn(buildConnectivityAndroid) }

dependencies {
    // Generated public signatures expose com.sun.jna types.
    api(variantOf(libs.jna) { artifactType("aar") })
    implementation(libs.kotlinx.coroutines.android)
    testImplementation(libs.junit)
    testImplementation(libs.jna)
}
