@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.channels.channelBinding
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.detail.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Test
import org.junit.Assert.*

class ChannelProgrammeMetadataTest {
    private val binding = channelBinding()
    private val first = CollectionMediaId("movie", "11111111-1111-4111-8111-111111111111")
    private val second = CollectionMediaId("movie", "22222222-2222-4222-8222-222222222222")
    private fun detail(media: CollectionMediaId, owner: String = binding.route.permittedLibraries.first()) = DetailLoadResult.Movie(
        MediaRouteArgs(BrowseMediaType.Movie, media.id, owner, BrowseSourceSurface.LibraryGrid),
        MovieDetail(media.id, owner, "QA movie", null, null, null, null, null, null, emptyList(), null, null, null,
            null, null, DetailImageSet()))

    @Test fun retiredCurrentCallbackCannotPublishEvenWhenItsReadIgnoresCancellation() = runTest {
        val old = ProgrammeMetadataDemand(binding, "turn-one", listOf(first))
        val next = old.copy(visit = "turn-two", media = listOf(second))
        var current: ProgrammeMetadataDemand? = old
        val gate = CompletableDeferred<Unit>()
        val metadata = ChannelProgrammeMetadata({ _, media ->
            if (media == first) withContext(NonCancellable) { gate.await() }
            ApiResult.Success(detail(media))
        }, { current == it })
        val pending = launch { metadata.load(old) }; runCurrent()
        current = next
        metadata.load(next)
        pending.cancel(); gate.complete(Unit); runCurrent()
        assertNull(metadata.read(binding, first))
        assertNotNull(metadata.read(binding, second))
        assertEquals(1L, metadata.revisions.value)
    }

    @Test fun changedContentGrantDropsTheOldReplyAndTheSuccessfulCache() = runTest {
        val old = ProgrammeMetadataDemand(binding, "visit", listOf(first))
        var current: ProgrammeMetadataDemand? = old
        val gate = CompletableDeferred<Unit>()
        val metadata = ChannelProgrammeMetadata({ _, media -> gate.await(); ApiResult.Success(detail(media)) }, { current == it })
        val pending = launch { metadata.load(old) }; runCurrent()
        current = old.copy(binding = binding.copy(policyRevision = binding.policyRevision + 1))
        gate.complete(Unit); pending.join()
        assertNull(metadata.read(binding, first))
        assertEquals(0L, metadata.revisions.value)
        metadata.load(current)
        assertNotNull(metadata.read(current!!.binding, first))
        assertNull(metadata.read(binding, first))
    }

    @Test fun successfulMetadataIsReusedAcrossCurrentNextVisitsButNotAcrossAccountBinding() = runTest {
        var current = ProgrammeMetadataDemand(binding, "one", listOf(first))
        var reads = 0
        val metadata = ChannelProgrammeMetadata({ _, media -> reads++; ApiResult.Success(detail(media)) }, { it == current })
        metadata.load(current)
        metadata.load(current)
        current = current.copy(visit = "two")
        metadata.load(current)
        assertEquals(1, reads)
        current = current.copy(binding = channelBinding(login = "another-account-session"))
        metadata.load(current)
        assertEquals(2, reads)
    }

    @Test fun readBudgetAndConcurrencyStayBoundedAndErrorsDoNotLoop() = runTest {
        val current = ProgrammeMetadataDemand(binding, "many", (1..40).map { CollectionMediaId("movie", java.util.UUID(0, it.toLong()).toString()) })
        var reads = 0; var active = 0; var peak = 0
        val metadata = ChannelProgrammeMetadata({ _, _ ->
            reads++; active++; peak = maxOf(peak, active)
            delay(20); active--
            ApiResult.NetworkError("QA unavailable")
        }, { it == current })
        metadata.load(current)
        metadata.load(current)
        assertEquals(24, reads)
        assertEquals(3, peak)
        assertEquals(0L, metadata.revisions.value)
    }

    @Test fun explicitReloadAndConnectionRecoveryRetryMissingFactsWithoutRefetchingSuccessfulOnes() = runTest {
        var current = ProgrammeMetadataDemand(binding, "ready-online", listOf(first, second))
        var failedReads = 0; var successfulReads = 0
        val metadata = ChannelProgrammeMetadata({ _, media ->
            if (media == first) { successfulReads++; ApiResult.Success(detail(media)) }
            else { failedReads++; if (failedReads < 3) ApiResult.NetworkError("Offline") else ApiResult.Success(detail(media)) }
        }, { it == current })
        metadata.load(current)
        metadata.load(current) // Our own metadata publication is not a retry trigger.
        current = current.copy(visit = "loading-offline")
        metadata.load(current)
        current = current.copy(visit = "ready-online")
        metadata.load(current)
        assertEquals(1, successfulReads)
        assertEquals(3, failedReads)
        assertNotNull(metadata.read(binding, second))
    }

    @Test fun currentLibraryArtAvoidsDetailReadsButMissingIdentitiesStillHydrate() = runTest {
        val current = ProgrammeMetadataDemand(binding, "visible", listOf(first, second, first))
        val requests = mutableListOf<CollectionMediaId>()
        val metadata = ChannelProgrammeMetadata({ _, media ->
            requests += media
            ApiResult.Success(detail(media))
        }, { it == current }, hasLocalIdentity = { owner, media -> owner == binding && media == first })
        metadata.load(current)
        assertEquals(listOf(second), requests)
        assertNull(metadata.read(binding, first))
        assertNotNull(metadata.read(binding, second))
    }

    @Test fun wrongOwnerAndWrongMediaNeverBecomePresentationFacts() = runTest {
        val current = ProgrammeMetadataDemand(binding, "visit", listOf(first, second))
        val metadata = ChannelProgrammeMetadata({ _, media -> ApiResult.Success(
            if (media == first) detail(first, "other-library") else detail(first)) }, { it == current })
        metadata.load(current)
        assertNull(metadata.read(binding, first)); assertNull(metadata.read(binding, second))
        assertEquals(0L, metadata.revisions.value)
        metadata.close()
        metadata.load(current.copy(visit = "later"))
        assertNull(metadata.read(binding, first))
    }
}
