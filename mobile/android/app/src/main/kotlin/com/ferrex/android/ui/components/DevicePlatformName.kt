package com.ferrex.android.ui.components

/** Display-only labels shared by device settings and TV approval. */
internal fun devicePlatformName(platform: String?): String = when (platform?.lowercase()) {
    "android" -> "Android"
    "ios" -> "iOS"
    "tvos" -> "tvOS"
    "macos" -> "macOS"
    "linux" -> "Linux"
    "windows" -> "Windows"
    "web" -> "Web"
    "webos" -> "webOS"
    "tizen" -> "Tizen"
    else -> "Unknown"
}
