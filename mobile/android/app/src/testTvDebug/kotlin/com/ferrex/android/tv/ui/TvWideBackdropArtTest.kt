package com.ferrex.android.tv.ui

import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtDisplaySize
import com.ferrex.android.core.mediaart.MediaArtGrounding
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

/** The remembered TvBackdrop inputs must equal what the old inline per-recomposition code built. */
class TvWideBackdropArtTest {
    private val scope = ServerCacheScope.from("http://ferrex.local/", "user-1")

    @Test
    fun artMatchesTheInlineConstructionForFixedAndMeasuredAspects() {
        val key = ImageRequestKey("00000000-0000-0000-0000-00000000abcd", BrowseImageCategory.Backdrop)
        for (aspect in listOf(16f / 9f, 312f / 87f)) {
            val inline = MediaArtObject.forCategory(
                BrowseImageCategory.Backdrop,
                request = MediaArtRequest(key, "/backdrop.jpg"),
                fallbackLabel = "Artwork not loaded",
                grounding = MediaArtGrounding.Flat,
            ).copy(displaySize = MediaArtDisplaySize(aspectRatio = aspect))
            assertEquals(inline, wideBackdropArt(key, "/backdrop.jpg", "Artwork not loaded", aspect))
        }
    }

    @Test
    fun fallbackIsTheRuntimeFallbackOnlyForPendingAndFailed() {
        // A poster-category key has a non-null IID fallback, so presence is observable.
        val key = ImageRequestKey("00000000-0000-0000-0000-00000000abcd", BrowseImageCategory.Poster)
        val resolutions: List<ImageResolution?> = listOf(
            ImageResolution.Ready(key, "http://ferrex.local/api/v1/images/blob/token-a", "token-a"),
            ImageResolution.Pending(key, retryAfterMillis = 500, retryAtMillis = 1_500),
            ImageResolution.Failed(key, reason = "unavailable", retryable = true),
            ImageResolution.Placeholder(key, reason = "none"),
            null,
        )
        for (resolution in resolutions) {
            val inline = if (resolution is ImageResolution.Pending || resolution is ImageResolution.Failed) {
                runtimeFallback(scope.canonicalServerUrl, key, null)
            } else null
            val needsFallback = resolution is ImageResolution.Pending || resolution is ImageResolution.Failed
            val remembered = wideBackdropFallback(needsFallback, scope.canonicalServerUrl, key, null)
            assertEquals(inline, remembered)
            if (needsFallback) assertNotNull(remembered) else assertNull(remembered)
        }
    }
}
