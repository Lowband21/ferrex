@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.channels.FileChannel
import java.nio.file.*
import java.time.Instant

class ReceiverLostTransferMetadataRetirementTest {
    @Test fun lostSourceAuthorizationRequiresItsOwnJoinedUnacceptedInventoryAndForcesTheReturnedSourceFact() = exercise(false)
    @Test fun lostDestinationPreparationUsesItsAllocatedFenceAndCannotBorrowTheSourceClosureOrLoadFromFacts() = exercise(true)

    private fun exercise(destination: Boolean) = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "lost-transfer-metadata-")
        val server = MockWebServer().also { it.start() }
        val at = "2026-10-14T12:00:00Z"
        fun id(offset: Long) = receiverUuidV7(Instant.parse(at).plusSeconds(offset).toEpochMilli())
        val origin = server.url("/").toString().trimEnd('/')
        val sourceEndpoint = rxEndpoint().copy(serverOrigin = origin)
        val destinationEndpoint = sourceEndpoint.copy(deviceSessionId = rxId(17), clientDeviceId = rxId(18), serverAuthSessionId = rxId(20))
        val sourceScope = ReceiverExecutionScope(sourceEndpoint, rxId(8), 4)
        val destinationScope = ReceiverExecutionScope(destinationEndpoint, rxId(21), 6)
        val endpoint = if (destination) destinationEndpoint else sourceEndpoint
        val scope = if (destination) destinationScope else sourceScope
        val role = if (destination) TransferEndpointRole.Destination else TransferEndpointRole.Source
        val source = rxSnapshot(sourceScope).copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer)))
        val empty = ReceiverSnapshot(1, ReceiverFence(destinationScope.incarnation, 6, 11), 9, null, RuntimeState.Idle, null, null,
            emptyList(), emptyList(), null, null, ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer)))
        val actual = if (destination) empty.copy(fence = empty.fence.copy(localGeneration = 12), sequence = 10) else source.copy(sequence = source.sequence + 1)
        val request = SubmitTransfer(1, id(0), at, "2026-10-14T12:00:30Z", TransferEndpoint(rxId(22), 2, source.expected(), 7),
            TransferEndpoint(rxId(23), 3, empty.expected(), 11), Placement.Now)
        val accepted = TransferReceipt(1, request.operationId, rxId(24), if (destination) 3 else 1, at, request.expiresAt,
            sourceScope.incarnation, destinationScope.incarnation, 7, 11, if (destination) TransferState.SourcePausedObserved else TransferState.Accepted,
            false, false, if (destination) rxId(25) else null, null, null, null, null, null)
        val delivery = TransferDelivery(if (destination) accepted.destinationOperationId else request.operationId, "a".repeat(64), request, accepted)
        val authorization = if (destination) connectedJson.encodeToString(PrepareTransferDestination(id(1), "2026-10-14T12:00:01Z", actual))
            else connectedJson.encodeToString(AuthorizeTransferSource(id(1), "2026-10-14T12:00:01Z", actual))
        val factual = if (destination) accepted.copy(sequence = 4, state = TransferState.DestinationStartUnknown, ownershipCommitted = true, destinationExecutionId = rxId(32))
            else accepted.copy(sequence = 3, state = TransferState.SourcePauseUnknown, sourceExecutionId = rxId(25))
        val executionId = if (destination) factual.destinationExecutionId else factual.sourceExecutionId
        var failForce = false; var joins = 0; var effects = 0
        val join = CompletableDeferred<Unit>()
        val native = object : ReceiverNativePort {
            override fun snapshot() = actual
            override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask { effects++; error("No returned permit exists") }
            override suspend fun joinDispatchBarrier() { joins++; join.await() }
        }
        val store = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined) { path ->
            if (failForce) error("Controlled original directory-force failure")
            FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
        }
        val executor = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
        fun client(session: WireUuid, token: String) = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, endpoint.accountId.value,
            "login", "publication", session.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), origin, token, { true }),
            OkHttpClient(), CompanionCommandJournal(root.resolve("companion").toFile()))
        val active = client(endpoint.serverAuthSessionId, "active")
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        suspend fun <T> actualIo(block: suspend () -> T): T {
            val pending = backgroundScope.async { block() }; runCurrent()
            return withContext(Dispatchers.Default) { withTimeout(10000) { pending.await() } }
        }
        try {
            assertTrue(executor.initialize())
            val captured = executor.captureTransferAuthorization(role, connectedJson.encodeToString(delivery), authorization, executor.authorizationSnapshot(scope)!!)!!
            assertEquals(authorization, store.read(scope).transfers.single().authorizationJson)
            server.enqueue(response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer),
                true, true, true, true, 64, 64, 30, 15))))
            assertTrue(actualIo { active.capabilities() } is CompanionHttpResult.Success); server.takeRequest()
            server.enqueue(MockResponse().setResponseCode(503))
            val receiver = ReceiverKey(endpoint.deviceSessionId.value, scope.incarnation.value)
            val lost = actualIo { if (destination) active.prepareTransferDestination(receiver, delivery, authorization) else active.authorizeTransferSource(receiver, delivery, authorization) }
            assertEquals(CompanionDelivery.Uncertain, (lost as CompanionHttpResult.Failure).delivery)
            assertEquals(authorization, server.takeRequest().body.readUtf8())
            server.enqueue(response(connectedJson.encodeToJsonElement(factual)))
            assertEquals(factual, (actualIo { active.receiverTransferFacts(origin, endpoint.serverAuthSessionId, delivery) } as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest().method)
            val closing = backgroundScope.async { executor.drain() }; runCurrent()
            assertFalse(closing.isCompleted); assertEquals(1, joins); assertEquals(0, effects)
            join.complete(Unit); runCurrent()
            val closed = closing.await()
            val proof = RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0)
            val retire = RetireTransferEndpoint(1, id(2), "2026-10-14T12:00:02Z", endpoint.serverAuthSessionId, executionId, actual.fence, proof)
            val body = "  " + connectedJson.encodeToString(retire) + "  "
            assertNull(executor.captureTransferMetadataRetirement(closed.copy(), delivery.endpointOperationId, factual, body))
            assertNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, factual,
                connectedJson.encodeToString(retire.copy(quiescence = proof.copy(drainedThrough = 1)))))
            if (destination) {
                assertNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, factual, body, knownSourceClosure = proof))
                assertNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, factual,
                    connectedJson.encodeToString(retire.copy(expected = empty.fence))))
            }
            failForce = true
            assertNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, factual, body))
            assertEquals(body, store.read(scope).transfers.single().retirementJson)
            failForce = false
            assertNotNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, factual, body))
            val retiredReceipt = if (destination) factual.copy(sequence = 5, state = TransferState.Superseded,
                targetFailedBeforeEffect = ReplacementTargetBeforeEffect(executionId!!, actual.fence)) else factual.copy(sequence = 5,
                state = TransferState.Cancelled, sourceOwnershipVerifiedAtClose = true, sourceFailedBeforeEffect = ReplacementTargetBeforeEffect(executionId!!, actual.fence))
            val queue = QueueSnapshot(1, 7, emptyList(), emptyList(), null, false)
            val retired = RetiredTransferFacts(1, endpoint.serverAuthSessionId, role, true, true, retiredReceipt, queue, queue.copy(revision = 11), false, false,
                if (destination) null else proof.witnessId, if (destination) proof.witnessId else null)
            val renewed = client(rxId(55), "retirement")
            server.enqueue(response(connectedJson.encodeToJsonElement(retired)))
            val result = actualIo { renewed.retireTransferEndpointMetadata(origin, endpoint.serverAuthSessionId, delivery.copy(receipt = factual), role,
                captured.authorizationJson, null, body) }
            assertTrue("Lost endpoint metadata retirement: $result", result is CompanionHttpResult.Success)
            val posted = server.takeRequest()
            assertEquals(body, posted.body.readUtf8()); assertEquals("Bearer retirement", posted.getHeader("Authorization"))
            failForce = true
            assertNull(executor.mergeRetiredTransferMetadataFacts(delivery.endpointOperationId, retired))
            failForce = false
            assertEquals(retired, executor.mergeRetiredTransferMetadataFacts(delivery.endpointOperationId, retired)!!.retiredFacts)
            val aggregate = retired.copy(receipt = retiredReceipt.copy(sequence = 6, sourceFailedBeforeEffect = null, targetFailedBeforeEffect = null),
                sourcePauseEffectUnknown = !destination, destinationLoadEffectUnknown = destination)
            val merged = executor.mergeRetiredTransferMetadataFacts(delivery.endpointOperationId, aggregate)!!.retiredFacts!!
            assertFalse(merged.sourcePauseEffectUnknown); assertFalse(merged.destinationLoadEffectUnknown)
            assertEquals(if (destination) retiredReceipt.targetFailedBeforeEffect else retiredReceipt.sourceFailedBeforeEffect,
                if (destination) merged.receipt.targetFailedBeforeEffect else merged.receipt.sourceFailedBeforeEffect)
            val inventory = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined).read(scope)
            assertEquals(merged, inventory.transfers.single().retiredFacts)
            assertTrue(inventory.records.isEmpty()); assertNull(inventory.executorInstanceId); assertEquals(0L, inventory.lastDispatchSequence)
            assertEquals(1, joins); assertEquals(0, effects); assertFalse(ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 }).initialize())
        } finally { server.shutdown(); root.toFile().deleteRecursively() }
    }
}
