@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.watch

import com.ferrex.android.core.channels.channelBinding
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.home.HomeFileOps
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.nio.file.Path

class GlobalWatchOwnerTest {
    private fun id(n: Int) = WireUuid("00000000-0000-0000-0000-${n.toString().padStart(12, '0')}")
    private fun binding() = channelBinding().let { GlobalWatchBinding(it.route, it.policyRevision, it.corpusRevision) }
    private fun item() = GlobalWatchItem(MediaId(MediaId.Kind.Movie, id(10)), CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 550), false, 4, 7, null)
    private class Transport(var bound: GlobalWatchBinding, var value: GlobalWatchItem) : GlobalWatchTransport {
        val requests = mutableListOf<Pair<ManualWatchRequest, String>>()
        val queries = mutableListOf<GlobalWatchQuery>()
        var queryGate: CompletableDeferred<GlobalWatchResponse>? = null
        var commandGate: CompletableDeferred<Unit>? = null
        var lose = false
        var receipt: ManualWatchReceipt? = null
        override fun current(binding: GlobalWatchBinding) = binding == bound
        override suspend fun query(binding: GlobalWatchBinding, query: GlobalWatchQuery): GlobalWatchReply<GlobalWatchResponse> {
            queries += query
            return GlobalWatchReply.Success(queryGate?.await() ?: GlobalWatchResponse(2, listOf(value), 80))
        }
        override suspend fun command(binding: GlobalWatchBinding, request: ManualWatchRequest, originalBody: String): GlobalWatchReply<ManualWatchReceipt> {
            requests += request to originalBody
            commandGate?.await()
            if (lose) { lose = false; return GlobalWatchReply.Failure("lost ACK", GlobalWatchDelivery.Uncertain) }
            return GlobalWatchReply.Success(requireNotNull(receipt))
        }
    }

    @Test fun lostAcknowledgementColdRecoveryAndUndoRetainOriginalCommandAndServerActionWithoutOptimisticCount() = runTest {
        val main = StandardTestDispatcher(testScheduler); Dispatchers.setMain(main)
        val directory = Files.createTempDirectory("manual-watch-recovery-")
        val binding = binding(); val initial = item(); val transport = Transport(binding, initial)
        var ids = 20; var commits = 0
        val process = CoroutineScope(SupervisorJob() + main)
        fun make() = GlobalWatchOwner(transport, FileManualWatchStore({ directory }), process, { binding },
            { GlobalWatchFeatures(true, true) }, { commits++ }, io = UnconfinedTestDispatcher(testScheduler), newId = { id(ids++) })
        var owner = make()
        try {
            owner.bind(binding); runCurrent(); assertTrue(owner.refresh(listOf(initial.mediaId)).also { runCurrent() }.await())
            var visit = true
            val first = owner.presentation(initial.mediaId) { visit }
            assertEquals(4L, first.item!!.completionCount)
            transport.lose = true
            val lost = first.markWatched!!.invoke(); runCurrent()
            val recovery = lost.await() as ManualWatchOutcome.RecoveryRequired
            val original = transport.requests.single()
            assertEquals(ManualWatchCommand.MarkWatched(initial.mediaId, 7), original.first.command)
            assertEquals(4L, owner.state.value.items.getValue(initial.mediaId).completionCount)
            assertNull(owner.presentation(initial.mediaId) { true }.markWatched)
            owner.close()
            val completed = initial.copy(isWatched = true, completionCount = 5, revision = 8, lastCompletedAt = 100)
            transport.value = completed
            val action = id(30)
            transport.receipt = ManualWatchReceipt(original.first.commandId, action, null, listOf(completed), 90, 1, true)
            owner = make(); owner.bind(binding); runCurrent()
            assertEquals(1, transport.requests.size) // Cold restore performs no mutation.
            val replay = owner.recover(recovery.commandId); runCurrent()
            assertTrue(replay.await() is ManualWatchOutcome.Committed)
            assertEquals(original, transport.requests.last())
            assertEquals(5L, owner.state.value.items.getValue(initial.mediaId).completionCount)
            assertEquals(1, commits)
            val displayedUndo = owner.presentation(initial.mediaId) { visit }
            assertNotNull(displayedUndo.undo)
            visit = false
            val stale = displayedUndo.undo!!.invoke(); runCurrent()
            assertTrue(stale.await() is ManualWatchOutcome.Unavailable); assertEquals(2, transport.requests.size)
            visit = true
            val undone = completed.copy(isWatched = false, completionCount = 4, revision = 9)
            transport.receipt = ManualWatchReceipt(id(ids), id(31), action, listOf(undone), 91, -1, true)
            val undo = owner.presentation(initial.mediaId) { visit }.undo!!.invoke(); runCurrent()
            assertTrue(undo.await() is ManualWatchOutcome.Committed)
            assertEquals(ManualWatchCommand.Undo(action), transport.requests.last().first.command)
            assertEquals(4L, owner.state.value.items.getValue(initial.mediaId).completionCount)
            assertNull(owner.presentation(initial.mediaId) { true }.undo)
            assertEquals(2, commits)
            val lateOriginal = owner.recover(original.first.commandId); runCurrent()
            assertTrue(lateOriginal.await() is ManualWatchOutcome.Unavailable); assertEquals(3, transport.requests.size)
        } finally { owner.close(); process.cancel(); runCurrent(); Dispatchers.resetMain(); directory.toFile().deleteRecursively() }
    }

    @Test fun oldReadCannotOverwriteManualReceiptAndAuthorityOrVisitChangeCannotDispatchDisplayedRevision() = runTest {
        val main = StandardTestDispatcher(testScheduler); Dispatchers.setMain(main)
        val directory = Files.createTempDirectory("manual-watch-currentness-")
        val originalBinding = binding(); var currentBinding = originalBinding
        val initial = item(); val transport = Transport(originalBinding, initial)
        val process = CoroutineScope(SupervisorJob() + main)
        var ids = 40
        val owner = GlobalWatchOwner(transport, FileManualWatchStore({ directory }), process, { currentBinding },
            { GlobalWatchFeatures(true, false) }, {}, io = UnconfinedTestDispatcher(testScheduler), newId = { id(ids++) })
        try {
            owner.bind(originalBinding); runCurrent(); owner.refresh(listOf(initial.mediaId)); runCurrent()
            val old = owner.presentation(initial.mediaId) { true }
            transport.queryGate = CompletableDeferred()
            val read = owner.refresh(listOf(initial.mediaId)); runCurrent()
            assertTrue(old.markWatched!!.invoke().also { runCurrent() }.await() is ManualWatchOutcome.Unavailable)
            assertTrue(transport.requests.isEmpty())
            transport.queryGate!!.complete(GlobalWatchResponse(2, listOf(initial), 80)); runCurrent(); assertTrue(read.await())
            val updated = initial.copy(isWatched = true, completionCount = 5, revision = 8)
            transport.receipt = ManualWatchReceipt(id(ids), id(50), null, listOf(updated), 90, 1, true)
            transport.queryGate = null
            transport.commandGate = CompletableDeferred()
            val marked = owner.presentation(initial.mediaId) { true }.markWatched!!.invoke(); runCurrent()
            transport.queryGate = CompletableDeferred()
            val lateRead = owner.refresh(listOf(initial.mediaId)); runCurrent()
            transport.commandGate!!.complete(Unit); runCurrent(); assertTrue(marked.await() is ManualWatchOutcome.Committed)
            transport.queryGate!!.complete(GlobalWatchResponse(2, listOf(initial), 80)); runCurrent()
            assertFalse(lateRead.await())
            assertEquals(8L, owner.state.value.items.getValue(initial.mediaId).revision)
            transport.queryGate = null; transport.commandGate = null
            val displayed = owner.presentation(initial.mediaId) { true }
            currentBinding = originalBinding.copy(corpusRevision = 99); transport.bound = currentBinding
            owner.bind(currentBinding); runCurrent()
            assertTrue(displayed.markUnwatched!!.invoke().also { runCurrent() }.await() is ManualWatchOutcome.Unavailable)
            assertEquals(1, transport.requests.size); assertTrue(owner.state.value.items.isEmpty())
            assertNull(owner.presentation(initial.mediaId) { true }.markWatched)
            owner.refresh(listOf(initial.mediaId)); runCurrent()
            assertEquals(7L, owner.state.value.items.getValue(initial.mediaId).revision) // Actual read, never earlier authority cache.
        } finally { owner.close(); process.cancel(); runCurrent(); Dispatchers.resetMain(); directory.toFile().deleteRecursively() }
    }

    @Test fun unconfirmedDispatchIntentStopsHttpAndColdRecoveryRetainsItsOriginalBody() = runTest {
        val main = StandardTestDispatcher(testScheduler); Dispatchers.setMain(main)
        val directory = Files.createTempDirectory("manual-watch-force-")
        val binding = binding(); val initial = item(); val transport = Transport(binding, initial)
        val process = CoroutineScope(SupervisorJob() + main)
        var writes = 0
        val files = object : HomeFileOps() {
            override fun writeSync(path: Path, bytes: ByteArray) {
                if (++writes == 2) throw java.io.IOException("Original dispatch intent was not forced")
                super.writeSync(path, bytes)
            }
        }
        var owner = GlobalWatchOwner(transport, FileManualWatchStore({ directory }, files), process, { binding },
            { GlobalWatchFeatures(true, true) }, {}, io = UnconfinedTestDispatcher(testScheduler), newId = { id(60) })
        try {
            owner.bind(binding); runCurrent(); owner.refresh(listOf(initial.mediaId)); runCurrent()
            val first = owner.presentation(initial.mediaId) { true }.markWatched!!.invoke(); runCurrent()
            assertTrue(first.await() is ManualWatchOutcome.RecoveryRequired)
            assertTrue(transport.requests.isEmpty())
            assertEquals(ManualWatchPhase.StorageBlocked, owner.state.value.manual!!.phase)
            owner.close()
            val retained = (FileManualWatchStore({ directory }).read(binding.scope) as ManualWatchStored.Record).value
            transport.receipt = ManualWatchReceipt(retained.request().commandId, id(61), null,
                listOf(initial.copy(isWatched = true, completionCount = 5, revision = 8)), 90, 1, true)
            owner = GlobalWatchOwner(transport, FileManualWatchStore({ directory }), process, { binding },
                { GlobalWatchFeatures(true, true) }, {}, io = UnconfinedTestDispatcher(testScheduler), newId = { error("Recovery must not mint ID") })
            owner.bind(binding); runCurrent(); assertTrue(transport.requests.isEmpty())
            val replay = owner.recover(retained.request().commandId); runCurrent()
            assertTrue(replay.await() is ManualWatchOutcome.Committed)
            assertEquals(retained.originalBody, transport.requests.single().second)
        } finally { owner.close(); process.cancel(); runCurrent(); Dispatchers.resetMain(); directory.toFile().deleteRecursively() }
    }

    @Test fun visitLossDuringOriginalForcePublishesRecoverableIdentityWithoutDispatchAndCurrentReadRestoresMarkAfterInvalidation() = runTest {
        val main = StandardTestDispatcher(testScheduler); Dispatchers.setMain(main)
        val directory = Files.createTempDirectory("manual-watch-staged-visit-")
        val binding = binding(); val initial = item(); val transport = Transport(binding, initial)
        val process = CoroutineScope(SupervisorJob() + main)
        var visit = true
        var firstForce = true
        val disk = FileManualWatchStore({ directory })
        val store = object : ManualWatchStore {
            override fun read(scope: com.ferrex.android.core.home.HomeScope) = disk.read(scope)
            override fun write(record: ManualWatchRecord) {
                disk.write(record)
                if (firstForce) { firstForce = false; visit = false }
            }
        }
        val owner = GlobalWatchOwner(transport, store, process, { binding }, { GlobalWatchFeatures(true, true) }, {},
            io = UnconfinedTestDispatcher(testScheduler), newId = { id(70) })
        try {
            owner.bind(binding); runCurrent(); owner.refresh(listOf(initial.mediaId)); runCurrent()
            val displayed = owner.presentation(initial.mediaId) { visit }
            val admission = displayed.markWatched!!.invoke(); runCurrent()
            val lost = admission.await() as ManualWatchOutcome.RecoveryRequired
            val retained = (disk.read(binding.scope) as ManualWatchStored.Record).value
            assertEquals(retained.request().commandId, lost.commandId)
            assertEquals(retained.request().commandId, owner.state.value.manual!!.commandId)
            assertEquals(ManualWatchPhase.RecoveryRequired, owner.state.value.manual!!.phase)
            assertFalse(retained.dispatchMayHaveOccurred); assertTrue(transport.requests.isEmpty())
            visit = true
            assertNotNull(owner.presentation(initial.mediaId) { visit }.recover) // The same-process Phone notice can recover this original.
            val receiptItem = initial.copy(isWatched = true, completionCount = 5, revision = 8)
            transport.receipt = ManualWatchReceipt(retained.request().commandId, id(71), null, listOf(receiptItem), 90, 1, true)
            val recovered = owner.presentation(initial.mediaId) { visit }.recover!!.invoke(); runCurrent()
            assertTrue(recovered.await() is ManualWatchOutcome.Committed)
            assertEquals(retained.originalBody, transport.requests.single().second)
            val oldManual = owner.presentation(initial.mediaId) { visit }.markUnwatched!!
            transport.value = receiptItem.copy(isWatched = false, revision = 9) // Actual Clear progress/global response; count stays server-owned.
            withContext(main) { owner.invalidateFacts() }
            assertTrue(owner.state.value.items.isEmpty())
            val read = process.async {
                com.ferrex.android.ui.home.refreshPhoneGlobalWatchAfterInvalidation(owner, initial.mediaId) { visit }
            }
            runCurrent(); read.await()
            assertEquals(transport.value, owner.presentation(initial.mediaId) { visit }.item)
            assertNotNull(owner.presentation(initial.mediaId) { visit }.markWatched)
            assertTrue(oldManual().also { runCurrent() }.await() is ManualWatchOutcome.Unavailable)
            val reads = transport.queries.size
            visit = false
            val hidden = process.async {
                com.ferrex.android.ui.home.refreshPhoneGlobalWatchAfterInvalidation(owner, initial.mediaId) { visit }
            }
            runCurrent(); hidden.await()
            assertEquals(reads, transport.queries.size); assertEquals(1, transport.requests.size)
        } finally { owner.close(); process.cancel(); runCurrent(); Dispatchers.resetMain(); directory.toFile().deleteRecursively() }
    }
}
