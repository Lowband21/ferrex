package com.ferrex.android.core.companion

import android.content.Context
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.ui.companion.PhoneCompanionActions
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.time.Instant
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/** Phone actions, live subscription and consequential HTTP transport composed together. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28])
class LiveDurablePlaybackTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")

    @Test fun unchangedIdleTargetCanStartAfterTenMinutesAndRenewsItsInternalGrantWithoutReplaying() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        val scope = CoroutineScope(SupervisorJob() + main)
        val now = AtomicLong(1000)
        val base = Instant.parse("2026-10-15T20:00:00Z")
        fun time() = base.plusMillis(now.get())
        val target = LiveTarget(LiveTargetKey(wireId(80), wireId(81), wireId(61)),
            ReceiverPresence(wireId(22), wireId(60), wireId(61), "Desktop", ReceiverPlatform.Iced, 1,
                time().plusSeconds(30).toString(), PresenceState.Fresh))
        val own = LiveTarget(target.key.copy(clientDeviceId = wireId(92)), target.receiver.copy(
            incarnation = wireId(93), clientDeviceId = wireId(92), deviceSessionId = wireId(91), platform = ReceiverPlatform.AndroidPhone))
        val actual = snapshot().copy(context = null, state = RuntimeState.Idle, position = null,
            capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
        val liveState = LivePlaybackState(50, actual.fence.localGeneration, null, RuntimeState.Idle, null, actual.volume,
            emptyList(), emptyList(), null, null, ReceiverCapabilities(emptyList(), emptyList()))
        val socket = AtomicReference<WebSocket?>()
        val submitted = CopyOnWriteArrayList<SubmitCommand>()
        val grants = AtomicInteger()
        fun WebSocket.push(message: LiveServerMessage) { check(send(liveJson.encodeToString(message))) }
        val server = MockWebServer()
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                "/api/v1/companion/live" -> MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                    override fun onOpen(webSocket: WebSocket, response: Response) { socket.set(webSocket) }
                    override fun onMessage(webSocket: WebSocket, text: String) {
                        when (val message = liveJson.decodeFromString<LiveClientMessage>(text)) {
                            is LiveClientMessage.Hello -> {
                                webSocket.push(LiveServerMessage.Welcome(1, wireId(94), own, time().toString()))
                                webSocket.push(LiveServerMessage.Directory(listOf(own, target)))
                            }
                            is LiveClientMessage.Subscribe -> if (message.target == target.key) webSocket.push(LiveServerMessage.State(target, liveState))
                            LiveClientMessage.Ping -> webSocket.push(LiveServerMessage.Pong(time().toString()))
                            else -> Unit
                        }
                    }
                })
                "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false,
                    10, 30, 300, 16, 64, 30, 256, time().toString()))
                "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary),
                    listOf(ActionKind.PlaySelected), true, true, false, false, 64, 64, 30, 15))
                "/api/v1/companion/grants" -> {
                    grants.incrementAndGet()
                    reply(SelectionGrant(wireId(70), 1, target.receiver, emptyList(), time().plusSeconds(300).toString(), SelectionState.Active))
                }
                "/api/v1/companion/connected/grants" -> reply(ConnectedGrant(wireId(71), 1, wireId(70), target.receiver.incarnation,
                    time().plusSeconds(300).toString(), listOf(ActionKind.PlaySelected)))
                "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(actual)
                "/api/v1/companion/connected/commands" -> {
                    val command = connectedJson.decodeFromString<SubmitCommand>(request.body.readUtf8()); submitted += command
                    reply(CommandReceipt(1, command.operationId, 1, command.issuedAt, command.expiresAt, command.expected,
                        command.action, Execution.Pending, null, null, null))
                }
                else -> MockResponse().setResponseCode(404)
            }
        }
        server.start()
        val origin = server.url("/").toString().trimEnd('/')
        val authority = CompanionAuthority(origin, own.key.accountId.value, "login", "publication", wireId(90).value,
            own.receiver.deviceSessionId.value, own.key.clientDeviceId.value)
        val binding = CompanionHttpBinding(authority, origin, "fixture-only-token") { true }
        val preferences = RuntimeEnvironment.getApplication().getSharedPreferences(UUID.randomUUID().toString(), Context.MODE_PRIVATE)
        val gateway = CompanionGateway(scope, now::get)
        val projection = LiveCompanionController(gateway.controller, preferences, now::get, CompanionDisplayCache { null })
        val connection = LiveCompanionConnection(scope, OkHttpClient(), now::get, ReceiverPlatform.AndroidPhone,
            projection::restore, projection::event, projection::disconnected, { _, _ -> error("No receiver commands") })
        suspend fun eventually(check: () -> Boolean) { withTimeout(5000) { while (!withContext(main) { check() }) delay(10) } }
        try {
            withContext(main) {
                gateway.bind(ConnectedCompanionClient(binding, OkHttpClient(), CompanionCommandJournal(temporary.newFolder())))
                gateway.live = projection; projection.connection = connection; projection.changed = gateway::durableChanged
                connection.bind(binding)
            }
            eventually { gateway.controller.state.value.targets.size == 2 }
            withContext(main) { assertTrue(gateway.chooseDestination(ReceiverKey(target.receiver.deviceSessionId.value, target.receiver.incarnation.value))) }
            eventually { CompanionCapability.PlayNow in gateway.controller.state.value.observation?.capabilities.orEmpty() }
            val choiceSequence = gateway.controller.state.value.selectionSequence
            val actions = PhoneCompanionActions(gateway, now::get)
            val movie = CompanionStartTarget.Movie(wireId(101).value, CompanionStartIntent.Resume)
            val originalFrame = withContext(main) { CompanionActionFence.capture(gateway.controller.state.value)!! }
            assertTrue(withContext(main) { actions.canStageDisplayedPlay(movie, originalFrame) })
            now.addAndGet(11 * 60_000)
            socket.get()!!.push(LiveServerMessage.Pong(time().toString()))
            withContext(main) {
                gateway.tick()
                assertEquals(choiceSequence, gateway.controller.state.value.selectionSequence)
                assertTrue("Live idle selection must not inherit a polling sample deadline", actions.stageDisplayedPlay(movie, originalFrame))
            }
            val result = withContext(main) { actions.choosePlacement(Placement.Now)!! }
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
            assertEquals(2, grants.get())
            assertEquals(1, submitted.size)
            assertEquals(actual.expected(), submitted.single().expected)
            assertEquals(50L, gateway.controller.state.value.observation!!.sequence)
            withContext(main) { connection.close(); gateway.tick() }
            assertFalse(withContext(main) { actions.stageDisplayedPlay(movie, originalFrame) })
            assertEquals(1, submitted.size)
        } finally {
            withContext(main) { connection.close(); gateway.close() }
            scope.coroutineContext[Job]?.cancelAndJoin(); server.shutdown(); main.close()
        }
    }
}
