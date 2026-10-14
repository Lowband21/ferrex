package com.ferrex.android.tv.ui

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.*
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class TvCollectionSavePresentationTest {
    private val authority = CollectionAuthority("https://fixture.invalid", "viewer", "session")
    private val destination = CollectionSummary(CollectionIdentity("keep"), "Keep", "manual", CollectionOwner("user", "viewer"), CollectionVersion(1))
    private fun target(id: String) = CollectionSaveTarget(CollectionMediaId("movie", id), "Fixture", CollectionCaller(null, "tv-fixture"))
    private inner class Transport : CollectionTransport {
        var reads = 0
        override suspend fun destinations(authority: CollectionAuthority) = ApiResult.Success(listOf(destination))
        override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> {
            reads++; return ApiResult.Success(CollectionSnapshot(collectionId, emptyList(), 1))
        }
        override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> = ApiResult.NetworkError("Acknowledgement lost")
        override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> = error("No Undo expected")
    }

    @Test fun oldChooserDismissCannotCloseAReplacementOrNavigateFromAHiddenView() = runTest {
        val controller = CollectionSaveController(Transport(), backgroundScope); var visible = true; var dismissed = 0
        controller.bind(authority)
        controller.open(target("00000000-0000-0000-0000-000000000001")); runCurrent()
        val old = tvCollectionSavePresentation(controller.state.value, controller, { visible }, {}, { dismissed++ })!!
        controller.open(target("00000000-0000-0000-0000-000000000002")); runCurrent()
        val replacement = controller.state.value.chooser!!
        old.dismiss()
        assertEquals(replacement, controller.state.value.chooser); assertEquals(0, dismissed)
        val current = tvCollectionSavePresentation(controller.state.value, controller, { visible }, {}, { dismissed++ })!!
        visible = false; current.dismiss()
        assertEquals(replacement, controller.state.value.chooser); assertEquals(0, dismissed)
    }

    @Test fun dismissalKeepsUncertainOperationAndRetiresOldReadCallback() = runTest {
        val transport = Transport(); val controller = CollectionSaveController(transport, backgroundScope)
        controller.bind(authority); controller.open(target("00000000-0000-0000-0000-000000000001")); runCurrent()
        controller.choose(controller.state.value.chooser!!.id, destination.identity.id); runCurrent()
        val original = controller.state.value.visibleOperation!!
        assertEquals(CollectionSavePhase.Unknown, original.phase)
        val p = tvCollectionSavePresentation(controller.state.value, controller, { true }, {}, {})!!
        val reads = transport.reads
        p.dismiss(); p.actions.single { it.id == "read" }.select(); runCurrent()
        assertEquals(reads, transport.reads)
        assertNull(controller.state.value.visibleOperation)
        assertEquals(original, controller.state.value.operations.single())
    }
}
