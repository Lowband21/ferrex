package com.ferrex.android.tv.ui

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.*
import com.ferrex.presentation.core.LayerState
import com.ferrex.presentation.core.WriteKind
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

/** A fixed host clock; the save controller never reads time for a decision. */
private val collectionSaveTestClock = { com.ferrex.presentation.core.Now(1_000_000uL, 1_762_700_000_000L) }

@OptIn(ExperimentalCoroutinesApi::class)
class TvCollectionSavePresentationTest {
    private val authority = CollectionAuthority("https://fixture.invalid", "viewer", "session")
    private val destination = CollectionSummary(CollectionIdentity(KEEP), "Keep", "manual", CollectionOwner("user", "viewer"), CollectionVersion(1))
    private fun target(id: String) = CollectionSaveTarget(CollectionMediaId("movie", id), "Fixture", CollectionCaller(null, "tv-fixture"))
    private inner class Transport : CollectionTransport {
        var reads = 0
        override suspend fun destinations(authority: CollectionAuthority) = ApiResult.Success(listOf(destination))
        override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> {
            reads++
            // The read before the save succeeds; the read-back after the lost acknowledgement fails.
            return if (reads == 1) ApiResult.Success(CollectionSnapshot(collectionId, emptyList(), 1)) else ApiResult.NetworkError("offline")
        }
        override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> = ApiResult.NetworkError("Acknowledgement lost")
        override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> = error("No Undo expected")
    }

    @Test fun oldChooserDismissCannotCloseAReplacementOrNavigateFromAHiddenView() = runTest {
        val controller = CollectionSaveController(Transport(), backgroundScope, clock = collectionSaveTestClock); var visible = true; var dismissed = 0
        controller.bind(authority)
        controller.open(target("00000000-0000-0000-0000-000000000001")); runCurrent()
        val old = tvCollectionSavePresentation(controller.state.value, controller, { visible }, {}, { dismissed++ })!!
        controller.open(target("00000000-0000-0000-0000-000000000002")); runCurrent()
        val replacement = controller.state.value.layer!!
        old.dismiss()
        assertEquals(replacement, controller.state.value.layer); assertEquals(0, dismissed)
        val current = tvCollectionSavePresentation(controller.state.value, controller, { visible }, {}, { dismissed++ })!!
        visible = false; current.dismiss()
        assertEquals(replacement, controller.state.value.layer); assertEquals(0, dismissed)
    }

    @Test fun dismissalKeepsUncertainOperationAndRetiresOldReadCallback() = runTest {
        val transport = Transport(); val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock)
        controller.bind(authority); controller.open(target("00000000-0000-0000-0000-000000000001")); runCurrent()
        controller.choose(controller.state.value.layer!!.id, destination.identity.id); runCurrent()
        val original = controller.state.value.layer!!
        assertEquals(LayerState.Unconfirmed(WriteKind.SAVE), original.state)
        val p = tvCollectionSavePresentation(controller.state.value, controller, { true }, {}, {})!!
        val reads = transport.reads
        p.dismiss(); p.actions.single { it.id == "check_membership" }.select(); runCurrent()
        assertEquals(reads, transport.reads)
        assertNull(controller.state.value.layer)
        assertEquals(original.id, controller.state.value.save.recent.single().op)
        assertEquals(original.state, controller.state.value.save.recent.single().state)
    }
}

private const val KEEP = "636f6c6c-0000-4000-8000-0000000000aa"
