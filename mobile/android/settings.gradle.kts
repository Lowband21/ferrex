pluginManagement {
    repositories {
        val cache = providers.environmentVariable("FERREX_ANDROID_TEST_CACHE").orNull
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
        val cache = providers.environmentVariable("FERREX_ANDROID_TEST_CACHE").orNull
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
