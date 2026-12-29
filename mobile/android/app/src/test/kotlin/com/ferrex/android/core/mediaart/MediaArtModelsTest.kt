package com.ferrex.android.core.mediaart

import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.MobileMediaCardPresenter
import com.ferrex.android.ui.components.MobileMediaWatchState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.UUID

class MediaArtModelsTest {
    @Test
    fun focusKeysMatchThePerInstancePatternOutput() {
        val parts = listOf("", "plain", "with space", "tab\tand\nline", "a::b", "x#2", "##", "ünïcödé", "東京", "\uD83C\uDFAC",
            "--__::", "a/b?c=d&e", "  runs   of   spaces  ", "movie:560a93a4-1098-54e1-a98b-a2a34a4c19be#3", "\u0000ctl")
        for (surface in parts) for (item in parts) {
            assertEquals(listOf(surface, item).joinToString(":").replace(Regex("[^A-Za-z0-9:_-]+"), "-"),
                MediaArtTargetIdentity(surface, item, "label").focusKey)
        }
        val ids = parts + parts.take(4)
        MediaRailIdentityResolver.assign("rail key#1", ids).forEach { identity ->
            assertEquals(listOf("rail key#1", identity.renderKey).joinToString(":").replace(Regex("[^A-Za-z0-9:_#-]+"), "-"), identity.focusKey)
        }
        assertEquals("rail-key#1:plain#2", MediaRailIdentityResolver.assign("rail key#1", listOf("plain", "plain"))[1].focusKey)
        assertEquals("s-1:x-2", MediaArtTargetIdentity("s 1", "x#2", "label").focusKey)
    }

    @Test
    fun boundedBackdropFallbackPreservesRequestTierAndPublicCdnOptIn() {
        BackdropImageSize.entries.forEach { tier ->
            val backdrop = MediaArtObject.forCategory(
                BrowseImageCategory.Backdrop,
                request = MediaArtRequest(ImageRequestKey("backdrop", BrowseImageCategory.Backdrop, tier), "/backdrop.jpg"),
            )
            assertNull(backdrop.runtimeFallback("https://isolated.invalid"))
            assertEquals(
                "https://image.tmdb.org/t/p/${tier.wireName}/backdrop.jpg",
                backdrop.runtimeFallback("https://isolated.invalid", MediaArtFallbackPolicy(allowPublicTmdbCdn = true))?.url,
            )
        }
        val detail = art(BrowseImageCategory.Backdrop, publicFallbackPath = "/detail.jpg")
        assertEquals("https://image.tmdb.org/t/p/original/detail.jpg", detail.runtimeFallback(
            "https://isolated.invalid", MediaArtFallbackPolicy(allowPublicTmdbCdn = true),
        )?.url)
    }

    @Test
    fun posterAndProfileTreatmentsContainWithoutCrop() {
        listOf(BrowseImageCategory.Poster, BrowseImageCategory.Profile).forEach { category ->
            val treatment = MediaArtTreatment.forCategory(category)

            assertEquals(MediaArtFitPolicy.Contain, treatment.fitPolicy)
            assertNull(treatment.cropPolicy)
            assertEquals(category.placeholderAspectRatio, MediaArtDisplaySize.forCategory(category).aspectRatio)
        }
    }

    @Test
    fun backdropAndStillTreatmentsDeclareCropAndFocalPolicy() {
        listOf(BrowseImageCategory.Backdrop, BrowseImageCategory.Episode).forEach { category ->
            val treatment = MediaArtTreatment.forCategory(category)

            assertEquals(MediaArtFitPolicy.ArtDirectedCrop, treatment.fitPolicy)
            assertEquals(MediaArtCropPolicy.CenterCrop, treatment.cropPolicy)
            assertEquals(MediaArtFocalPoint.Center, treatment.cropPolicy?.focalPoint)
        }
    }

    @Test
    fun runtimeFallbackKeepsPosterIidGuardAndDisablesPublicTmdbByDefault() {
        val serverUrl = "http://ferrex.local"
        val poster = art(BrowseImageCategory.Poster, publicFallbackPath = "/poster.jpg")
        val backdrop = art(BrowseImageCategory.Backdrop, publicFallbackPath = "/backdrop.jpg")

        assertEquals(
            "http://ferrex.local/api/v1/images/iid/${poster.requestKey!!.iid}",
            poster.runtimeFallback(serverUrl)?.url,
        )
        assertNull(backdrop.runtimeFallback(serverUrl))

        val allowed = backdrop.runtimeFallback(
            serverUrl,
            MediaArtFallbackPolicy(allowPublicTmdbCdn = true),
        )
        assertNotNull(allowed)
        assertTrue(allowed!!.url.startsWith("https://image.tmdb.org/t/p/"))
    }

    @Test
    fun cachedPostersAndWideCardsKeepTheirImagesWithoutNetworkBadgesOrAnnouncements() {
        for (category in listOf(BrowseImageCategory.Poster, BrowseImageCategory.Backdrop)) {
            val art = art(category)
            val cached = ImageResolution.Ready(
                art.requestKey!!, "http://blob", "token", stale = true, offlineMessage = "Bad Gateway",
            )
            val shown = MediaArtVisualState.from(art, cached) as MediaArtVisualState.Loaded
            assertEquals(cached.url, shown.url)
            assertEquals(cached.label, shown.stateLabel)
            assertTrue(shown.screenshotLabels.isEmpty())
            val card = MobileMediaCardPresenter.state(art, cached, fallback = null, progressLabel = "10 min left")
            assertEquals(listOf("10 min left"), card.visibleBadges)
            assertEquals("Signal. 10 min left", card.contentDescription("Signal", null, null))
        }
    }

    @Test
    fun visualStatesExposeScreenshotableMissingPendingFailedStaleAndLowQualityLabels() {
        val poster = art(BrowseImageCategory.Poster)
        val fallback = MediaArtFallback("http://ferrex.local/api/v1/images/iid/${poster.requestKey!!.iid}", "Poster IID fallback")

        val missing = MediaArtVisualState.from(poster, null) as MediaArtVisualState.Placeholder
        val pending = MediaArtVisualState.from(
            poster,
            ImageResolution.Pending(poster.requestKey!!, retryAfterMillis = 2500, retryAtMillis = 3000),
            fallback,
        ) as MediaArtVisualState.Loaded
        val failed = MediaArtVisualState.from(
            poster,
            ImageResolution.Failed(poster.requestKey!!, reason = "manifest failed", retryable = true),
            fallback,
        ) as MediaArtVisualState.Loaded
        val stale = MediaArtVisualState.from(
            poster,
            ImageResolution.Pending(poster.requestKey!!, retryAfterMillis = 2500, retryAtMillis = 3000, stale = true),
        ) as MediaArtVisualState.Placeholder
        val denied = MediaArtVisualState.from(
            poster,
            ImageResolution.Failed(poster.requestKey!!, "Access refused", retryable = false),
            fallback,
        )
        assertTrue(denied is MediaArtVisualState.Placeholder)
        val noFallbackFailed = MediaArtVisualState.from(
            poster,
            ImageResolution.Failed(poster.requestKey!!, reason = "manifest failed", retryable = true),
        ) as MediaArtVisualState.Placeholder

        assertTrue(missing.screenshotLabels.contains("Missing artwork"))
        assertTrue(pending.screenshotLabels.contains("Pending"))
        assertTrue(pending.screenshotLabels.contains("Low-quality fallback"))
        assertTrue(failed.screenshotLabels.contains("Failed"))
        assertTrue(stale.screenshotLabels.any { it.contains("Stale/offline") })
        assertTrue(noFallbackFailed.label.contains("manifest failed"))
        listOf(missing, pending, failed, stale, noFallbackFailed).forEach { state ->
            assertFalse("${state.stateLabel} should be screenshotable", state.screenshotLabels.isEmpty())
        }
    }

    @Test
    fun mobileCardPresenterExposesArtworkProgressWatchAndActionStates() {
        val poster = art(BrowseImageCategory.Poster)
        val fallback = MediaArtFallback("http://ferrex.local/api/v1/images/iid/${poster.requestKey!!.iid}", "Poster IID fallback")
        val state = MobileMediaCardPresenter.state(
            art = poster,
            resolution = ImageResolution.Pending(poster.requestKey!!, retryAfterMillis = 2500, retryAtMillis = 3000),
            fallback = fallback,
            progressFraction = 0.42f,
            progressLabel = "42% watched • 20 min left",
            watchState = MobileMediaWatchState.InProgress,
            actionLabel = "Open",
            actionRole = FerrexActionRole.Secondary,
        )

        assertTrue(state.visibleBadges.contains("In progress"))
        assertTrue(state.visibleBadges.contains("Pending"))
        assertTrue(state.visibleBadges.contains("Low-quality fallback"))
        assertTrue(state.visibleBadges.contains("Action: Open"))
        assertTrue(state.contentDescription("Signal", "Movie", "Library").contains("42% watched"))
    }

    @Test
    fun railIdentitiesPreserveStableKeysAndDisambiguateDuplicates() {
        val identities = MediaRailIdentityResolver.assign(
            railKey = "continue-watching",
            stableIds = listOf("movie:42", "movie:42", "episode:7", "movie:42"),
        )

        assertEquals(listOf("movie:42", "movie:42#2", "episode:7", "movie:42#3"), identities.map { it.renderKey })
        assertEquals("Signal", identities.first().semanticLabel("Signal"))
        assertEquals("Signal, duplicate 2", identities[1].semanticLabel("Signal"))
        assertTrue(identities[1].focusKey.contains("movie:42#2"))
    }

    private fun art(
        category: BrowseImageCategory,
        publicFallbackPath: String? = null,
    ): MediaArtObject {
        val key = ImageRequestKey(UUID(0L, category.ordinal.toLong() + 1L).toString(), category)
        return MediaArtObject.forCategory(
            category = category,
            request = MediaArtRequest(key, publicFallbackPath),
            fallbackLabel = "Missing ${category.wireName}",
        )
    }
}
