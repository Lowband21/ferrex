package com.ferrex.android.ui.components

import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import java.io.IOException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ImageDeliveryRetriesTest {
    private val key = ImageRequestKey("10000000-0000-4000-8000-000000000011", BrowseImageCategory.Poster)
    private val ready = ImageResolution.Ready(key, "https://server.test/api/v1/images/blob/one", "one")
    private val resolver = object : ImageResolver {
        override suspend fun resolveImages(scope: ServerCacheScope, requestedKeys: Collection<ImageRequestKey>) = mapOf(key to ready)
        override suspend fun retryPendingOrFailed(scope: ServerCacheScope, visibleKeys: Collection<ImageRequestKey>) =
            error("A download miss should not cause another ordinary manifest request")
    }

    @After fun clear() = ContentAccessAuthority.publish(null, null, null, 0)

    private fun http(code: Int, after: String = "0") = coil.network.HttpException(
        okhttp3.Response.Builder().request(okhttp3.Request.Builder().url(ready.url).build())
            .protocol(okhttp3.Protocol.HTTP_1_1).code(code).message("fixture").header("Retry-After", after).build()
    )

    @Test fun deliveryRespectsRetryAfterRefusalAndAuthentication() = runTest {
        val scope = verifiedTestScope("https://server.test", "user")
        val controller = ImageResolutionController(resolver, backgroundScope, clockMillis = { currentTime })
        controller.setVisibleImages(scope, listOf(key))
        runCurrent()
        val owner = ImageDeliveryRetries(scope, controller, backgroundScope) { currentTime }
        val busy = owner.Display(ready)
        val refused = owner.Display(ready)
        val unauthorized = owner.Display(ready)
        val cancelled = owner.Display(ready)
        val successful = owner.Display(ready)
        busy.error(0, http(429, "12"))
        refused.error(0, http(403))
        unauthorized.error(0, http(401))
        cancelled.error(0, kotlinx.coroutines.CancellationException())
        successful.error(0, IOException())
        successful.success(0)
        owner.wake(restored = false)
        advanceTimeBy(5000)
        assertEquals(0, unauthorized.attempt)
        owner.wake(restored = true)
        advanceTimeBy(6999)
        assertEquals(0, busy.attempt)
        assertEquals(1, unauthorized.attempt)
        unauthorized.success(1)
        advanceTimeBy(2)
        assertEquals(1, busy.attempt)
        assertEquals(0, refused.attempt)
        assertEquals(0, cancelled.attempt)
        assertEquals(0, successful.attempt)
        assertFalse(cancelled.failed)
        assertFalse(successful.failed)
        owner.close()
        controller.close()
    }

    @Test fun duplicateCardsShareTheDownloadSlotUntilCompletionOrDisposal() = runTest {
        val scope = verifiedTestScope("https://server.test", "user")
        val controller = ImageResolutionController(resolver, backgroundScope, clockMillis = { currentTime })
        controller.setVisibleImages(scope, listOf(key))
        runCurrent()
        val owner = ImageDeliveryRetries(scope, controller, backgroundScope) { currentTime }
        val copies = List(3) { owner.Display(ready) }
        copies.forEach { it.error(0, IOException()) }
        owner.wake(restored = true)
        advanceTimeBy(1000)
        copies.single { it.attempt == 1 }.dispose()
        advanceTimeBy(1000)
        assertEquals(2, copies.sumOf { it.attempt })
        copies.forEach { it.success(1) }
        advanceTimeBy(1000)
        assertTrue(copies.all { it.attempt == 1 })
        owner.close()
        controller.close()
    }

    @Test fun retriesAreBoundedAndOnlyCurrentFailuresWakeOnRestoration() = runTest {
        val scope = verifiedTestScope("https://server.test", "user")
        val controller = ImageResolutionController(resolver, backgroundScope, clockMillis = { currentTime })
        controller.setVisibleImages(scope, listOf(key))
        runCurrent()
        val owner = ImageDeliveryRetries(scope, controller, backgroundScope) { currentTime }
        val failed = owner.Display(ready)
        val gone = owner.Display(ready)
        val loaded = owner.Display(ready)
        gone.error(0, IOException())
        gone.dispose()
        repeat(4) { attempt ->
            failed.error(attempt, IOException())
            advanceTimeBy(5000)
        }
        assertEquals(3, failed.attempt)
        assertTrue(failed.failed)
        owner.wake(restored = true)
        advanceTimeBy(10)
        assertEquals(4, failed.attempt)
        assertFalse(failed.failed)
        assertEquals(0, loaded.attempt)
        assertEquals(0, gone.attempt)
        failed.error(3, IOException())
        assertFalse(failed.failed)
        failed.error(4, IOException())
        verifiedTestScope("https://server.test", "other")
        owner.wake(restored = true)
        advanceTimeBy(5000)
        assertEquals(4, failed.attempt)
        owner.close()
        controller.close()
    }
}
