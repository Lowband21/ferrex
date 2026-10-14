package com.ferrex.android.core.di

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.ordinary.*
import com.ferrex.android.core.playback.receiver.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.channels.FileChannel
import java.nio.file.*
import java.net.InetAddress
import java.time.Instant
import java.util.concurrent.atomic.AtomicInteger

class AndroidBoundaryRetirementRepairTest {
    @Test fun committedOriginalRetirementLostAckAndFailedFactForceRepairsFromNewReadbackWithoutRecaptureOrPost() = runTest {
        val directory = Files.createTempDirectory("boundary-retirement-repair-")
        val server = MockWebServer()
        val posts = AtomicInteger()
        var failForce = false
        var forceAttempts = 0
        var originalForceAttempts = 0
        val store = ReceiverExecutionFileStore({ directory }, Dispatchers.Unconfined) { path ->
            if (failForce) error("Controlled directory force failure")
            FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
        }
        val issued = "2026-10-14T12:00:00Z"
        fun id(second: Long) = receiverUuidV7(Instant.parse(issued).plusSeconds(second).toEpochMilli())
        val before = rxSnapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary),
            listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)))
        val ended = before.copy(sequence = before.sequence + 1, state = RuntimeState.Ended)
        val sourceProof = RetiredExecutorQuiescence(id(0), rxId(70), 0, 0)
        val source = rxScope()
        val targetScope = source.copy(predecessorClosureWitness = sourceProof.witnessId)
        val eof = OrdinaryViewingObservationRequest(rxId(71), (before.context as PlaybackContext.Ordinary).binding, 81, 403,
            ended.position!!.positionMs, ended.position.durationMs, OrdinaryTerminal.Eof, 5)
        val original = SubmitQueueBoundary(1, id(1), "2026-10-14T12:00:01Z", "2026-10-14T12:00:30Z", 7, before.expected(), ended,
            buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(eof)) }, sourceProof)
        val choice = QueueBoundaryChoice.ResumeContinuation(ContextKind.Ordinary)
        val decision = QueueBoundaryReceipt(1, original.operationId, 1, original.issuedAt, original.expiresAt, original.expected, 7,
            choice, QueueBoundaryState.Selected, true, null, null, null)
        val idle = ended.copy(sequence = ended.sequence + 1, fence = ended.fence.copy(localGeneration = ended.fence.localGeneration + 1),
            context = null, state = RuntimeState.Idle, position = null)
        val preparation = PrepareQueueBoundary(1, id(2), "2026-10-14T12:00:02Z", idle)
        val binding = (before.context as PlaybackContext.Ordinary).binding.copy(viewingId = rxId(72), deliveryId = rxId(73))
        val permit = QueueBoundaryPermit(rxId(74), original.operationId, original.expiresAt, idle.expected(),
            PreparedPlayback.Ordinary(binding, 17, 711))
        val authorized = decision.copy(sequence = 2, state = QueueBoundaryState.LoadAuthorized, executionId = permit.executionId)
        val proof = RetiredExecutorQuiescence(id(3), rxId(75), 0, 0)
        val retirement = RetireQueueBoundary(1, id(4), "2026-10-14T12:00:04Z", source.endpoint.serverAuthSessionId,
            permit.executionId, idle.fence, proof)
        val body = "  " + connectedJson.encodeToString(retirement) + "  "
        val metadata = ReceiverQueueBoundaryRequest(targetScope, source, connectedJson.encodeToString(original), 0,
            connectedJson.encodeToString(decision), connectedJson.encodeToString(preparation), body,
            connectedJson.encodeToString(authorized), ReceiverBoundaryFirstPrepared(connectedJson.encodeToString(permit), connectedJson.encodeToString(authorized)))
        val failed = authorized.copy(sequence = 3, state = QueueBoundaryState.LoadFailedBeforeEffect,
            targetFailedBeforeEffect = ReplacementTargetBeforeEffect(permit.executionId, idle.fence))
        val fact = RetiredQueueBoundaryFacts(1, source.endpoint.serverAuthSessionId, true, true, failed,
            QueueSnapshot(1, 8, emptyList(), emptyList(), ContextKind.Ordinary, false), false, retirement.requestId, proof.witnessId)
        var committed = false
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = if (request.method == "POST") {
                assertEquals(body, request.body.readUtf8()); posts.incrementAndGet(); committed = true
                MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
            } else {
                assertTrue(committed); MockResponse().setBody(connectedJson.encodeToString(fact))
            }
        }
        val http = OkHttpClient.Builder().retryOnConnectionFailure(false).build()
        val readHttp = OkHttpClient()
        suspend fun postOriginal(raw: String): RetiredQueueBoundaryFacts? = withContext(Dispatchers.IO) {
            try { http.newCall(Request.Builder().url(server.url("/retire").newBuilder().host("127.0.0.1").build()).post(raw.toRequestBody("application/json".toMediaType())).build())
                .execute().use { connectedJson.decodeFromString<RetiredQueueBoundaryFacts>(it.body!!.string()) } }
            catch (_: Exception) { null }
        }
        suspend fun readFact(): RetiredQueueBoundaryFacts = withContext(Dispatchers.IO) {
            readHttp.newCall(Request.Builder().url(server.url("/facts").newBuilder().host("127.0.0.1").build()).build()).execute().use {
                connectedJson.decodeFromString(it.body!!.string())
            }
        }
        suspend fun forceFact(incoming: RetiredQueueBoundaryFacts): Boolean {
            forceAttempts++
            return try {
                val retained = store.read(targetScope).queueBoundaries.single()
                val merged = mergeBoundaryMetadataRetiredFacts(retained, retained.retiredFacts, incoming)
                store.captureBoundary(retained.copy(retiredFacts = merged)); true
            } catch (_: Exception) { false }
        }
        suspend fun forceOriginal(): Boolean {
            originalForceAttempts++
            return try { store.captureBoundary(store.read(targetScope).queueBoundaries.single()); true }
            catch (_: Exception) { false }
        }
        try {
            server.start(InetAddress.getByName("127.0.0.1"), 0); store.captureBoundary(metadata)
            failForce = true
            assertFalse(repairOriginalBoundaryRetirement(metadata, null, ::forceFact, ::forceOriginal, ::postOriginal))
            assertEquals(0, posts.get()); assertEquals(0, forceAttempts)
            failForce = false
            assertFalse(repairOriginalBoundaryRetirement(metadata, null, ::forceFact, ::forceOriginal, ::postOriginal))
            assertTrue(committed); assertEquals(1, posts.get()); assertEquals(0, forceAttempts)
            val readback = readFact()
            assertEquals(QueueBoundaryState.LoadFailedBeforeEffect, readback.lastReceipt.state)
            failForce = true
            assertFalse(repairOriginalBoundaryRetirement(store.read(targetScope).queueBoundaries.single(), readback, ::forceFact, ::forceOriginal,
                { error("Committed matching readback must not POST") }))
            failForce = false
            val retained = store.read(targetScope).queueBoundaries.single()
            assertEquals(body, retained.retirementJson)
            assertEquals(QueueBoundaryState.LoadAuthorized, connectedJson.decodeFromString<QueueBoundaryReceipt>(retained.retirementReceiptJson!!).state)
            assertTrue(repairOriginalBoundaryRetirement(retained, readFact(), ::forceFact, ::forceOriginal,
                { error("Force repair must keep the original committed operation") }))
            val settled = store.read(targetScope)
            assertTrue(settled.records.isEmpty()); assertEquals(2, forceAttempts); assertEquals(1, posts.get())
            assertEquals(2, originalForceAttempts)
            assertEquals(body, settled.queueBoundaries.single().retirementJson)
            assertEquals(3L, settled.queueBoundaries.single().retiredFacts!!.lastReceipt.sequence)
            assertFalse(settled.queueBoundaries.single().retiredFacts!!.loadEffectUnknown)
        } finally { server.shutdown(); directory.toFile().deleteRecursively() }
    }
}
