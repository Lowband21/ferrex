package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.time.Instant
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class OrdinaryNextEpisodeClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt; private val until = request().expiresAt
    private fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
    private fun source() = snapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected, ActionKind.NextEpisode)))
    private fun empty() = source().copy(fence = source().fence.copy(localGeneration = 5), sequence = 7, context = null, state = RuntimeState.Idle, position = null)
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun exactNextIntentQuiescesOriginalSourceThenLoadsOnlyServerPreparedSuccessorAndPreservesOriginalReceiptAndNoLoadFacts() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value)
            val journal = CompanionCommandJournal(root)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), journal)
            server.enqueue(reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected, ActionKind.NextEpisode), true, true, true, false, 64, 64, 30, 15)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            val original = SubmitCommand(1, id(1), at, until, wireId(21), 2, source().expected(), Action.NextEpisode)
            val pending = CommandReceipt(1, original.operationId, 1, at, until, original.expected, original.action, Execution.Pending, null, null, null)
            val captured = (client.prepare(original) as CompanionHttpResult.Success).value
            server.enqueue(reply(pending)); assertTrue(client.submit(captured) is CompanionHttpResult.Success)
            val intentPost = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals(Action.NextEpisode, connectedJson.decodeFromString<SubmitCommand>(intentPost.body.readUtf8()).action)
            val delivery = CommandDelivery(1, pending, "a".repeat(64))
            val sourcePermit = ExecutionPermit(wireId(50), original.operationId, until, source().expected(), Action.NextEpisode, null)
            val before = server.requestCount
            val movie = source().copy(context = PlaybackContext.Ordinary(ordinary().binding.copy(mediaId = MediaId(MediaId.Kind.Movie, wireId(10)), canonicalMediaKey = CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 42))))
            assertTrue(client.authorizeOrdinaryNextEpisode(delivery.copy(receipt = pending.copy(expected = movie.expected())), movie) is CompanionHttpResult.Failure)
            assertTrue(client.authorizeOrdinaryNextEpisode(delivery, source().copy(fence = source().fence.copy(localGeneration = 6))) is CompanionHttpResult.Failure)
            assertEquals(before, server.requestCount)
            server.enqueue(reply(sourcePermit))
            val quiesce = (client.authorizeOrdinaryNextEpisode(delivery, source()) as CompanionHttpResult.Success).value
            val sourcePost = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/authorize", sourcePost.path)
            assertEquals(AuthorizeCommand(delivery.payloadDigest, source()), connectedJson.decodeFromString<AuthorizeCommand>(sourcePost.body.readUtf8()))
            assertEquals(ReceiverAuthorizationPurpose.OrdinarySourceQuiesce, quiesce.purpose); assertNull(quiesce.permit.prepared)
            assertNotNull(quiesce.takeForExecutor()); assertNull(quiesce.takeForExecutor())
            val sourceReceipt = pending.copy(sequence = 2, execution = Execution.Authorized, executionId = sourcePermit.executionId)
            journal.transition(authority, original.operationId, CompanionJournalPhase.Uncertain, sourceReceipt)
            val paused = source().copy(state = RuntimeState.Paused, sequence = 6)
            val stop = buildJsonObject { put("kind", "ordinary"); put("request", buildJsonObject {
                put("command_id", wireId(202).value); put("binding", connectedJson.encodeToJsonElement(ordinary().binding))
                put("local_engine_generation", 81); put("event_sequence", 403); put("position_ms", 30_000); put("duration_ms", 100_000)
                put("terminal", "stop"); put("expected_viewing_revision", 12)
            }) }
            val packet = AuthorizeOrdinaryReplacement(1, id(2), at, sourcePermit.executionId, paused,
                RetiredExecutorQuiescence(id(3), wireId(203), 4, 4), stop, empty())
            val nextBinding = ordinary().binding.copy(viewingId = wireId(10), mediaId = MediaId(MediaId.Kind.Episode, wireId(11)), deviceId = wireId(92),
                deliveryId = wireId(12), canonicalMediaKey = CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 42, 2, 4), serverGeneration = 6, revision = 7)
            val prepared = PreparedPlayback.Ordinary(nextBinding, 13, 1000)
            val load = sourcePermit.copy(executionId = wireId(51), expected = empty().expected(), prepared = prepared)
            val authorized = pending.copy(sequence = 3, execution = Execution.Authorized, executionId = load.executionId, reason = "replacement_source_closed_before_load")
            val bytes = " \n" + connectedJson.encodeToString(packet) + "\n "
            server.enqueue(reply<OrdinaryReplacementReply>(OrdinaryReplacementReply.Prepare(authorized, load)))
            val fresh = ((client.authorizeOrdinaryReplacement(delivery, sourcePermit, bytes) as CompanionHttpResult.Success).value as OrdinaryReplacementResult.Prepared).authorization
            val replacement = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/authorize-ordinary-replacement", replacement.path); assertEquals(bytes, replacement.body.readUtf8())
            assertEquals(Action.NextEpisode, fresh.permit.action); assertEquals(original.expected, fresh.originalExpected); assertEquals(empty().expected(), fresh.permit.expected)
            assertEquals(ReceiverAuthorizationPurpose.OrdinaryReplacementLoad, fresh.purpose); assertEquals(13L, (fresh.permit.prepared as PreparedPlayback.Ordinary).initialViewingRevision)
            assertNotNull(fresh.takeForExecutor()); assertNull(fresh.takeForExecutor())
            journal.transition(authority, original.operationId, CompanionJournalPhase.Uncertain, authorized)
            for (wrong in listOf(nextBinding.copy(canonicalMediaKey = CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 99, 2, 4)),
                nextBinding.copy(canonicalMediaKey = CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 42, 2, 3)), nextBinding.copy(mediaId = ordinary().binding.mediaId))) {
                server.enqueue(reply<OrdinaryReplacementReply>(OrdinaryReplacementReply.Prepare(authorized, load.copy(prepared = prepared.copy(binding = wrong)))))
                assertEquals(CompanionHttpFailure.InvalidResponse, (client.authorizeOrdinaryReplacement(delivery, sourcePermit, bytes) as CompanionHttpResult.Failure).reason)
                server.takeRequest(1, TimeUnit.SECONDS)
            }
            val actual = empty().copy(sequence = 8, context = PlaybackContext.Ordinary(nextBinding), state = RuntimeState.Paused, position = null)
            val started = ObservedCommand(load.executionId, null, ObservedEffect.Started(actual.context!!, null), actual)
            val done = authorized.copy(sequence = 4, execution = Execution.Observed, observed = started.effect)
            server.enqueue(reply(done)); assertEquals(done, (client.observeReceiver(delivery, load, started) as CompanionHttpResult.Success).value)
            val observed = server.takeRequest(1, TimeUnit.SECONDS)!!; assertEquals(started, connectedJson.decodeFromString<ObservedCommand>(observed.body.readUtf8()))
            assertNull((done.observed as ObservedEffect.Started).firstPosition)
            server.enqueue(reply<OrdinaryReplacementReply>(OrdinaryReplacementReply.Facts(done)))
            assertTrue((client.authorizeOrdinaryReplacement(delivery, sourcePermit, bytes) as CompanionHttpResult.Success).value is OrdinaryReplacementResult.Facts)
            server.takeRequest(1, TimeUnit.SECONDS)
            // Independent no-dispatch facts on another original Next operation survive authority retirement.
            val another = original.copy(operationId = id(4)); journal.prepare(authority, connectedJson.encodeToString(another), another)
            val source2 = sourceReceipt.copy(operationId = another.operationId)
            journal.transition(authority, another.operationId, CompanionJournalPhase.Uncertain, source2)
            val load2 = authorized.copy(operationId = another.operationId)
            journal.transition(authority, another.operationId, CompanionJournalPhase.Uncertain, load2)
            val positive = ReplacementTargetBeforeEffect(load.executionId, load.expected.fence)
            val unknown = load2.copy(sequence = 4, execution = Execution.Unknown, reason = "replacement_source_closed_load_failed_before_effect")
            val retired = journal.retire(authority, another.operationId, RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Controller, true, true, unknown, true, positive))
            assertEquals(positive, retired.targetFailedBeforeEffect); assertTrue(retired.effectUnknown)
            assertEquals(Action.NextEpisode, CompanionCommandJournal(root).recover(authority).single { it.operationId == another.operationId }.lastReceipt!!.action)
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { it.readText().contains("\"permit\"") })
        } finally { server.shutdown() }
    }
}
