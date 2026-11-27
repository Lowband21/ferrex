plugins {
    kotlin("jvm") version "2.1.0"
    kotlin("plugin.serialization") version "2.1.0"
}
repositories { mavenCentral() }
dependencies {
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.7.3")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.9.0")
    testImplementation("junit:junit:4.13.2")
}
java { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
kotlin { compilerOptions.jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) }
val repository = file("../../..")
sourceSets {
    main {
        kotlin.srcDir(repository.resolve("mobile/android/app/src/main/kotlin/com/ferrex/android/core/remote"))
        kotlin.include("RemoteWire.kt", "RemoteClock.kt", "IntentSender.kt", "RosterStore.kt", "SessionIdentity.kt", "Acquisition.kt")
    }
    test {
        kotlin.srcDir(repository.resolve("mobile/android/app/src/test/kotlin/com/ferrex/android/core/remote"))
        kotlin.srcDir(repository.resolve("scripts/remote"))
        kotlin.exclude(
            "kotlin-gate/**", "RemoteAdapterCancellationTest.kt", "RemoteLinkTest.kt", "RemoteRuntimeProjectionTest.kt",
            "PlaybackAdmissionIntegrationTest.kt", "RemoteRuntimeIdentityIntegrationTest.kt",
        )
        resources.srcDir(repository.resolve("fixtures"))
    }
}
