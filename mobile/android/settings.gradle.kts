pluginManagement {
    // The landing gate can start Gradle directly, bypassing the POSIX wrapper.
    val testTask = Regex("test|test.*UnitTest|compile.*UnitTest.*|check|dependencyInsight|dependencies")
    val testBuild = gradle.startParameter.taskNames.any { it.substringAfterLast(':').matches(testTask) }
    val explicitCache = providers.environmentVariable("FERREX_ANDROID_TEST_CACHE").orNull
    val cache = when {
        !explicitCache.isNullOrEmpty() -> File(explicitCache)
        testBuild -> {
            val pin = file("gradle/test-cache/cache.sha256").readText().trim()
            val snapshot = File(pin.substringAfterLast(' '))
            if (providers.environmentVariable("FERREX_DEV_COMMIT").isPresent && !snapshot.isDirectory) {
                error("Missing Android test cache $snapshot. See mobile/android/README.md to prepare it.")
            }
            snapshot.takeIf { it.isDirectory }
        }
        else -> null
    }
    if (cache != null) {
        gradle.startParameter.isOffline = true
        gradle.extra["ferrexAndroidTestCache"] = cache
        logger.lifecycle("Android unit tests use the offline repository in $cache")
    }
    repositories {
        if (cache != null) {
            maven(File(cache, "maven")) {
                metadataSources {
                    gradleMetadata()
                    mavenPom()
                }
            }
        } else {
            google {
                content {
                    includeGroupByRegex("com\\.android.*")
                    includeGroupByRegex("com\\.google.*")
                    includeGroupByRegex("androidx.*")
                }
            }
            mavenCentral()
            gradlePluginPortal()
        }
    }
}

@Suppress("UnstableApiUsage")
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        val cache = gradle.extra.properties["ferrexAndroidTestCache"] as? File
        if (cache != null) {
            // The lock contains the metadata Gradle selected. For modules
            // publishing Gradle metadata that can be just the .module file.
            maven(File(cache, "maven")) {
                metadataSources {
                    gradleMetadata()
                    mavenPom()
                }
            }
        } else {
            google()
            mavenCentral()
        }
    }
}

rootProject.name = "FerrexAndroid"
include(":app")
include(":decoder-ffmpeg")
include(":presentation-ffi")

include(":connectivity-ffi")
