package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.CachedBrowseProjection
import com.ferrex.android.core.browse.seriesFixtureBundle
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.library.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer

@OptIn(ExperimentalCoroutinesApi::class)
class MediaCardSummaryControllerTest {
    private val id = CollectionMediaId("series", "01a114a6-39c2-7210-9325-c1d84c7e0a33")
    private val binding = MediaCardBinding(CollectionAuthority("http://server", "user", "session", "grant", 1), "collection", 1)
    @Test fun reopenedCollectionUsesAdmittedCardsAheadOfResidentMetadataAndCannotReviveDeniedSummary() = runTest {
        val library = LibraryInfo("30000000-0000-4000-8000-000000000001", "Series", LibraryKind.Series)
        val cached = CachedSeriesLibrary(library, SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(
            ByteBuffer.wrap(seriesFixtureBundle(library.id, listOf(id.id))), id.id).getOrThrow()))
        val resident = LibraryRepositoryState(seriesLibraries = listOf(cached))
        val member = CollectionMember(id.itemKey, id, "Saved title", position = 0)
        var projection = CachedBrowseProjection(resident)
        assertNull(projection.cardForMember(member)!!.imageKey)
        var active = binding
        var denied = false
        var reads = 0
        val poster = "40000000-0000-4000-8000-000000000001"
        val backdrop = "50000000-0000-4000-8000-000000000001"
        val resolver = object : CollectionOccurrenceResolver {
            override suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult> = error("Reopening must not hydrate extended details")
            override suspend fun resolveCards(authority: CollectionAuthority, ids: List<CollectionMediaId>): ApiResult<List<CollectionCardSummary>> {
                reads++
                assertEquals(active.authority, authority)
                assertEquals(listOf(id), ids)
                return ApiResult.Success(listOf(if (denied) CollectionCardSummary(id) else CollectionCardSummary(id, library.id,
                    CardSummaryFacts("Current title", 2020, "Current synopsis", poster, backdrop))))
            }
        }
        val controller = MediaCardSummaryController(resolver) { it == active }
        controller.load(binding, listOf(id))
        val first = projection.cardForMember(member, controller.state.value.cards)!!
        assertEquals("Current title", first.title)
        assertEquals(poster, first.imageKey!!.iid)
        assertEquals(backdrop, first.backdropKey!!.iid)
        assertEquals("Current synopsis", projection.presentation(first, controller.state.value.cards)!!.synopsis)

        controller.bind(null) // Close the inspection; no staged search row survives reopen.
        projection = CachedBrowseProjection(resident)
        controller.load(binding, listOf(id))
        val reopened = projection.cardForMember(member, controller.state.value.cards)!!
        assertEquals(first, reopened)
        assertEquals("2020", projection.presentation(reopened, controller.state.value.cards)!!.year)
        assertEquals(2, reads)

        active = binding.copy(authority = binding.authority.copy(contentAccessEpoch = 2))
        controller.bind(active)
        assertTrue(controller.state.value.cards.isEmpty())
        denied = true
        controller.load(active, listOf(id))
        assertTrue(id in controller.state.value.cards)
        assertNull(projection.cardForMember(member, controller.state.value.cards))
        assertNull(projection.presentation(reopened, controller.state.value.cards))
        assertEquals(3, reads)
    }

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
