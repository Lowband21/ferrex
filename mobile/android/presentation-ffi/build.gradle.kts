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

// Local lanes pass -Pferrex.heavyRoot (the run-heavy.py directory) so every cargo
// call is guarded; CI passes -Pferrex.rustBuild=direct.
val heavyRoot = providers.gradleProperty("ferrex.heavyRoot")
val rustBuild = providers.gradleProperty("ferrex.rustBuild")
val lane = providers.gradleProperty("ferrex.lane").orElse(provider { repoRoot.asFile.canonicalFile.name })

fun rustCommand(mode: String): List<String> {
    val script = layout.projectDirectory.file("scripts/build-rust.py").asFile.absolutePath
    val command = listOf("python3", script, mode, "--out", generated.get().asFile.absolutePath, "--abis", abis.joinToString(","))
    return when {
        heavyRoot.isPresent -> command + listOf("--guard", heavyRoot.get(), "--owner", lane.get())
        rustBuild.orNull == "direct" -> command + "--direct"
        else -> throw GradleException(
            "Rust presentation build needs -Pferrex.heavyRoot=<dir with run-heavy.py> (local) or -Pferrex.rustBuild=direct (CI)",
        )
    }
}

// Match Cargo's local dependencies, including build scripts, patches and assets.
val rustSourceInputs = providers.exec {
    workingDir(repoRoot)
    commandLine("python3", rootProject.file("scripts/native_inputs.py").absolutePath, project.name)
}.standardOutput.asText.map { paths -> paths.lineSequence().filter { it.isNotBlank() }.toList() }

fun Exec.rustInputs() {
    inputs.property("rustPaths", rustSourceInputs)
    inputs.files(rustSourceInputs.map { paths -> paths.map { repoRoot.file(it).asFile } })
        .withPathSensitivity(PathSensitivity.ABSOLUTE)
    workingDir(repoRoot)
}

val buildPresentationHost by tasks.registering(Exec::class) {
    description = "Builds the host cdylib for JVM unit tests and generates its uniffi Kotlin bindings."
    rustInputs()
    outputs.dir(hostLib)
    outputs.dir(kotlinBindings)
    if (rootProject.extra.has("rustHostIdentity")) {
        val rustHostGenerator: Provider<String> by rootProject.extra
        inputs.property("hostToolchain", rootProject.extra["rustHostIdentity"])
        // Resolve Cargo metadata before the generator's offline dependency check.
        inputs.property("hostGenerator", rustSourceInputs.flatMap { rustHostGenerator })
        doFirst { environment("FERREX_HOST_BINDGEN", rustHostGenerator.get()) }
        outputs.cacheIf { true }
    }
    doFirst { commandLine(rustCommand("host")) }
}

val buildPresentationAndroid by tasks.registering(Exec::class) {
    description = "Builds the presentation cdylib for every packaged Android ABI with cargo-ndk."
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
    mustRunAfter(buildPresentationHost)
}
listOf(buildPresentationHost, buildPresentationAndroid).forEach { task ->
    task.configure { mustRunAfter(":decoder-ffmpeg:buildAudioNative", ":decoder-ffmpeg:verifyAudioNative") }
}

android {
    namespace = "com.ferrex.presentation.ffi"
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
    kotlinOptions {
        jvmTarget = "17"
    }
    sourceSets.getByName("main") {
        java.srcDir(kotlinBindings)
        jniLibs.srcDir(this@Build_gradle.jniLibs)
    }
}

tasks.named("preBuild").configure { dependsOn(buildPresentationHost) }
// Only packaging needs the Android libraries; JVM unit tests load the host cdylib.
tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }
    .configureEach { dependsOn(buildPresentationAndroid) }

dependencies {
    // Generated public signatures expose com.sun.jna types.
    api(variantOf(libs.jna) { artifactType("aar") })
}
