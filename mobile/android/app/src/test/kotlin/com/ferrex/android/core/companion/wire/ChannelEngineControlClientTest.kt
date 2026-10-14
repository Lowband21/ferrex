package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.buildJsonObject
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ChannelEngineControlClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun identifiedChannelPureEngineEffectsCarryNoPreparedOrSdkProgressAndNegotiatedContextAndOriginalTicketRemainMandatory() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val ticket = ChannelPlaybackTicket(wireId(100), wireId(101), wireId(102), wireId(103), 7, null, ordinary().binding.mediaId, 1000)
            val contexts = listOf<PlaybackContext>(PlaybackContext.FiniteChannel(8, 9, ticket), PlaybackContext.PersonalChannel(8, 9,
                PersonalChannelPlaybackTicket(ticket.directiveId, ticket.channelId, ticket.sessionId, ticket.occurrenceId, ticket.serverGeneration, null,
                    ticket.mediaId, ticket.resumePositionMs, ChannelViewingBinding(1, wireId(110), wireId(111), wireId(112), ordinary().binding.canonicalMediaKey,
                        ProgressPolicy.Independent, wireId(113), 2))))
            val actions = listOf<Action>(Action.Play, Action.Pause, Action.Seek(32_000), Action.SetVolume(600), Action.SetMuted(true),
                Action.SelectAudio("audio:1"), Action.SelectSubtitle("sub:1"), Action.SelectSubtitle(null))
            val kinds = actions.map { it.actionKind() }.distinct()
            val cap = ConnectedServiceCapabilities(1, ContextKind.entries, kinds, true, true, false, false, 64, 64, 30, 15)
            server.enqueue(reply(cap)); assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            for ((c, context) in contexts.withIndex()) for ((i, action) in actions.withIndex()) {
                val source = snapshot().copy(context = context, capabilities = ReceiverCapabilities(ContextKind.entries, kinds))
                val receipt = CommandReceipt(1, wireId(200 + c * 10 + i), 1, request().issuedAt, request().expiresAt, source.expected(), action, Execution.Pending, null, null, null)
                val delivery = CommandDelivery(1, receipt, "a".repeat(64))
                val permit = ExecutionPermit(wireId(300 + c * 10 + i), receipt.operationId, request().expiresAt, source.expected(), action, null)
                server.enqueue(reply(permit))
                val token = (client.authorizeReceiver(delivery, source) as CompanionHttpResult.Success).value
                val authorize = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals(AuthorizeCommand(delivery.payloadDigest, source), connectedJson.decodeFromString<AuthorizeCommand>(authorize.body.readUtf8()))
                assertEquals(ReceiverAuthorizationPurpose.Control, token.purpose); assertNull(token.permit.prepared)
                assertNotNull(token.takeForExecutor()); assertNull(token.takeForExecutor())
                val effect: ObservedEffect = when (action) {
                    Action.Play -> ObservedEffect.PlaybackState(true); Action.Pause -> ObservedEffect.PlaybackState(false)
                    is Action.Seek -> ObservedEffect.Seek(ConfirmedPosition(10, action.positionMs, 100_000))
                    is Action.SetVolume -> ObservedEffect.Volume(PlayerVolume(action.level, false))
                    is Action.SetMuted -> ObservedEffect.Volume(PlayerVolume(500, action.muted))
                    is Action.SelectAudio -> ObservedEffect.Audio(action.trackId)
                    is Action.SelectSubtitle -> ObservedEffect.Subtitle(action.trackId)
                    else -> error("Not pure engine action")
                }
                val actual = source.copy(sequence = 6,
                    state = if (action == Action.Pause) RuntimeState.Paused else RuntimeState.Playing,
                    position = (effect as? ObservedEffect.Seek)?.position ?: source.position,
                    volume = (effect as? ObservedEffect.Volume)?.volume ?: source.volume,
                    selectedSubtitle = if (action is Action.SelectSubtitle) action.trackId else source.selectedSubtitle)
                val packet = ObservedCommand(permit.executionId, null, effect, actual)
                val before = server.requestCount
                assertTrue(client.observeReceiver(delivery, permit, packet.copy(progress = buildJsonObject {})) is CompanionHttpResult.Failure)
                assertTrue(client.observeReceiver(delivery, permit, packet.copy(executionId = wireId(999))) is CompanionHttpResult.Failure)
                val forged = when (context) {
                    is PlaybackContext.FiniteChannel -> context.copy(ticket = context.ticket.copy(occurrenceId = wireId(999)))
                    is PlaybackContext.PersonalChannel -> context.copy(ticket = context.ticket.copy(viewingBinding = context.ticket.viewingBinding.copy(cursorCycle = 3)))
                    else -> error("Not channel context")
                }
                assertTrue(client.observeReceiver(delivery, permit, packet.copy(snapshot = actual.copy(context = forged))) is CompanionHttpResult.Failure)
                assertEquals(before, server.requestCount)
                val observed = receipt.copy(sequence = 3, execution = Execution.Observed, executionId = permit.executionId, observed = effect)
                server.enqueue(reply(observed)); assertEquals(observed, (client.observeReceiver(delivery, permit, packet) as CompanionHttpResult.Success).value)
                val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
                val decoded = connectedJson.decodeFromString<ObservedCommand>(posted.body.readUtf8())
                assertEquals(context, decoded.snapshot.context); assertNull(decoded.progress)
                assertFalse(posted.path!!.contains("channel") || posted.path!!.contains("queue"))
            }
            server.enqueue(reply(cap.copy(contexts = listOf(ContextKind.Ordinary))))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            val source = snapshot().copy(context = contexts.first(), capabilities = ReceiverCapabilities(ContextKind.entries, kinds))
            val receipt = CommandReceipt(1, wireId(500), 1, request().issuedAt, request().expiresAt, source.expected(), Action.Pause, Execution.Pending, null, null, null)
            val before = server.requestCount
            assertEquals(CompanionHttpFailure.Unavailable, (client.authorizeReceiver(CommandDelivery(1, receipt, "a".repeat(64)), source) as CompanionHttpResult.Failure).reason)
            assertEquals(before, server.requestCount)
        } finally { server.shutdown() }
    }
}
