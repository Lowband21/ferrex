@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.util.Util

/** Match the normalized primary language used by Media3's preferred-language selection. Intent bytes stay unchanged. */
internal fun playbackLanguageMatches(actual: String?, preferred: String?): Boolean {
    if (preferred == null) return true
    val expected = Util.normalizeLanguageCode(preferred)?.takeIf(String::isNotBlank) ?: return false
    if (actual == null) return false
    val candidate = Util.normalizeLanguageCode(actual)?.takeIf(String::isNotBlank) ?: return false
    return candidate == expected || candidate.substringBefore('-') == expected.substringBefore('-')
}
