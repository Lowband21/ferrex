package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.detail.DetailLoadResult
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class MediaCardSummaryControllerTest {
    private val id = CollectionMediaId("series", "01a114a6-39c2-7210-9325-c1d84c7e0a33")
    private val binding = MediaCardBinding(CollectionAuthority("http://server", "user", "session", "grant", 1), "collection", 1)
    @Test fun failedCardsStayRetryableAndSuccessfulCardsAreRetainedWithoutDetailReads() = runTest {
        var fail = true
        var reads = 0
        val resolver = object : CollectionOccurrenceResolver {
            override suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult> = error("Rendering must not read extended details")
            override suspend fun resolveCards(authority: CollectionAuthority, ids: List<CollectionMediaId>): ApiResult<List<CollectionCardSummary>> {
                reads++
                assertEquals(listOf(id), ids)
                return if (fail) ApiResult.NetworkError("offline") else ApiResult.Success(listOf(CollectionCardSummary(id, "library", CardSummaryFacts("The Good Place"))))
            }
        }
        val controller = MediaCardSummaryController(resolver) { it == binding }
        controller.load(binding, listOf(id))
        assertNotNull(controller.state.value.error)
        assertTrue(controller.state.value.cards.isEmpty())
        assertFalse(controller.state.value.loading)
        fail = false
        controller.load(binding, listOf(id))
        assertNull(controller.state.value.error)
        assertEquals("The Good Place", controller.state.value.cards[id]!!.summary!!.title)
        controller.load(binding, listOf(id))
        assertEquals(2, reads)
    }
    @Test fun lateResultFromPreviousCollectionOrAuthorityCannotPublish() = runTest {
        val release = CompletableDeferred<Unit>()
        var current = binding
        val resolver = object : CollectionOccurrenceResolver {
            override suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult> = error("No detail read")
            override suspend fun resolveCards(authority: CollectionAuthority, ids: List<CollectionMediaId>): ApiResult<List<CollectionCardSummary>> {
                release.await()
                return ApiResult.Success(listOf(CollectionCardSummary(id, "library", CardSummaryFacts("Old result"))))
            }
        }
        val controller = MediaCardSummaryController(resolver) { it == current }
        val read = launch { controller.load(binding, listOf(id)) }
        runCurrent()
        assertTrue(controller.state.value.loading)
        current = binding.copy(authority = binding.authority.copy(sessionKey = "replacement"))
        controller.bind(current)
        release.complete(Unit); read.join()
        assertEquals(current, controller.state.value.binding)
        assertTrue(controller.state.value.cards.isEmpty())
        assertNull(controller.state.value.error)
    }
}
