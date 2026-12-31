import java.io.File

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

val abis: List<String> by rootProject.extra

fun localOrEnv(key: String): String? =
    providers.gradleProperty(key).orNull
        ?: providers.environmentVariable(key).orNull

android {
    namespace = "com.ferrex.android"
    compileSdk = 35
    buildToolsVersion = "35.0.0"
    // Lets AGP strip packaged native libraries with the pinned NDK when one is
    // provided; an sdkmanager NDK does not run on NixOS, so none is auto-installed.
    providers.environmentVariable("ANDROID_NDK_HOME").orNull?.let { ndkPath = it }

    defaultConfig {
        applicationId = "com.ferrex.android"
        minSdk = 28
        targetSdk = 35
        // Release builds take both from the landing queue's version of the landed commit:
        // ferrexVersionCode is that version's rank, so it only ever increases.
        versionCode = providers.gradleProperty("ferrexVersionCode").orElse("1").get().toInt()
        versionName = providers.gradleProperty("ferrexVersionName").orElse("0.1.0").get()
        // The processor types every native module is built for. JNA's AAR carries more,
        // which would otherwise be packaged.
        ndk { abiFilters += abis }
    }

    flavorDimensions += "device"

    productFlavors {
        create("mobile") {
            dimension = "device"
            isDefault = true
            testInstrumentationRunner = "com.ferrex.android.qa.PosterSeedMeasurementInstrumentation"
        }
        create("tv") {
            dimension = "device"
            applicationIdSuffix = ".tv"
            versionNameSuffix = "-tv"
        }
    }

    signingConfigs {
        val storeFilePath = localOrEnv("RELEASE_STORE_FILE")
        if (storeFilePath != null) {
            create("release") {
                storeFile = file(storeFilePath)
                storePassword = localOrEnv("RELEASE_STORE_PASSWORD")
                keyAlias = localOrEnv("RELEASE_KEY_ALIAS")
                keyPassword = localOrEnv("RELEASE_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        debug {
            applicationIdSuffix = ".debug"
            isDebuggable = true
            manifestPlaceholders["ferrexTestTarget"] = "com.ferrex.android.debug"
        }
        // The bridge benchmark build (user plan, section 2.4): not debuggable, like a release,
        // but unminified and debug-signed, so its test APK can instrument it on a device.
        create("benchmark") {
            applicationIdSuffix = ".benchmark"
            isDebuggable = false
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("debug")
            matchingFallbacks += listOf("release")
            manifestPlaceholders["ferrexTestTarget"] = "com.ferrex.android.benchmark"
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            signingConfigs.findByName("release")?.let {
                signingConfig = it
            }
        }
    }

    // The instrumented APK tests the debug build unless asked otherwise; the bridge benchmark's
    // test APK is -Pferrex.testBuildType=benchmark :app:assembleMobileBenchmarkAndroidTest.
    testBuildType = providers.gradleProperty("ferrex.testBuildType").orElse("debug").get()

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
        unitTests.all { test ->
            // The queue runs short, filtered suites in fresh JDK 17 workers. Stop at C1
            // but keep the usual 240 MiB code cache. Its smaller C1 default fills up
            // during Robolectric tests and disables compilation.
            if (JavaVersion.current() == JavaVersion.VERSION_17 &&
                providers.environmentVariable("FERREX_DEV_COMMIT").isPresent &&
                gradle.startParameter.taskNames.zipWithNext().any { (task, option) ->
                    task == test.path && (option == "--tests" || option.startsWith("--tests="))
                }
            ) {
                test.jvmArgs("-XX:TieredStopAtLevel=1", "-XX:ReservedCodeCacheSize=240m")
            }
            // Reuse the local ten-second color chart for the Media3 range and container test.
            val film = rootProject.file("../../crates/ferrex-transcode/src/hardware/films/hd.mkv")
            test.inputs.file(film).withPathSensitivity(PathSensitivity.RELATIVE)
            test.systemProperty("ferrex.testFilm", film.absolutePath)
            // Robolectric resolves framework jars in the test JVM, independently of Gradle.
            (gradle.extra.properties["ferrexAndroidTestCache"] as? File)?.let { cache ->
                val sdks = File(cache, "sdks")
                test.inputs.dir(sdks).withPathSensitivity(PathSensitivity.RELATIVE)
                test.systemProperty("robolectric.dependency.dir", sdks.absolutePath)
            }
            // JVM unit tests cannot load Android .so files; JNA loads the host cdylib.
            test.dependsOn(":presentation-ffi:buildPresentationHost", ":connectivity-ffi:buildConnectivityHost")
            val hosts = listOf(":presentation-ffi", ":connectivity-ffi").map {
                project(it).layout.buildDirectory.dir("generated/hostLib").get().asFile
            }
            test.inputs.files(hosts).withPathSensitivity(PathSensitivity.RELATIVE)
            test.systemProperty("jna.library.path", hosts.joinToString(File.pathSeparator))
        }
    }

    lint {
        lintConfig = file("lint.xml")
    }

    sourceSets {
        getByName("main") {
            java.srcDirs("src/main/java", "src/main/kotlin")
        }
        getByName("test") {
            resources.srcDir(rootProject.file("../../fixtures"))
            resources.srcDir(rootProject.file("../../crates/ferrex-api-types/fixtures"))
            resources.srcDir(rootProject.file("../../crates/ferrex-server/tests/fixtures"))
            // ferrex-client-core's server-rendered corpus, read in place by the client-core parity tests.
            resources.srcDir(rootProject.file("../../crates/ferrex-client-core/fixtures"))
            resources.srcDir(rootProject.file("../../design/tokens"))
        }
        getByName("tv") {
            java.srcDirs("src/tv/kotlin")
        }
        getByName("debug") {
            java.srcDirs("src/debug/kotlin")
        }
    }
}

dependencies {
    implementation(libs.androidx.lifecycle.viewmodel.ktx)
    implementation(libs.androidx.lifecycle.viewmodel.savedstate)
    implementation(platform(libs.compose.bom))
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.core)
    implementation(libs.compose.ui)
    implementation(libs.compose.ui.graphics)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.compose.material3)
    implementation(libs.flatbuffers.java)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.androidx.security.crypto)
    implementation(libs.tink.android)
    implementation("org.bouncycastle:bcprov-jdk18on:1.86") // Argon2id client PIN proof; lightweight API only.
    implementation("com.google.zxing:core:3.5.4")
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.okhttp)
    implementation(libs.media3.exoplayer)
    implementation("androidx.media3:media3-exoplayer-hls:1.5.1")
    implementation(project(":decoder-ffmpeg"))
    implementation(project(":presentation-ffi"))
    implementation(project(":connectivity-ffi"))
    implementation("androidx.media3:media3-session:1.5.1")
    implementation(libs.media3.datasource.okhttp)
    implementation(libs.media3.ui)
    implementation(libs.coil.compose)

    debugImplementation(libs.compose.ui.tooling)

    testImplementation(libs.junit)
    testImplementation(libs.robolectric)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.mockwebserver)
    // Plain JNA jar: carries linux-x86-64/libjnidispatch.so for host unit tests.
    testImplementation(libs.jna)
}
