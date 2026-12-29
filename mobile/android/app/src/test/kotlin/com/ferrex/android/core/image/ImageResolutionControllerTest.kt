package com.ferrex.android.core.image

import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.UUID

@OptIn(ExperimentalCoroutinesApi::class)
class ImageResolutionControllerTest {
    private val scope = ServerCacheScope.from("http://ferrex.local", "user-1")
    private val otherScope = ServerCacheScope.from("http://ferrex.example", "user-1")

    @Test
    fun initialResolveBatchesVisibleKeysAndPublishesRetryState() = runTest {
        val resolver = FakeImageResolver()
        val ready = key(1, BrowseImageCategory.Poster)
        val pending = key(2, BrowseImageCategory.Backdrop)
        resolver.resolveResults += mapOf(
            ready to ready(ready, "ready-token"),
            pending to pending(pending, retryAfterMillis = 1_000L),
        )
        val controller = controller(resolver)

        controller.setVisibleImages(scope, listOf(ready, pending, ready))
        runCurrent()

        assertEquals(listOf(listOf(ready, pending)), resolver.resolveRequests)
        assertEquals("ready-token", (controller.state.value.resolutions[ready] as ImageResolution.Ready).token)
        assertEquals(1_000L, (controller.state.value.resolutions[pending] as ImageResolution.Pending).retryAfterMillis)
        assertEquals(1_000L, controller.state.value.scheduledRetryAtMillis)
        controller.close()
    }

    @Test
    fun pendingArtworkRetriesAfterServerDelayAndBecomesReady() = runTest {
        val resolver = FakeImageResolver()
        val image = key(3, BrowseImageCategory.Poster)
        resolver.resolveResults += mapOf(image to pending(image, retryAfterMillis = 1_000L))
        resolver.retryResults += mapOf(image to ready(image, "resolved-token"))
        val controller = controller(resolver)

        controller.setVisibleImages(scope, listOf(image))
        runCurrent()
        advanceTimeBy(999L)
        runCurrent()

        assertTrue(resolver.retryRequests.isEmpty())

        advanceTimeBy(1L)
        runCurrent()

        assertEquals(listOf(listOf(image)), resolver.retryRequests)
        assertEquals("resolved-token", (controller.state.value.resolutions[image] as ImageResolution.Ready).token)
        assertNull(controller.state.value.scheduledRetryAtMillis)
        controller.close()
    }

    @Test
    fun staleReadyArtStaysVisibleUntilAFreshLookupReplacesOnlyItsToken() = runTest {
        val resolver = FakeImageResolver()
        val image = key(4, BrowseImageCategory.Episode)
        val other = key(5, BrowseImageCategory.Poster)
        val stale = ready(image, "cached-token", stale = true, offlineMessage = "offline")
        val fresh = ready(image, "new-token")
        resolver.resolveResults += mapOf(image to stale, other to ready(other, "healthy"))
        resolver.resolveResults += mapOf(image to fresh)
        val controller = controller(resolver)

        controller.setVisibleImages(scope, listOf(image, other))
        advanceTimeBy(4_999)
        assertEquals(stale, controller.state.value.resolutionFor(image))
        assertEquals(5_000L, controller.state.value.scheduledRetryAtMillis)
        assertEquals(1, resolver.resolveRequests.size)

        advanceTimeBy(1)
        runCurrent()
        assertEquals(listOf(listOf(image, other), listOf(image)), resolver.resolveRequests)
        assertTrue(resolver.retryRequests.isEmpty())
        assertEquals(fresh, controller.state.value.resolutionFor(image))
        assertEquals(ready(other, "healthy"), controller.state.value.resolutionFor(other))
        assertNull(controller.state.value.scheduledRetryAtMillis)
        controller.close()
    }

    @Test
    fun prolongedOutageBoundsCachedPosterRetriesAndResumeCanRecover() = runTest {
        val resolver = FakeImageResolver()
        val poster = key(40, BrowseImageCategory.Poster)
        val stale = ready(poster, "cached", stale = true, offlineMessage = "offline")
        repeat(4) { resolver.resolveResults += mapOf(poster to stale) }
        resolver.resolveResults += mapOf(poster to ready(poster, "cached"))
        val controller = controller(resolver)

        controller.setVisibleImages(scope, listOf(poster))
        advanceTimeBy(60_000)
        assertEquals(4, resolver.resolveRequests.size)
        assertEquals(stale, controller.state.value.resolutionFor(poster))
        assertNull(controller.state.value.scheduledRetryAtMillis)

        controller.retryVisibleNow(restored = false)
        runCurrent()
        assertEquals(5, resolver.resolveRequests.size)
        assertEquals(ready(poster, "cached"), controller.state.value.resolutionFor(poster))
        assertNull(controller.state.value.scheduledRetryAtMillis)
        assertTrue(resolver.retryRequests.isEmpty())
        controller.close()
    }

    @Test
    fun failedMissingAndInvalidVisibleKeysRetryWithoutInvalidUuidPoisoningLoop() = runTest {
        val resolver = FakeImageResolver()
        val failed = key(5, BrowseImageCategory.Profile)
        val missing = key(6, BrowseImageCategory.Backdrop)
        val invalid = ImageRequestKey("not-a-uuid", BrowseImageCategory.Poster)
        resolver.resolveResults += mapOf(
            failed to ImageResolution.Failed(failed, reason = "profile missing", retryable = true),
            invalid to ImageResolution.Placeholder(invalid, reason = "Image iid is not a valid UUID"),
        )
        resolver.retryResults += mapOf(
            failed to ready(failed, "failed-recovered"),
            missing to ready(missing, "missing-recovered"),
        )
        val controller = controller(resolver)

        controller.setVisibleImages(scope, listOf(failed, missing, invalid))
        runCurrent()

        assertEquals(5_000L, controller.state.value.scheduledRetryAtMillis)
        assertEquals("placeholder", controller.state.value.resolutions[invalid]?.label)

        advanceTimeBy(5_000L)
        runCurrent()

        assertEquals(listOf(listOf(failed, missing)), resolver.retryRequests)
        assertEquals("failed-recovered", (controller.state.value.resolutions[failed] as ImageResolution.Ready).token)
        assertEquals("missing-recovered", (controller.state.value.resolutions[missing] as ImageResolution.Ready).token)
        assertEquals("placeholder", controller.state.value.resolutions[invalid]?.label)
        assertNull(controller.state.value.scheduledRetryAtMillis)
        controller.close()
    }

    @Test
    fun scopeAndKeyChangesCancelScheduledRetries() = runTest {
        val resolver = FakeImageResolver()
        val oldImage = key(7, BrowseImageCategory.Poster)
        val newImage = key(8, BrowseImageCategory.Poster)
        resolver.resolveResults += mapOf(oldImage to pending(oldImage, retryAfterMillis = 1_000L))
        resolver.resolveResults += mapOf(newImage to ready(newImage, "new-token"))
        val controller = controller(resolver)

        controller.setVisibleImages(scope, listOf(oldImage))
        runCurrent()
        controller.setVisibleImages(otherScope, listOf(newImage))
        runCurrent()
        advanceTimeBy(1_000L)
        runCurrent()

        assertEquals(listOf(listOf(oldImage), listOf(newImage)), resolver.resolveRequests)
        assertTrue(resolver.retryRequests.isEmpty())
        assertFalse(controller.state.value.resolutions.containsKey(oldImage))
        assertEquals("new-token", (controller.state.value.resolutions[newImage] as ImageResolution.Ready).token)
        controller.close()
    }

    @Test
    fun readyResolutionsSurviveVisibleWindowChanges() = runTest {
        val resolver = FakeImageResolver()
        val first = key(9, BrowseImageCategory.Poster)
        val retained = key(10, BrowseImageCategory.Poster)
        val added = key(11, BrowseImageCategory.Poster)
        resolver.resolveResults += mapOf(
            first to ready(first, "first-token"),
            retained to ready(retained, "retained-token"),
        )
        val controller = controller(resolver)

        controller.setVisibleImages(scope, listOf(first, retained))
        runCurrent()
        controller.setVisibleImages(scope, listOf(retained, added))

        val immediate = controller.state.value
        assertFalse(immediate.resolutions.containsKey(first))
        assertEquals("retained-token", (immediate.resolutions[retained] as ImageResolution.Ready).token)
        assertNull(immediate.resolutions[added])
        controller.close()
    }

    @Test fun boundedReadyRetentionEvictsOldEntriesWithoutDiscardingTheCurrentWindow() = runTest {
        val resolver = FakeImageResolver()
        val keys = (20..22).map { key(it, BrowseImageCategory.Poster) }
        val controller = ImageResolutionController(resolver, backgroundScope, maximumReadyEntries = 2)
        keys.forEach { key ->
            resolver.resolveResults += mapOf(key to ready(key, key.iid))
            controller.setVisibleImages(scope, listOf(key)); runCurrent()
        }
        controller.setVisibleImages(scope, listOf(keys.first()))
        assertNull(controller.state.value.resolutions[keys.first()])
        controller.setVisibleImages(scope, listOf(keys.last()))
        assertNotNull(controller.state.value.resolutions[keys.last()])
        controller.close()
    }

    @Test fun overlappingWindowsKeepDeadlinesAndWaitForRenewalAfter401() = runTest {
        val backdrop = key(35, BrowseImageCategory.Backdrop)
        val expired = key(36, BrowseImageCategory.Poster)
        val neighbour = key(37, BrowseImageCategory.Poster)
        val resolver = FakeImageResolver()
        resolver.resolveResults += mapOf(
            backdrop to pending(backdrop, 7000),
            expired to ImageResolution.Failed(expired, "renew", retryable = false, requiresAuthentication = true),
        )
        resolver.resolveResults += mapOf(neighbour to ready(neighbour, "neighbour"))
        resolver.retryResults += mapOf(expired to ready(expired, "renewed"))
        resolver.retryResults += mapOf(backdrop to ready(backdrop, "prepared"))
        val controller = controller(resolver)
        controller.setVisibleImages(scope, listOf(backdrop, expired))
        advanceTimeBy(3000)
        controller.setVisibleImages(scope, listOf(expired, backdrop, neighbour))
        runCurrent()
        assertEquals(listOf(neighbour), resolver.resolveRequests.last())
        controller.retryVisibleNow(restored = false)
        advanceTimeBy(1000)
        assertTrue(resolver.retryRequests.isEmpty())
        controller.retryVisibleNow()
        runCurrent()
        assertEquals(listOf(listOf(expired)), resolver.retryRequests)
        assertEquals(7000L, controller.state.value.scheduledRetryAtMillis)
        advanceTimeBy(3001)
        assertEquals(listOf(backdrop), resolver.retryRequests.last())
        assertTrue(controller.state.value.resolutions.values.all { it is ImageResolution.Ready })
        controller.close()
    }

    @Test fun anExplicitWakeStillHonoursServerRetryAfter() = runTest {
        val poster = key(39, BrowseImageCategory.Poster)
        val resolver = FakeImageResolver()
        resolver.resolveResults += mapOf(poster to ImageResolution.Failed(
            poster, "busy", retryable = true, retryNotBeforeMillis = 12_000,
        ))
        resolver.retryResults += mapOf(poster to ready(poster, "new"))
        val controller = controller(resolver)
        controller.setVisibleImages(scope, listOf(poster))
        advanceTimeBy(6000)
        controller.retryVisibleNow()
        advanceTimeBy(5999)
        assertTrue(resolver.retryRequests.isEmpty())
        advanceTimeBy(2)
        assertEquals(listOf(listOf(poster)), resolver.retryRequests)
        controller.close()
    }

    @Test fun aPendingBackdropCannotPostponeAnotherKeysDeadline() = runTest {
        val poster = key(30, BrowseImageCategory.Poster)
        val backdrop = key(31, BrowseImageCategory.Backdrop)
        val resolver = FakeImageResolver()
        resolver.resolveResults += mapOf(
            poster to ImageResolution.Failed(poster, "temporary", retryable = true),
            backdrop to pending(backdrop, 1000),
        )
        for (second in 2L..5L) {
            resolver.retryResults += mapOf(backdrop to ImageResolution.Pending(backdrop, 1000, second * 1000))
        }
        resolver.retryResults += mapOf(poster to ready(poster, "poster"), backdrop to ready(backdrop, "backdrop"))
        val controller = controller(resolver)
        controller.setVisibleImages(scope, listOf(poster, backdrop))
        advanceTimeBy(5000)
        runCurrent()
        assertEquals(List(4) { listOf(backdrop) } + listOf(listOf(poster, backdrop)), resolver.retryRequests)
        assertEquals("poster", (controller.state.value.resolutions[poster] as ImageResolution.Ready).token)
        assertNull(controller.state.value.scheduledRetryAtMillis)
        controller.close()
    }

    @Test fun sameKeyCannotRetainAnotherAccountsReadyToken() = runTest {
        val poster = key(32, BrowseImageCategory.Poster)
        val resolver = FakeImageResolver()
        resolver.resolveResults += mapOf(poster to ready(poster, "old"))
        val controller = controller(resolver)
        controller.setVisibleImages(scope, listOf(poster))
        runCurrent()
        val next = ServerCacheScope.from(scope.canonicalServerUrl, "another-user")
        controller.setVisibleImages(next, listOf(poster))
        assertNull(controller.state.value.resolutionFor(poster))
        controller.close()
    }

    @Test fun badBlobRechecksOnlyItsOwnTokenOnceAndRejectsLateCallbacks() = runTest {
        val poster = key(33, BrowseImageCategory.Poster)
        val other = key(34, BrowseImageCategory.Poster)
        val old = ready(poster, "bad")
        val resolver = FakeImageResolver()
        resolver.resolveResults += mapOf(poster to old, other to ready(other, "good"))
        resolver.resolveResults += mapOf(poster to ready(poster, "replacement"))
        val controller = controller(resolver)
        controller.setVisibleImages(scope, listOf(poster, other))
        runCurrent()
        repeat(3) { controller.checkToken(old) }
        advanceTimeBy(100)
        runCurrent()
        assertEquals("replacement", (controller.state.value.resolutionFor(poster) as ImageResolution.Ready).token)
        controller.checkToken(old)
        controller.retryVisibleNow()
        advanceTimeBy(5000)
        assertEquals(listOf(listOf(poster, other), listOf(poster)), resolver.resolveRequests)
        assertTrue(resolver.retryRequests.isEmpty())
        controller.close()
    }

    @Test fun unchangedBrokenTokenStopsAndAResolverExceptionCanRecover() = runTest {
        val poster = key(35, BrowseImageCategory.Poster)
        val bad = ready(poster, "bad")
        val resolver = FakeImageResolver()
        resolver.throwOnce = true
        resolver.retryResults += mapOf(poster to bad)
        resolver.resolveResults += mapOf(poster to bad)
        val controller = controller(resolver)
        controller.setVisibleImages(scope, listOf(poster))
        runCurrent()
        assertEquals(5000L, controller.state.value.scheduledRetryAtMillis)
        advanceTimeBy(5001)
        assertEquals(bad, controller.state.value.resolutionFor(poster))
        controller.checkToken(bad)
        advanceTimeBy(30_000)
        assertTrue(controller.state.value.resolutionFor(poster) is ImageResolution.Placeholder)
        assertEquals(2, resolver.resolveRequests.size)
        assertEquals(1, resolver.retryRequests.size)
        controller.close()
    }

    private fun TestScope.controller(resolver: ImageResolver): ImageResolutionController = ImageResolutionController(
        resolver = resolver,
        coroutineScope = backgroundScope,
        retryPolicy = ImageResolutionRetryPolicy(
            failedOrMissingRetryDelayMillis = 5_000L,
            minimumPendingRetryDelayMillis = 0L,
        ),
        clockMillis = { currentTime },
    )

    private class FakeImageResolver : ImageResolver {
        var throwOnce = false
        val resolveRequests = mutableListOf<List<ImageRequestKey>>()
        val retryRequests = mutableListOf<List<ImageRequestKey>>()
        val resolveResults = mutableListOf<Map<ImageRequestKey, ImageResolution>>()
        val retryResults = mutableListOf<Map<ImageRequestKey, ImageResolution>>()

        override suspend fun resolveImages(
            scope: ServerCacheScope,
            requestedKeys: Collection<ImageRequestKey>,
        ): Map<ImageRequestKey, ImageResolution> {
            resolveRequests += requestedKeys.toList()
            if (throwOnce) {
                throwOnce = false
                throw java.io.IOException("Interrupted read")
            }
            return if (resolveResults.isEmpty()) emptyMap() else resolveResults.removeAt(0)
        }

        override suspend fun retryPendingOrFailed(
            scope: ServerCacheScope,
            visibleKeys: Collection<ImageRequestKey>,
        ): Map<ImageRequestKey, ImageResolution> {
            retryRequests += visibleKeys.toList()
            return if (retryResults.isEmpty()) emptyMap() else retryResults.removeAt(0)
        }
    }

    private fun key(seed: Int, category: BrowseImageCategory): ImageRequestKey =
        ImageRequestKey(UUID(0L, seed.toLong()).toString(), category)

    private fun ready(
        key: ImageRequestKey,
        token: String,
        stale: Boolean = false,
        offlineMessage: String? = null,
    ): ImageResolution.Ready = ImageResolution.Ready(
        key = key,
        url = "http://ferrex.local/api/v1/images/blob/$token",
        token = token,
        stale = stale,
        offlineMessage = offlineMessage,
    )

    private fun pending(key: ImageRequestKey, retryAfterMillis: Long): ImageResolution.Pending = ImageResolution.Pending(
        key = key,
        retryAfterMillis = retryAfterMillis,
        retryAtMillis = retryAfterMillis,
    )
}
