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

/** A fixed host clock; the save controller never reads time for a decision. */
private val collectionSaveTestClock = { com.ferrex.presentation.core.Now(1_000_000uL, 1_762_700_000_000L) }

/**
 * The collection directory, preview and inspection stay native and are tested here. Every save
 * scenario this class used to hold now runs as a Rust trace and golden fixture in
 * crates/ferrex-presentation/tests/collection_save_fixtures.rs (replayed through the binding by
 * CollectionSaveFixtureParityTest); the host's save integration is CollectionSaveSessionTest.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class CollectionSaveControllerTest {
    private val authority = CollectionAuthority("https://isolated.invalid", "user", "login-a")
    private val destination = CollectionSummary(CollectionIdentity(KEEP), "Keep", "manual", CollectionOwner("user", "user"), CollectionVersion(1))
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
        val transport = Transport().apply { directory = listOf(destination, destination.copy(identity = CollectionIdentity(SECOND))) }
        val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock)
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        controller.inspect(KEEP, "Keep", target(1).caller); runCurrent()
        val inspection = controller.state.value.inspection
        val first = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        val second = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = first; controller.preview(KEEP); runCurrent()
        transport.readGate = second; controller.preview(SECOND); runCurrent()
        second.complete(ApiResult.Success(CollectionSnapshot(SECOND, emptyList(), 2))); runCurrent()
        first.complete(ApiResult.Success(CollectionSnapshot(KEEP, emptyList(), 1))); runCurrent()
        assertEquals(SECOND, controller.state.value.preview!!.snapshot!!.collectionId)
        assertEquals(inspection, controller.state.value.inspection)
        assertTrue(controller.state.value.inspectionParents.isEmpty())
        assertTrue(transport.adds.isEmpty()); assertTrue(transport.removes.isEmpty())
    }

    @Test fun clearedOrRevokedPreviewCannotPublishAndWrongIdentityIsRejected() = runTest {
        val transport = Transport()
        var admitted = true
        val controller = CollectionSaveController(transport, backgroundScope, { admitted }, clock = collectionSaveTestClock)
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        val gate = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = gate; controller.preview(KEEP); runCurrent()
        controller.preview(null)
        gate.complete(ApiResult.Success(CollectionSnapshot(KEEP, emptyList(), 1))); runCurrent()
        assertNull(controller.state.value.preview)
        transport.readGate = null
        transport.readResult = ApiResult.Success(CollectionSnapshot(OTHER, emptyList(), 1))
        controller.preview(KEEP); runCurrent()
        assertNull(controller.state.value.preview!!.snapshot)
        assertNotNull(controller.state.value.preview!!.error)
        val revoked = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = revoked; controller.preview(KEEP); runCurrent()
        admitted = false
        revoked.complete(ApiResult.Success(CollectionSnapshot(KEEP, emptyList(), 2))); runCurrent()
        assertNull(controller.state.value.preview!!.snapshot)
        // The native scope withdrawn (the session's grant is gone) clears the directory's preview.
        controller.scope(null)
        assertNull(controller.state.value.preview)
    }

    @Test fun availableColdOccurrenceActsWithoutMetadataButCannotCrossPreviewVisitOrGrant() = runTest {
        val transport = Transport().apply {
            directory = listOf(destination, destination.copy(identity = CollectionIdentity(SECOND)))
            members += CollectionMember(media(1).itemKey, media(1), "Cold movie", position = 0)
            members += CollectionMember(media(1, "series").itemKey, media(1, "series"), "Cold series", position = 1)
        }
        val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock)
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        controller.preview(KEEP); runCurrent()
        val movie = controller.occurrence(transport.members[0])!!
        val series = controller.occurrence(transport.members[1])!!
        assertNotEquals(movie.mediaId, series.mediaId)
        assertTrue(controller.isCurrentOccurrence(movie))
        controller.preview(SECOND); runCurrent()
        assertFalse(controller.isCurrentOccurrence(movie))
        val second = controller.occurrence(transport.members[0])!!
        controller.preview(SECOND); runCurrent()
        assertFalse(controller.isCurrentOccurrence(second))
        val current = controller.occurrence(transport.members[0])!!
        controller.bind(authority.copy(sessionKey = "login-b"))
        assertFalse(controller.isCurrentOccurrence(current))
        assertNull(controller.state.value.inspection)
        assertTrue(transport.adds.isEmpty()); assertTrue(transport.removes.isEmpty())
    }

    @Test fun staleInspectionCannotOverwriteNewCallerAndInvalidRefreshKeepsLastCompleteView() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock); controller.bind(authority)
        val oldRead = CompletableDeferred<ApiResult<CollectionSnapshot>>()
        transport.readGate = oldRead
        controller.inspect(OLD, "Old", target(2).caller); runCurrent()
        transport.readGate = null
        val caller = target(1).caller
        controller.inspect(KEEP, "Keep", caller); runCurrent()
        oldRead.complete(ApiResult.Success(CollectionSnapshot(OLD, emptyList(), 10))); runCurrent()
        assertEquals(KEEP, controller.state.value.inspection!!.collectionId)
        assertEquals(caller, controller.state.value.inspection!!.caller)
        val valid = controller.state.value.inspection!!.snapshot
        transport.readResult = ApiResult.ParseError("Revision changed across pages")
        controller.refreshInspection(); runCurrent()
        assertEquals(valid, controller.state.value.inspection!!.snapshot)
        assertNotNull(controller.state.value.inspection!!.error)
        assertEquals(caller, controller.closeInspection())
    }

    @Test fun nestedInspectionRestoresEachDetailCallerAndItsParentGallery() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock); controller.bind(authority)
        val firstCaller = target(1).caller
        val nestedCaller = target(2, "series").caller
        controller.inspect(KEEP, "Keep", firstCaller); runCurrent()
        val parentNavigation = controller.state.value.inspection!!.navigationId
        controller.inspect(KEEP, "Keep", nestedCaller); runCurrent()
        assertNotEquals(parentNavigation, controller.state.value.inspection!!.navigationId)
        assertEquals(nestedCaller, controller.closeInspection()); runCurrent()
        assertEquals(firstCaller, controller.state.value.inspection!!.caller)
        assertEquals(parentNavigation, controller.state.value.inspection!!.navigationId)
        assertTrue(controller.state.value.inspectionParents.isEmpty())
        assertEquals(firstCaller, controller.closeInspection())
        assertNull(controller.state.value.inspection)
        assertTrue(transport.adds.isEmpty()); assertTrue(transport.removes.isEmpty())
    }

    @Test fun readOnlyDiscoveryDirectoryDoesNotBroadenSaveDestinations() = runTest {
        val discovery = destination.copy(identity = CollectionIdentity(DISCOVERY), kind = "discovery")
        val transport = Transport().apply { browseDirectory = listOf(destination, discovery); directory = listOf(destination, discovery) }
        val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock)
        controller.bind(authority); controller.loadDirectory(); runCurrent()
        assertEquals(listOf(destination, discovery), controller.state.value.destinations)
        controller.preview(DISCOVERY); runCurrent()
        assertEquals(DISCOVERY, controller.state.value.preview!!.snapshot!!.collectionId)
        controller.open(target(1)); runCurrent()
        val layer = controller.state.value.layer!!
        assertEquals(listOf(KEEP), layer.destinations.map { it.key })
        controller.choose(layer.id, DISCOVERY); runCurrent()
        assertTrue(transport.adds.isEmpty())
    }

    @Test fun inspectionOfASavedDestinationReturnsExactCallerAndItsRefreshRevokesUndo() = runTest {
        val transport = Transport()
        val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock); controller.bind(authority)
        controller.open(target(1)); runCurrent()
        controller.choose(controller.state.value.layer!!.id, KEEP); runCurrent()
        val op = controller.state.value.layer!!
        assertTrue(op.actions.any { it.kind == com.ferrex.presentation.core.SaveActionKind.UNDO })
        val caller = target(1).caller
        controller.inspect(KEEP, "Keep", caller); runCurrent()
        assertNull("inspection hides the Save layer", controller.state.value.layer)
        val navigationId = controller.state.value.inspection!!.navigationId
        transport.revision = 3
        controller.refreshInspection(); runCurrent()
        assertEquals(3L, controller.state.value.observedRevisions[KEEP])
        assertEquals(navigationId, controller.state.value.inspection!!.navigationId)
        val latest = controller.state.value.inspection!!.snapshot
        transport.readResult = ApiResult.Success(CollectionSnapshot(KEEP, emptyList(), 2))
        controller.refreshInspection(); runCurrent()
        assertEquals(latest, controller.state.value.inspection!!.snapshot)
        assertNotNull(controller.state.value.inspection!!.error)
        controller.reopen(op.id)
        assertFalse("a newer observed revision revokes Undo",
            controller.state.value.layer!!.actions.any { it.kind == com.ferrex.presentation.core.SaveActionKind.UNDO })
        controller.activate(op.id, com.ferrex.presentation.core.SaveActionKind.UNDO); runCurrent()
        assertTrue(transport.removes.isEmpty())
        assertEquals(caller, controller.closeInspection())
    }
}

private const val KEEP = "636f6c6c-0000-4000-8000-000000000001"
private const val SECOND = "636f6c6c-0000-4000-8000-000000000002"
private const val OTHER = "636f6c6c-0000-4000-8000-000000000003"
private const val OLD = "636f6c6c-0000-4000-8000-000000000004"
private const val DISCOVERY = "636f6c6c-0000-4000-8000-000000000005"
