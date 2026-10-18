package com.ferrex.android.core.search

import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.collections.*
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.serialization.json.*
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

class DiscoveryCollectionHandoffTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    private val route = RouteRestoreBinding(RouteRestoreIdentity("http://review.test", id(1), "login", id(2)), "session", "grant", 1, setOf(id(3)))
    private val binding = CollectionAuthoringBinding(CollectionAuthority("http://review.test", id(1), "session", "grant", 1), LibraryIndexBinding(route, 3, 4))
    private val movie = SearchMediaId(SearchMediaType.Movie, id(11))
    private val series = SearchMediaId(SearchMediaType.Series, id(12))
    private fun review(): DiscoveryReviewState {
        val request = DiscoveryRequest(id(4), "Hopeful adventures", DiscoveryPipelineOptions())
        val rule = DiscoveryRule(1, request.filters, request.pipeline, request.prompt, emptyList(), request.filters, emptyList(), 8, false)
        val rawRule = DiscoveryCommandJson.encodeToJsonElement(rule).jsonObject.let { JsonObject(it.filterKeys { key -> key != "language" }) }
        val authority = DiscoveryAuthority(id(1), id(2), 3, 4)
        val choices = listOf(movie, series).map { media -> DiscoveryChoice(media, "Title ${media.id}", GlobalSearchCard(media.id, media, id(3), "A title"), emptyList(), "") }
        val operation = DiscoveryOperation(id(4), authority, DiscoveryRunRecord("succeeded", DiscoveryProposal(choices, DiscoveryCoverage(2, 2, true),
            id = id(5), runId = id(6), ownerId = id(1), serverId = id(2), policyRevision = 3, corpusRevision = 4, request = request),
            proposalId = id(5), runId = id(6)), "review-v1", rule, canonicalRule = rawRule)
        return DiscoveryReviewState(DiscoveryReviewPhase.Ready, DiscoveryReviewRecord(origin = route.identity.serverUrl, authority = authority,
            query = request.prompt, filters = SearchMediaFilters(), current = operation, kept = listOf(movie), retainedChoices = choices,
            saveTitle = "Together tonight"), visitId = "current-review")
    }
    private fun result(review: DiscoveryReviewState, generation: Long = 7): CollectionProposalSaveResult {
        val request = review.collectionCapture(binding)!!.request(id(7))
        return CollectionProposalSaveResult(CollectionProposalCreationReceipt(request.request_id, request.authority, id(8), 1,
            CollectionLiveVersion(1, 1, 1), request.proposal_id, request.proposal_revision, request.rule,
            request.reviewed_media_ids, request.pinned_media_ids, request.excluded_media_ids, false, true), binding, generation, review.visitId)
    }

    @Test fun saveCarriesExactRawRuleOrderAndOnlyExplicitPins() {
        val review = review()
        val capture = review.collectionCapture(binding)!!
        assertEquals(listOf(CollectionMediaId("movie", movie.id), CollectionMediaId("series", series.id)), capture.reviewedMediaIds)
        assertTrue(capture.pinnedMediaIds.isEmpty())
        assertEquals(review.record!!.current!!.canonicalRule, capture.rule)
        assertFalse(capture.rule.containsKey("language"))
        assertFalse(capture.automatic); assertEquals(1440, capture.refreshIntervalMinutes)
        val explicit = review.copy(record = review.record.copy(savePinned = listOf(series))).collectionCapture(binding)!!
        assertEquals(listOf(CollectionMediaId("series", series.id)), explicit.pinnedMediaIds)
        val changedAuthority = binding.copy(index = binding.index.copy(policy = 9))
        assertNull(review.collectionCapture(changedAuthority))
    }

    @Test fun onlyTheCurrentVisitBindingGenerationAndProposalCanOfferViewCollection() {
        val review = review(); val result = result(review)
        val actor = CollectionAuthoringState(binding = binding, generation = 7, lastProposalResult = result)
        assertEquals(result, review.acceptedCollectionResult(actor, binding))
        assertNull(review.copy(visitId = "new-review").acceptedCollectionResult(actor, binding))
        assertNull(review.acceptedCollectionResult(actor.copy(generation = 8), binding))
        assertNull(review.acceptedCollectionResult(actor.copy(lastProposalResult = result.copy(reviewVisitId = null)), binding))
        assertNull(review.acceptedCollectionResult(actor.copy(lastProposalResult = result.copy(receipt = result.receipt.copy(proposal_revision = "other"))), binding))
        val renewed = binding.copy(authority = binding.authority.copy(contentAccessEpoch = 2), index = binding.index.copy(route = route.copy(epoch = 2)))
        assertNull(review.acceptedCollectionResult(actor, renewed))
        val deleted = result.copy(receipt = result.receipt.copy(collection_available = false))
        assertEquals(deleted, review.acceptedCollectionResult(actor.copy(lastProposalResult = deleted), binding))
        assertFalse(deleted.receipt.collection_available)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun lostReplyRestartAndCheckKeepsOriginalCompletionWithoutCreatingAgain() = runTest {
        val directory = Files.createTempDirectory("discovery-save-recovery")
        try {
            val transport = LostReplyTransport()
            fun actor() = CollectionAuthoringController(transport, FileCollectionAuthoringJournal(directory), backgroundScope, StandardTestDispatcher(testScheduler))
            val originalReview = review().let { it.copy(record = it.record!!.copy(savePinned = listOf(series))) }
            val first = actor(); first.bind(binding); runCurrent()
            assertTrue(originalReview.canSubmitCollection(first.state.value, binding))
            first.saveProposal(originalReview.collectionCapture(binding)!!); runCurrent()
            val original = first.state.value.pending!!.command
            assertEquals(1, transport.posts.size)
            first.close()

            val restarted = actor(); restarted.bind(binding); runCurrent()
            var currentReview = originalReview.copy(visitId = "fresh-process-review", collectionRecovery = null)
            assertEquals(original.body, restarted.state.value.pending!!.command.body)
            val check = currentReview.prepareCollectionRecoveryCheck(restarted.state.value, binding)!!
            restarted.checkPending(); runCurrent()
            val confirmed = restarted.state.value
            assertNull(confirmed.pending)
            assertNull(confirmed.lastProposalResult!!.reviewVisitId)
            assertNull(currentReview.acceptedCollectionResult(confirmed, binding))
            assertNotNull(currentReview.completedCollectionResult(confirmed, binding))
            assertFalse("Confirmed original Save must not become a fresh creation", currentReview.canSubmitCollection(confirmed, binding))
            assertNull(check.confirmed(confirmed.copy(generation = confirmed.generation + 1)))
            currentReview = currentReview.copy(collectionRecovery = check.confirmed(confirmed)!!)
            assertNotNull(currentReview.acceptedCollectionResult(confirmed, binding))
            assertEquals("Together tonight", currentReview.completedCollectionTitle(confirmed.lastProposalResult))
            // The actual Home Save action uses this admission, not the old View-eligibility test.
            if (currentReview.canSubmitCollection(confirmed, binding)) restarted.saveProposal(currentReview.collectionCapture(binding)!!)
            runCurrent()
            assertEquals(1, transport.posts.size)
            assertEquals(1, transport.gets)
            val durable = FileCollectionAuthoringJournal(directory).read(binding.scope)!!
            assertEquals(original.body, durable.command.body)
            assertEquals(confirmed.lastProposalResult.receipt, durable.resolution!!.proposalReceipt)
            assertNull(currentReview.copy(visitId = "later-visit").acceptedCollectionResult(confirmed, binding))
            restarted.close()

            // Already-resolved reopen still blocks Save, and needs a deliberate new acknowledgement.
            val reopened = actor(); reopened.bind(binding); runCurrent()
            var later = originalReview.copy(visitId = "another-process", collectionRecovery = null)
            assertFalse(later.canSubmitCollection(reopened.state.value, binding))
            assertNull(later.acceptedCollectionResult(reopened.state.value, binding))
            later = later.copy(collectionRecovery = later.acknowledgeCompletedCollection(reopened.state.value, binding))
            assertNotNull(later.acceptedCollectionResult(reopened.state.value, binding))
            assertEquals(1, transport.posts.size)
            val deleted = reopened.state.value.copy(lastProposalResult = reopened.state.value.lastProposalResult!!.let {
                it.copy(receipt = it.receipt.copy(collection_available = false))
            })
            assertNotNull(later.completedCollectionResult(deleted, binding))
            assertFalse(later.canSubmitCollection(deleted, binding))
            reopened.close()
        } finally { directory.toFile().deleteRecursively() }
    }

    private inner class LostReplyTransport : CollectionAuthoringTransport {
        val posts = mutableListOf<CollectionAuthoringCommand>()
        var gets = 0
        private var committed: CollectionProposalCreationReceipt? = null
        override fun isCurrent(binding: CollectionAuthoringBinding) = binding == this@DiscoveryCollectionHandoffTest.binding
        override suspend fun submitProposal(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> {
            posts += command
            val r = command.proposalRequest
            committed = CollectionProposalCreationReceipt(r.request_id, r.authority, id(8), 1, CollectionLiveVersion(1, 1, 1),
                r.proposal_id, r.proposal_revision, r.rule, r.reviewed_media_ids, r.pinned_media_ids, r.excluded_media_ids, false, true)
            return CollectionAuthoringReply.Failure("Save committed; response lost")
        }
        override suspend fun proposalReceipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> {
            gets++; assertEquals(posts.single(), command)
            return CollectionAuthoringReply.Success(committed!!)
        }
        private fun unused(): Nothing = error("Proposal recovery must not enter a legacy protocol")
        override suspend fun capabilities(binding: CollectionAuthoringBinding): CollectionAuthoringReply<CollectionAuthoringCapabilities> = unused()
        override suspend fun preview(binding: CollectionAuthoringBinding, input: JsonObject): CollectionAuthoringReply<CollectionBrowsePreview> = unused()
        override suspend fun definition(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionAuthoringDefinitionState> = unused()
        override suspend fun members(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionEditableSnapshot> = unused()
        override suspend fun submit(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> = unused()
        override suspend fun receipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> = unused()
        override suspend fun outcome(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> = unused()
        override suspend fun resolve(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> = unused()
    }
}
