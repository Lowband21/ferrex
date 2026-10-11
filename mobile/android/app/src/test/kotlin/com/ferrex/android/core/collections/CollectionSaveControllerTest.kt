package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import java.time.Instant
import java.util.UUID
import com.ferrex.android.core.browse.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class CollectionSaveControllerTest {
    private val authority = CollectionAuthority("https://isolated.invalid", "user", "login-a")
    private val destination = CollectionSummary(CollectionIdentity("destination"), "Keep", "manual", CollectionOwner("user", "user"), CollectionVersion(1))
    private fun media(n: Int, kind: String = "movie") = CollectionMediaId(kind, "636f6c6c-7361-7000-8000-${n.toString().padStart(12, '0')}")
    private fun target(n: Int, kind: String = "movie") = CollectionSaveTarget(media(n, kind), "Work $n",
        CollectionCaller(MediaRouteArgs(if (kind == "movie") BrowseMediaType.Movie else BrowseMediaType.Series, media(n).id, "library", BrowseSourceSurface.LibraryGrid), "LibraryGrid:filter=7:sort=title:selection=$n:scroll=4,27"))

    private inner class Transport : CollectionTransport {
        val members = mutableListOf<CollectionMember>()
        var directory = listOf(destination)
        var browseDirectory: List<CollectionSummary>? = null
        var revision = 1L
        val adds = mutableListOf<CollectionAddRequest>()
        val removes = mutableListOf<CollectionRemoveRequest>()
        var readResult: ApiResult<CollectionSnapshot>? = null
        var readGate: CompletableDeferred<ApiResult<CollectionSnapshot>>? = null
        var listGate: CompletableDeferred<ApiResult<List<CollectionSummary>>>? = null
        var addGate: CompletableDeferred<ApiResult<CollectionAddResponse>>? = null
        var loseAdd = false
        var loseUndo = false
        override suspend fun destinations(authority: CollectionAuthority) = listGate?.await() ?: ApiResult.Success(directory)
        override suspend fun directory(authority: CollectionAuthority) = browseDirectory?.let { ApiResult.Success(it) } ?: destinations(authority)
        override suspend fun snapshot(authority: CollectionAuthority, collectionId: String) = readGate?.await() ?: readResult ?: ApiResult.Success(CollectionSnapshot(collectionId, members.toList(), revision))
        override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> {
            adds += request
            addGate?.let { return it.await() }
            if (request.expectedRevision != revision) return ApiResult.HttpError(409, "Conflict")
            val id = request.items.single().mediaId
            val present = members.any { it.mediaId == id }
            if (!present) { members += CollectionMember(id.itemKey, id, "Saved work", position = members.size); revision++ }
            if (loseAdd) return ApiResult.NetworkError("Response lost")
            return ApiResult.Success(CollectionAddResponse(collectionId, listOf(CollectionAddResult(id.itemKey, if (present) "already_present" else "added")), CollectionVersion(revision)))
        }
        override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> {
            removes += request
            if (request.expectedRevision != revision) return ApiResult.HttpError(409, "Conflict")
            members.removeAll { it.itemKey in request.itemKeys }; revision++
            if (loseUndo) return ApiResult.NetworkError("Response lost")
            return ApiResult.Success(CollectionRemoveResponse(collectionId, request.itemKeys, emptyList(), CollectionVersion(revision)))
        }
    }

    @Test fun previewSelectionRaceDoesNotNavigateOrPublishPreviousSelection() = runTest {
        val transport = Transport().apply { directory = listOf(destination, destination.copy(identity = CollectionIdentity("second"))) }
        val controller = CollectionSaveController(transport, backgroundScope)
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        controller.inspect("destination", "Keep", target(1).caller); runCurrent()
        val inspection = controller.state.value.inspection
        val first = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        val second = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = first; controller.preview("destination"); runCurrent()
        transport.readGate = second; controller.preview("second"); runCurrent()
        second.complete(ApiResult.Success(CollectionSnapshot("second", emptyList(), 2))); runCurrent()
        first.complete(ApiResult.Success(CollectionSnapshot("destination", emptyList(), 1))); runCurrent()
        assertEquals("second", controller.state.value.preview!!.snapshot!!.collectionId)
        assertEquals(inspection, controller.state.value.inspection)
        assertTrue(controller.state.value.inspectionParents.isEmpty())
        assertTrue(transport.adds.isEmpty()); assertTrue(transport.removes.isEmpty())
    }

    @Test fun clearedOrRevokedPreviewCannotPublishAndWrongIdentityIsRejected() = runTest {
        val transport = Transport()
        var admitted = true
        val controller = CollectionSaveController(transport, backgroundScope) { admitted }
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        val gate = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = gate; controller.preview("destination"); runCurrent()
        controller.preview(null)
        gate.complete(ApiResult.Success(CollectionSnapshot("destination", emptyList(), 1))); runCurrent()
        assertNull(controller.state.value.preview)
        transport.readGate = null
        transport.readResult = ApiResult.Success(CollectionSnapshot("other", emptyList(), 1))
        controller.preview("destination"); runCurrent()
        assertNull(controller.state.value.preview!!.snapshot)
        assertNotNull(controller.state.value.preview!!.error)
        val revoked = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = revoked; controller.preview("destination"); runCurrent()
        admitted = false
        revoked.complete(ApiResult.Success(CollectionSnapshot("destination", emptyList(), 2))); runCurrent()
        assertNull(controller.state.value.preview!!.snapshot)
        controller.bind(null)
        assertNull(controller.state.value.preview)
    }

    @Test fun availableColdOccurrenceActsWithoutMetadataButCannotCrossPreviewVisitOrGrant() = runTest {
        val transport = Transport().apply {
            directory = listOf(destination, destination.copy(identity = CollectionIdentity("second")))
            members += CollectionMember(media(1).itemKey, media(1), "Cold movie", position = 0)
            members += CollectionMember(media(1, "series").itemKey, media(1, "series"), "Cold series", position = 1)
        }
        val controller = CollectionSaveController(transport, backgroundScope)
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        controller.preview("destination"); runCurrent()
        val movie = controller.occurrence(transport.members[0])!!
        val series = controller.occurrence(transport.members[1])!!
        assertNotEquals(movie.mediaId, series.mediaId)
        assertTrue(controller.isCurrentOccurrence(movie))
        controller.preview("second"); runCurrent()
        assertFalse(controller.isCurrentOccurrence(movie))
        val second = controller.occurrence(transport.members[0])!!
        controller.preview("second"); runCurrent()
        assertFalse(controller.isCurrentOccurrence(second))
        val current = controller.occurrence(transport.members[0])!!
        controller.bind(authority.copy(sessionKey = "login-b"))
        assertFalse(controller.isCurrentOccurrence(current))
        assertNull(controller.state.value.inspection)
        assertTrue(transport.adds.isEmpty()); assertTrue(transport.removes.isEmpty())
    }

    @Test fun readOnlyDiscoveryDirectoryDoesNotBroadenSaveDestinations() = runTest {
        val discovery = destination.copy(identity = CollectionIdentity("discovery"), kind = "discovery")
        val transport = Transport().apply { browseDirectory = listOf(destination, discovery) }
        val controller = CollectionSaveController(transport, backgroundScope)
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        assertEquals(listOf(destination, discovery), controller.state.value.destinations)
        controller.preview("discovery"); runCurrent()
        assertEquals("discovery", controller.state.value.preview!!.snapshot!!.collectionId)
        controller.open(target(1)); runCurrent()
        assertEquals(listOf(destination), controller.state.value.chooser!!.destinations)
        controller.choose(controller.state.value.chooser!!.id, "discovery"); runCurrent()
        assertTrue(transport.adds.isEmpty())
    }

    @Test fun twoIndependentSavesUndoOnlySecondDeltaAndInspectionReturnsExactCaller() = runTest {
        val transport = Transport()
        val seed = media(9)
        transport.members += CollectionMember(seed.itemKey, seed, "Seed", position = 0)
        val controller = CollectionSaveController(transport, backgroundScope)
        controller.bind(authority)
        controller.open(target(1)); runCurrent()
        controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val first = controller.state.value.visibleOperation!!
        assertEquals(CollectionSavePhase.Added, first.phase)
        controller.dismiss()
        controller.open(target(2, "series")); runCurrent()
        controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val second = controller.state.value.visibleOperation!!
        assertEquals(CollectionSavePhase.Added, second.phase)
        assertNotEquals(first.id, second.id)
        assertFalse(controller.state.value.operations.first().canUndo) // later revision cannot delete someone else's delta
        controller.undo(second.id); runCurrent()
        assertEquals(listOf(seed, media(1)), transport.members.map { it.mediaId })
        assertEquals(listOf(media(2, "series").itemKey), transport.removes.single().itemKeys)
        val caller = target(2, "series").caller
        controller.inspect("destination", "Keep", caller); runCurrent()
        assertEquals(listOf(seed, media(1)), controller.state.value.inspection!!.snapshot!!.members.map { it.mediaId })
        assertEquals(caller, controller.closeInspection())
        assertEquals(2, transport.adds.size)
    }

    @Test fun cancelBeforeSubmitWritesNothingAndDismissedPendingReplyDoesNotStealNewChooser() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        controller.open(target(1)); runCurrent(); controller.dismiss()
        assertTrue(transport.adds.isEmpty())
        val gate = CompletableDeferred<ApiResult<CollectionAddResponse>>()
        transport.addGate = gate
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val original = controller.state.value.visibleOperation!!
        controller.dismiss(); controller.open(target(2, "series")); runCurrent()
        val newChooser = controller.state.value.chooser
        controller.choose("stale-chooser", "destination")
        gate.complete(ApiResult.Success(CollectionAddResponse("destination", listOf(CollectionAddResult(media(1).itemKey, "added")), CollectionVersion(2))))
        runCurrent()
        assertEquals(newChooser, controller.state.value.chooser)
        assertNull(controller.state.value.visibleOperationId)
        assertEquals(CollectionSavePhase.Added, controller.state.value.operations.single { it.id == original.id }.phase)
        assertEquals(1, transport.adds.size)
    }

    @Test fun committedUnknownSurvivesHideReopenAndPresenceDoesNotInventUndo() = runTest {
        val transport = Transport().apply { loseAdd = true }
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val op = controller.state.value.visibleOperation!!
        assertEquals(CollectionSavePhase.Unknown, op.phase)
        controller.dismiss(); controller.open(target(1)); runCurrent()
        assertEquals(op.id, controller.state.value.visibleOperationId)
        assertEquals(1, transport.adds.size)
        controller.readMembership(op.id); runCurrent()
        assertEquals(CollectionSavePhase.PresentAfterRead, controller.state.value.visibleOperation!!.phase)
        assertFalse(controller.state.value.visibleOperation!!.canUndo)
        controller.undo(op.id); controller.retryAbsent(op.id); runCurrent()
        assertTrue(transport.removes.isEmpty()); assertEquals(1, transport.adds.size)
    }

    @Test fun failedReadRetainsUnknownAndCompleteAbsenceRequiresExplicitFreshSave() = runTest {
        val transport = Transport()
        transport.addGate = CompletableDeferred<ApiResult<CollectionAddResponse>>().apply { complete(ApiResult.NetworkError("Not known")) }
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val op = controller.state.value.visibleOperation!!
        transport.readResult = ApiResult.ParseError("Partial pagination")
        controller.readMembership(op.id); runCurrent()
        assertEquals(CollectionSavePhase.Unknown, controller.state.value.visibleOperation!!.phase)
        assertFalse(controller.state.value.visibleOperation!!.canRetrySave)
        transport.readResult = null; transport.addGate = null; transport.revision = 7
        controller.readMembership(op.id); runCurrent()
        assertEquals(CollectionSavePhase.AbsentAfterRead, controller.state.value.visibleOperation!!.phase)
        assertEquals(1, transport.adds.size)
        controller.retryAbsent(op.id); runCurrent()
        assertEquals(7L, transport.adds.last().expectedRevision)
        assertNotEquals(op.id, controller.state.value.visibleOperationId)
        assertEquals(CollectionSavePhase.Added, controller.state.value.visibleOperation!!.phase)
    }

    @Test fun unknownUndoReadsAbsenceWithoutReaddingOrReusingUndoAttribution() = runTest {
        val transport = Transport().apply { loseUndo = true }
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val op = controller.state.value.visibleOperation!!
        controller.undo(op.id); runCurrent()
        assertEquals(CollectionSavePhase.UndoUnknown, controller.state.value.visibleOperation!!.phase)
        controller.dismiss(); controller.reopen(op.id); controller.readMembership(op.id); runCurrent()
        assertEquals(CollectionSavePhase.Removed, controller.state.value.visibleOperation!!.phase)
        assertFalse(controller.state.value.visibleOperation!!.canRetrySave)
        assertEquals(1, transport.adds.size); assertEquals(1, transport.removes.size)
    }

    @Test fun sameUserReloginFencesPendingWriteAndLateDestinationList() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        transport.addGate = CompletableDeferred()
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        controller.bind(null); controller.bind(authority.copy(sessionKey = "login-b"))
        transport.addGate!!.complete(ApiResult.Success(CollectionAddResponse("destination", listOf(CollectionAddResult(media(1).itemKey, "added")), CollectionVersion(2))))
        runCurrent(); assertTrue(controller.state.value.operations.isEmpty())
        transport.listGate = CompletableDeferred()
        controller.open(target(2)); runCurrent()
        controller.bind(authority.copy(serverUrl = "https://other.invalid", sessionKey = "login-c"))
        transport.listGate!!.complete(ApiResult.Success(listOf(destination)))
        runCurrent(); assertNull(controller.state.value.chooser)
    }

    @Test fun contentRevisionChangesFenceLateSaveBeforeRebindingTheSameLogin() = runTest {
        for (changePolicy in listOf(true, false)) {
            val server = "https://${UUID.randomUUID()}.invalid"
            val now = Instant.now()
            val grant = ContentAccessSnapshot("user", UUID.randomUUID().toString(), 1, 1,
                listOf("library"), now.minusSeconds(1).toString(), now.plusSeconds(300).toString())
            ContentAccessAuthority.beginSession(server, "user")
            try {
                assertNull(CollectionAuthority.fromVerifiedSession(server, "user", "same-login"))
                assertTrue(ContentAccessAuthority.observe(server, "user", grant))
                fun current() = CollectionAuthority.fromVerifiedSession(server, "user", "same-login")
                val initial = current()!!
                val transport = Transport().apply { addGate = CompletableDeferred() }
                val controller = CollectionSaveController(transport, backgroundScope, { it == current() })
                controller.bind(initial)
                controller.open(target(1)); runCurrent()
                controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
                val changed = if (changePolicy) grant.copy(policyRevision = 2) else grant.copy(corpusRevision = 2)
                assertTrue(ContentAccessAuthority.observe(server, "user", changed))
                transport.addGate!!.complete(ApiResult.Success(CollectionAddResponse("destination",
                    listOf(CollectionAddResult(media(1).itemKey, "added")), CollectionVersion(2))))
                runCurrent()
                // The completion cannot publish a receipt even before the flow collector binds.
                assertEquals(CollectionSavePhase.Submitting, controller.state.value.visibleOperation!!.phase)
                assertNotEquals(initial, current())
                controller.bind(current())
                assertTrue(controller.state.value.operations.isEmpty())
                assertNull(controller.state.value.chooser)
            } finally { ContentAccessAuthority.beginSession(null, null) }
        }
    }

    @Test fun reverifiedSameRevisionUsesNewEpochAndCannotResurrectDestinationReplies() = runTest {
        val server = "https://${UUID.randomUUID()}.invalid"
        val now = Instant.now()
        val grant = ContentAccessSnapshot("user", UUID.randomUUID().toString(), 1, 1,
            listOf("library"), now.minusSeconds(1).toString(), now.plusSeconds(300).toString())
        ContentAccessAuthority.beginSession(server, "user")
        try {
            assertTrue(ContentAccessAuthority.observe(server, "user", grant))
            fun current() = CollectionAuthority.fromVerifiedSession(server, "user", "same-login")
            val initial = current()!!
            val transport = Transport().apply { listGate = CompletableDeferred() }
            val controller = CollectionSaveController(transport, backgroundScope, { it == current() })
            controller.bind(initial); controller.open(target(1)); runCurrent()
            ContentAccessAuthority.revoke()
            assertNull(current())
            assertTrue(ContentAccessAuthority.observe(server, "user", grant))
            assertEquals(initial.contentAccessKey, current()!!.contentAccessKey)
            assertNotEquals(initial.contentAccessEpoch, current()!!.contentAccessEpoch)
            transport.listGate!!.complete(ApiResult.Success(listOf(destination))); runCurrent()
            assertTrue(controller.state.value.chooser!!.destinations.isEmpty())
            controller.bind(current())
            assertNull(controller.state.value.chooser)
            assertTrue(controller.state.value.operations.isEmpty())
        } finally { ContentAccessAuthority.beginSession(null, null) }
    }

    @Test fun staleInspectionCannotOverwriteNewCallerAndInvalidRefreshKeepsLastCompleteView() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        val oldRead = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = oldRead
        controller.inspect("old-destination", "Old", target(2).caller); runCurrent()
        transport.readGate = null
        val caller = target(1).caller
        controller.inspect("destination", "Keep", caller); runCurrent()
        oldRead.complete(ApiResult.Success(CollectionSnapshot("old-destination", emptyList(), 10))); runCurrent()
        assertEquals("destination", controller.state.value.inspection!!.collectionId)
        assertEquals(caller, controller.state.value.inspection!!.caller)
        val valid = controller.state.value.inspection!!.snapshot
        transport.readResult = ApiResult.ParseError("Revision changed across pages")
        controller.refreshInspection(); runCurrent()
        assertEquals(valid, controller.state.value.inspection!!.snapshot)
        assertNotNull(controller.state.value.inspection!!.error)
        assertEquals(caller, controller.closeInspection())
    }

    @Test fun undoConflictCannotDeleteReaddedMemberOrBecomeSaveRetry() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val op = controller.state.value.visibleOperation!!
        transport.revision += 2 // another client removed/re-added the same media
        controller.undo(op.id); runCurrent()
        assertEquals(CollectionSavePhase.Conflict, controller.state.value.visibleOperation!!.phase)
        controller.readMembership(op.id); runCurrent()
        assertEquals(CollectionSavePhase.PresentAfterUndoRead, controller.state.value.visibleOperation!!.phase)
        assertFalse(controller.state.value.visibleOperation!!.canUndo)
        assertFalse(controller.state.value.visibleOperation!!.canRetrySave)
        assertEquals(listOf(media(1)), transport.members.map { it.mediaId })
    }
    @Test fun authorityProviderRejectsLateReplyBeforeCollectorBindsNewSession() = runTest {
        val transport = Transport().apply { addGate = CompletableDeferred() }
        var liveAuthority: CollectionAuthority? = authority
        val controller = CollectionSaveController(transport, backgroundScope, { it == liveAuthority })
        controller.bind(authority)
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        liveAuthority = authority.copy(sessionKey = "login-b")
        transport.addGate!!.complete(ApiResult.Success(CollectionAddResponse("destination", listOf(CollectionAddResult(media(1).itemKey, "added")), CollectionVersion(2))))
        runCurrent()
        assertEquals(CollectionSavePhase.Submitting, controller.state.value.visibleOperation!!.phase)
        controller.bind(liveAuthority)
        assertTrue(controller.state.value.operations.isEmpty())
    }

    @Test fun refreshedNewerRevisionRevokesUndoAndOlderReadCannotRestoreIt() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val op = controller.state.value.visibleOperation!!
        assertTrue(op.canUndo)
        controller.inspect("destination", "Keep", target(1).caller); runCurrent()
        val navigationId = controller.state.value.inspection!!.navigationId
        transport.revision = 3
        controller.refreshInspection(); runCurrent()
        assertFalse(controller.state.value.operations.single().canUndo)
        assertEquals(3L, controller.state.value.observedRevisions["destination"])
        assertEquals(navigationId, controller.state.value.inspection!!.navigationId)
        val latest = controller.state.value.inspection!!.snapshot
        transport.readResult = ApiResult.Success(CollectionSnapshot("destination", emptyList(), 2))
        controller.refreshInspection(); runCurrent()
        assertEquals(latest, controller.state.value.inspection!!.snapshot)
        assertNotNull(controller.state.value.inspection!!.error)
        controller.undo(op.id); runCurrent()
        assertTrue(transport.removes.isEmpty())
    }

    @Test fun olderAddedReplyCannotRegrantStaleUndoOrRevokeNewerSaveAttribution() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        val olderReply = CompletableDeferred<ApiResult<CollectionAddResponse>>()
        transport.addGate = olderReply
        controller.open(target(1)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val first = controller.state.value.visibleOperation!!
        // First write committed, but its response is delayed while the next Save reads revision 2.
        transport.members += CollectionMember(media(1).itemKey, media(1), "First", position = 0)
        transport.revision = 2; transport.addGate = null
        controller.dismiss(); controller.open(target(2)); runCurrent(); controller.choose(controller.state.value.chooser!!.id, "destination"); runCurrent()
        val second = controller.state.value.visibleOperation!!
        assertEquals(3L, second.undoRevision)
        olderReply.complete(ApiResult.Success(CollectionAddResponse("destination", listOf(CollectionAddResult(media(1).itemKey, "added")), CollectionVersion(2))))
        runCurrent()
        assertFalse(controller.state.value.operations.single { it.id == first.id }.canUndo)
        assertEquals(3L, controller.state.value.operations.single { it.id == second.id }.undoRevision)
        assertEquals(3L, controller.state.value.observedRevisions["destination"])
        controller.undo(second.id); runCurrent()
        assertEquals(listOf(media(1)), transport.members.map { it.mediaId })
        assertEquals(3L, transport.removes.single().expectedRevision)
    }

    @Test fun nestedInspectionRestoresEachDetailCallerAndItsParentGallery() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope); controller.bind(authority)
        val firstCaller = target(1).caller
        val nestedCaller = target(2, "series").caller
        controller.inspect("destination", "Keep", firstCaller); runCurrent()
        val parentNavigation = controller.state.value.inspection!!.navigationId
        controller.inspect("destination", "Keep", nestedCaller); runCurrent()
        assertNotEquals(parentNavigation, controller.state.value.inspection!!.navigationId)
        assertEquals(nestedCaller, controller.closeInspection()); runCurrent()
        assertEquals(firstCaller, controller.state.value.inspection!!.caller)
        assertEquals(parentNavigation, controller.state.value.inspection!!.navigationId)
        assertTrue(controller.state.value.inspectionParents.isEmpty())
        assertEquals(firstCaller, controller.closeInspection())
        assertNull(controller.state.value.inspection)
        assertTrue(transport.adds.isEmpty()); assertTrue(transport.removes.isEmpty())
    }

}
