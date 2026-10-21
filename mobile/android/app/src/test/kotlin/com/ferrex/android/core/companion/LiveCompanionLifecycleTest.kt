package com.ferrex.android.core.companion

import android.content.Context
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.time.Instant
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28])
class LiveCompanionLifecycleTest {
    private fun id() = WireUuid(UUID.randomUUID().toString())
    @Test fun productionSocketAndControllerRetainDeviceChoiceWithoutJournalsOrGrants() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        val process = CoroutineScope(SupervisorJob() + main)
        val now = AtomicLong(1000)
        val preferences = RuntimeEnvironment.getApplication().getSharedPreferences(UUID.randomUUID().toString(), Context.MODE_PRIVATE)
        val serverId = id(); val account = id(); val phoneDevice = id(); val phoneSession = id()
        fun target(device: WireUuid, session: WireUuid, platform: ReceiverPlatform) = LiveTarget(LiveTargetKey(serverId, account, device),
            ReceiverPresence(id(), session, device, platform.name, platform, 1, Instant.now().plusSeconds(30).toString(), PresenceState.Fresh))
        val own = target(phoneDevice, phoneSession, ReceiverPlatform.AndroidPhone)
        val desktop = target(id(), id(), ReceiverPlatform.Iced)
        // Shared with the Rust protocol check: the server's nested `kind` tags
        // must survive the live `type` envelope through the production socket.
        val fixtures = javaClass.getResource("/companion/live-server-states-v1.json")!!.readText()
            .let { Json.parseToJsonElement(it).jsonArray }
        val contexts = fixtures.map { it.jsonObject.getValue("state").jsonObject.getValue("context") }
        val current = AtomicReference(connectedJson.decodeFromJsonElement<ReceiverSnapshot>(
            buildJsonObject {
                fixtures.first().jsonObject.getValue("state").jsonObject.forEach { (key, value) -> if (key != "generation") put(key, value) }
                put("version", 1)
                put("fence", buildJsonObject { put("incarnation", desktop.receiver.incarnation.value); put("control_epoch", 0); put("local_generation", 1) })
            }).let { s -> LivePlaybackState(1, 1, s.context, s.state, s.position, s.volume, s.audioTracks, s.subtitleTracks,
                s.selectedAudio, s.selectedSubtitle, s.capabilities) })
        val sockets = CopyOnWriteArrayList<WebSocket>()
        val commands = CopyOnWriteArrayList<LiveClientMessage.Control>()
        val loseAcknowledgement = java.util.concurrent.atomic.AtomicBoolean(false)
        val display = AtomicReference<CompanionDisplay?>(null)
        val requests = CopyOnWriteArrayList<LiveClientMessage>()
        fun WebSocket.push(message: LiveServerMessage) {
            val encoded = liveJson.encodeToJsonElement(message)
            val frame = if (message is LiveServerMessage.State) {
                val context = contexts[(message.state.generation - 1).toInt()]
                buildJsonObject {
                    encoded.jsonObject.forEach { (key, value) ->
                        put(key, if (key == "state") buildJsonObject {
                            value.jsonObject.forEach { (field, item) -> put(field, if (field == "context") context else item) }
                        } else value)
                    }
                }
            } else encoded
            assertTrue(send(frame.toString()))
        }
        fun response() = MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) { sockets += webSocket }
            override fun onMessage(webSocket: WebSocket, text: String) {
                val request = liveJson.decodeFromString<LiveClientMessage>(text)
                requests += request
                when (request) {
                    is LiveClientMessage.Hello -> {
                        webSocket.push(LiveServerMessage.Welcome(1, id(), own, Instant.now().toString()))
                        webSocket.push(LiveServerMessage.Directory(listOf(own, desktop)))
                    }
                    is LiveClientMessage.Subscribe -> if (request.target == desktop.key) webSocket.push(LiveServerMessage.State(desktop, current.get()))
                    is LiveClientMessage.Control -> {
                        commands += request
                        if (loseAcknowledgement.get()) return // Simulate a lost acknowledgement.
                        val state = current.updateAndGet { it.copy(sequence = it.sequence + 1, state = when (request.action) {
                            LiveControl.Pause -> RuntimeState.Paused; LiveControl.Play -> RuntimeState.Playing; else -> it.state
                        }) }
                        webSocket.push(LiveServerMessage.State(desktop, state))
                        webSocket.push(LiveServerMessage.Result(request.id, LiveOutcome.Observed, state.sequence))
                    }
                    LiveClientMessage.Ping -> webSocket.push(LiveServerMessage.Pong(Instant.now().toString()))
                    else -> Unit
                }
            }
        })
        val server = MockWebServer()
        val connections = mutableListOf<LiveCompanionConnection>()
        suspend fun awaitCondition(check: () -> Boolean) { withTimeout(5000) { while (!withContext(main) { check() }) delay(10) } }
        try {
            server.enqueue(response()); server.enqueue(response()); server.enqueue(response()); server.start()
            val origin = server.url("/").toString().trimEnd('/')
            val authority = CompanionAuthority(origin, account.value, "login", "publication", id().value, phoneSession.value, phoneDevice.value)
            val binding = CompanionHttpBinding(authority, origin, "fixture-only-token") { true }
            suspend fun start(): Pair<CompanionController, LiveCompanionController> = withContext(main) {
                val controller = CompanionController(object : CompanionOperationTransport {
                    override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("ordinary control entered durable path")
                    override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("ordinary control read a journal")
                }, now::get)
                controller.bindAuthority(authority)
                val projection = LiveCompanionController(controller, preferences, now::get, CompanionDisplayCache { display.get() })
                val connection = LiveCompanionConnection(process, OkHttpClient(), now::get, ReceiverPlatform.AndroidPhone,
                    projection::restore, projection::event, projection::disconnected, { _, _ -> error("unexpected receiver input") })
                connections += connection
                projection.connection = connection; controller.liveRequest = projection::request
                connection.bind(binding)
                controller to projection
            }
            val (controller, projection) = start()
            awaitCondition { controller.state.value.targets.size == 2 }
            withContext(main) { assertTrue(projection.choose(ReceiverKey(desktop.receiver.deviceSessionId.value, desktop.receiver.incarnation.value))) }
            awaitCondition { controller.state.value.observationFresh }
            withContext(main) {
                val selected = requireNotNull(projection.selectedPlayback())
                assertEquals(current.get().context, selected.context)
                assertEquals(desktop.receiver.incarnation.value, selected.receiver.incarnation)
                val fence = controller.readFence()
                display.set(CompanionDisplay("Authorized episode", "QA series"))
                projection.refreshDisplay()
                assertEquals("Authorized episode", controller.state.value.observation?.title)
                assertEquals(fence, controller.readFence())
                assertEquals(selected, projection.selectedPlayback())
                assertTrue(commands.isEmpty())
            }
            val oldFrame = withContext(main) { requireNotNull(CompanionActionFence.capture(controller.state.value)) }
            val pause = withContext(main) { controller.request(CompanionCommand.Pause) }
            assertEquals(CompanionOperationStatus.Observed, withContext(Dispatchers.IO) { pause.get(5, java.util.concurrent.TimeUnit.SECONDS) }.status)
            assertTrue(controller.state.value.operationJournal.isEmpty())
            assertNull(controller.state.value.operation)
            now.addAndGet(11 * 60_000)
            withContext(main) { controller.expire() }
            assertNotNull(controller.state.value.selection)
            val newTitle = current.updateAndGet { it.copy(sequence = it.sequence + 1, generation = 2,
                context = connectedJson.decodeFromJsonElement<PlaybackContext>(contexts[1])) }
            sockets.last().push(LiveServerMessage.State(desktop, newTitle))
            awaitCondition { controller.state.value.observation?.localGeneration == 2L }
            withContext(main) { assertEquals(newTitle.context, projection.selectedPlayback()?.context) }
            // Device-wide Play survives a title change; old-title Seek does not.
            val play = withContext(main) { controller.request(CompanionDisplayedCommand(CompanionCommand.Play, oldFrame)) }
            assertEquals(CompanionOperationStatus.Observed, withContext(Dispatchers.IO) { play.get(5, java.util.concurrent.TimeUnit.SECONDS) }.status)
            val before = commands.size
            val seek = withContext(main) { controller.request(CompanionDisplayedCommand(CompanionCommand.Seek(4000), oldFrame)) }
            assertTrue(seek.isCompletedExceptionally); assertEquals(before, commands.size)
            val personal = current.updateAndGet { it.copy(sequence = it.sequence + 1, generation = 3,
                context = connectedJson.decodeFromJsonElement<PlaybackContext>(contexts[2])) }
            sockets.last().push(LiveServerMessage.State(desktop, personal))
            awaitCondition { controller.state.value.observation?.contextKind == CompanionContextKind.PersonalChannel }
            // Android is also a receiver: it must emit the same nested tags.
            val published = liveJson.encodeToJsonElement<LiveClientMessage>(LiveClientMessage.Publish(personal)).jsonObject
            assertEquals("publish", published.getValue("type").jsonPrimitive.content)
            assertEquals(contexts[2], published.getValue("state").jsonObject.getValue("context"))
            loseAcknowledgement.set(true)
            val uncertain = withContext(main) { controller.request(CompanionCommand.Play) }
            awaitCondition { commands.size == before + 1 }
            sockets.last().close(1001, "fixture disconnect")
            awaitCondition { controller.state.value.liveConnected == false }
            withContext(main) { assertNull(projection.selectedPlayback()) }
            assertEquals(CompanionOperationStatus.Unknown, uncertain.get(5, java.util.concurrent.TimeUnit.SECONDS).status)
            loseAcknowledgement.set(false)
            withContext(main) { assertTrue(projection.refresh()) }
            awaitCondition { controller.state.value.observationFresh }
            assertEquals("Reconnect must not replay the unacknowledged input", before + 1, commands.size)
            val subscriptions = requests.count { it is LiveClientMessage.Subscribe }
            withContext(main) { assertTrue(projection.refresh()) }
            awaitCondition { requests.count { it is LiveClientMessage.Subscribe } > subscriptions }
            assertEquals("A connected device check only refreshes observation", 2, server.requestCount)
            withContext(main) { connections.first().close() }
            val (restored, _) = start()
            awaitCondition { restored.state.value.observationFresh }
            assertEquals(desktop.receiver.incarnation.value, restored.state.value.selection?.target?.key?.incarnation)
            assertEquals("Restoring a selected device must not replay controls", before + 1, commands.size)
            assertEquals(3, server.requestCount)
            repeat(3) { assertEquals("Bearer fixture-only-token", server.takeRequest().getHeader("Authorization")) }
        } finally {
            withContext(main) { connections.forEach { it.close() } }
            process.cancel(); server.close(); main.close()
        }
    }
    @Test fun controllerRecoverySurvivesRealSocketFailureAndLegacyWelcomeWithoutAReceiverLeaseOrForcedProtocol() = runBlocking {
        for (mode in listOf("transport", "legacy")) {
            val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
            val process = CoroutineScope(SupervisorJob() + main)
            val server = MockWebServer()
            val attempts = java.util.concurrent.atomic.AtomicInteger()
            val protocol = java.util.concurrent.atomic.AtomicInteger()
            val hellos = CopyOnWriteArrayList<LiveClientMessage.Hello>()
            val paths = CopyOnWriteArrayList<String>()
            val posts = CopyOnWriteArrayList<SubmitCommand>()
            val account = id(); val phoneDevice = id(); val phoneSession = id()
            val own = LiveTarget(LiveTargetKey(id(), account, phoneDevice), ReceiverPresence(id(), phoneSession,
                phoneDevice, "Controller phone", ReceiverPlatform.AndroidPhone, 1, Instant.now().plusSeconds(60).toString(), PresenceState.Fresh))
            val blocker = PlaybackBlocker(id(), id(), id(), listOf(PlaybackRecoveryAction.ChooseFreshPlayback), 7)
            val capabilities = ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true,
                true, true, 64, 64, 30, 15, 2)
            server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: okhttp3.mockwebserver.RecordedRequest): MockResponse {
                    paths += request.path.orEmpty()
                    return when (request.path) {
                        "/api/v1/companion/connected/capabilities?reliable_transfer_version=2" -> MockResponse().setBody(
                            """{"status":"success","data":${connectedJson.encodeToString(capabilities)}}""")
                        "/api/v1/companion/connected/commands?reliable_transfer_version=2" -> {
                            posts += connectedJson.decodeFromString<SubmitCommand>(request.body.readUtf8())
                            MockResponse().setResponseCode(409).setBody("""{"error":{"code":"receiver_busy","delivery":"rejected","blocker":${connectedJson.encodeToString(blocker)}}}""")
                        }
                        "/api/v1/companion/live" -> {
                            val attempt = attempts.incrementAndGet()
                            if (attempt == 1 && mode == "transport") MockResponse().setResponseCode(503)
                            else MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                                override fun onMessage(webSocket: WebSocket, text: String) {
                                    when (val message = liveJson.decodeFromString<LiveClientMessage>(text)) {
                                        is LiveClientMessage.Hello -> {
                                            hellos += message
                                            if (attempt == 1) webSocket.close(1000, "Legacy fixture requires version one")
                                            else webSocket.send(liveJson.encodeToString<LiveServerMessage>(LiveServerMessage.Welcome(
                                                if (mode == "legacy" && attempt == 2) 1 else 2, id(), own, Instant.now().toString())))
                                        }
                                        LiveClientMessage.Ping -> webSocket.send(liveJson.encodeToString<LiveServerMessage>(LiveServerMessage.Pong(Instant.now().toString())))
                                        else -> Unit
                                    }
                                }
                            })
                        }
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            server.start()
            val origin = server.url("/").toString().trimEnd('/')
            val binding = CompanionHttpBinding(CompanionAuthority(origin, account.value, "login", "pub", id().value,
                phoneSession.value, phoneDevice.value), origin, "fixture", { true })
            val journalRoot = java.nio.file.Files.createTempDirectory("controller-socket-fixture").toFile()
            val client = ConnectedCompanionClient(binding, OkHttpClient(), CompanionCommandJournal(journalRoot), reliablePlaybackRequested = true)
            val connection = LiveCompanionConnection(process, OkHttpClient(), System::currentTimeMillis, ReceiverPlatform.AndroidPhone,
                { null }, {}, {}, { _, _ -> error("Controller fixture owns no native executor") }, preferReliable = true,
                protocol = { client.liveProtocol(it); protocol.set(it) })
            suspend fun await(check: () -> Boolean) { withTimeout(5000) { while (!check()) delay(10) } }
            try {
                assertTrue(client.capabilities() is CompanionHttpResult.Success)
                assertTrue(client.reliableControllerAvailable()); assertFalse(client.reliableAvailable())
                withContext(main) { connection.bind(binding) }
                await { attempts.get() >= 1 }
                val expected = com.ferrex.android.core.companion.wire.snapshot().copy(context = null, state = RuntimeState.Idle, position = null).expected()
                val command = com.ferrex.android.core.companion.wire.request().copy(operationId = id(), expected = expected,
                    action = Action.PlaySelected(StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, id()), StartIntent.Resume), com.ferrex.android.core.companion.wire.Placement.Now))
                val prepared = (client.prepare(command) as CompanionHttpResult.Success).value
                val rejected = client.submit(prepared) as CompanionHttpResult.Failure
                assertEquals(blocker, rejected.blocker); assertEquals(CompanionRecoveryAction.StartSeparately, rejected.playbackProblem(false).recovery)
                assertEquals(command, posts.single())
                await { attempts.get() >= 2 && protocol.get() == if (mode == "legacy") 1 else 2 }
                assertTrue(client.reliableControllerAvailable())
                if (mode == "legacy") assertFalse(client.reliableAvailable())
                withContext(main) { connection.bind(binding, reconnect = true) }
                await { attempts.get() >= 3 && protocol.get() == 2 }
                assertEquals(if (mode == "legacy") listOf(2, 2, 2) else listOf(2, 2), hellos.map { it.version })
                assertEquals(1, hellos.map { it.runId }.distinct().size)
                assertTrue(paths.none { it.contains("/executor") }); assertEquals(1, posts.size)
            } finally { withContext(main) { connection.close() }; process.cancel(); main.close(); server.shutdown(); journalRoot.deleteRecursively() }
        }
    }

    @Test fun nativeProtocolRetainsHttpSelectedV3AcrossFailuresAndOnlyHttpSelectsLegacy() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        val process = CoroutineScope(SupervisorJob() + main)
        class Socket(private val request: Request) : WebSocket {
            val sent = CopyOnWriteArrayList<String>()
            override fun request() = request
            override fun queueSize() = 0L
            override fun send(text: String): Boolean { sent += text; return true }
            override fun send(bytes: okio.ByteString) = false
            override fun close(code: Int, reason: String?) = true
            override fun cancel() = Unit
        }
        val opened = CopyOnWriteArrayList<Pair<Socket, WebSocketListener>>()
        val versions = CopyOnWriteArrayList<Int>()
        val supportedProtocol = java.util.concurrent.atomic.AtomicInteger(3)
        val account = id(); val device = id()
        val binding = CompanionHttpBinding(CompanionAuthority("http://localhost", account.value, "login", "publication",
            id().value, id().value, device.value), "http://localhost", "fixture-only") { true }
        val own = LiveTarget(LiveTargetKey(id(), account, device), ReceiverPresence(id(), id(), device, "Fixture",
            ReceiverPlatform.AndroidPhone, 1, Instant.now().plusSeconds(30).toString(), PresenceState.Fresh))
        val connection = LiveCompanionConnection(process, OkHttpClient(), { 1000 }, ReceiverPlatform.AndroidPhone,
            { null }, {}, {}, { _, _ -> },
            { _, request, listener -> Socket(request).also { opened += it to listener } }, preferReliable = true,
            protocol = { versions += it }, negotiateProtocol = { supportedProtocol.get() })
        suspend fun opened(index: Int): Pair<Socket, WebSocketListener> {
            withTimeout(6000) { while (opened.size <= index) delay(10) }
            return opened[index].also { (socket, listener) -> listener.onOpen(socket,
                Response.Builder().request(socket.request()).protocol(Protocol.HTTP_1_1).code(101).message("upgrade").build()) }
        }
        fun hello(socket: Socket) = socket.sent.map { liveJson.decodeFromString<LiveClientMessage>(it) }.filterIsInstance<LiveClientMessage.Hello>().single().version
        suspend fun welcome(pair: Pair<Socket, WebSocketListener>, version: Int) {
            pair.second.onMessage(pair.first, liveJson.encodeToString<LiveServerMessage>(LiveServerMessage.Welcome(version, id(), own, Instant.now().toString())))
            withTimeout(5000) { while (versions.lastOrNull() != version) delay(10) }
        }
        fun published(socket: Socket) = socket.sent.map { liveJson.decodeFromString<LiveClientMessage>(it) }.filterIsInstance<LiveClientMessage.Publish>().last().state
        try {
            withContext(main) { connection.bind(binding) }
            val first = opened(0); assertEquals(3, hello(first.first))
            first.second.onFailure(first.first, java.io.IOException("temporary connection failure"), null)
            val retry = opened(1); assertEquals(3, hello(retry.first))
            retry.second.onClosed(retry.first, 1000, "Unsupported hello")
            val sameSupport = opened(2); assertEquals(3, hello(sameSupport.first))
            // A separate authenticated binding's HTTP result may select compatibility mode.
            supportedProtocol.set(2)
            withContext(main) { connection.bind(binding, reconnect = true) }
            val legacy = opened(3); assertEquals(2, hello(legacy.first)); welcome(legacy, 2)
            val frame = LivePlaybackState(1, 1, null, RuntimeState.Idle, null, null, emptyList(), emptyList(), null, null,
                ReceiverCapabilities(emptyList(), emptyList()), nativeObservationRevision = 44)
            withContext(main) { connection.publish(frame) }
            assertNull(published(legacy.first).nativeObservationRevision)
            assertFalse(legacy.first.sent.last().contains("native_observation_revision"))
            supportedProtocol.set(3)
            withContext(main) { connection.bind(binding, reconnect = true) }
            val modern = opened(4); assertEquals(3, hello(modern.first)); welcome(modern, 3)
            withContext(main) { connection.publish(frame.copy(nativeObservationRevision = null)) }
            assertFalse(modern.first.sent.any { liveJson.decodeFromString<LiveClientMessage>(it) is LiveClientMessage.Publish })
            withContext(main) { connection.publish(frame) }
            assertEquals(44L, published(modern.first).nativeObservationRevision)
        } finally { withContext(main) { connection.close() }; process.cancel(); main.close() }
    }

    @Test fun delayedRetiredSocketCannotSendHelloOrPublishIntoSameBindingReconnect() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        val process = CoroutineScope(SupervisorJob() + main)
        class Socket(private val request: Request) : WebSocket {
            val sent = CopyOnWriteArrayList<String>()
            override fun request() = request
            override fun queueSize() = 0L
            override fun send(text: String): Boolean { sent += text; return true }
            override fun send(bytes: okio.ByteString) = false
            override fun close(code: Int, reason: String?) = true
            override fun cancel() = Unit // Deliberately deliver callbacks even after cancellation.
        }
        val opened = CopyOnWriteArrayList<Pair<Socket, WebSocketListener>>()
        val messages = CopyOnWriteArrayList<LiveServerMessage>()
        val account = id(); val device = id()
        val binding = CompanionHttpBinding(CompanionAuthority("http://localhost", account.value, "login", "publication",
            id().value, id().value, device.value), "http://localhost", "fixture-only") { true }
        val own = LiveTarget(LiveTargetKey(id(), account, device), ReceiverPresence(id(), id(), device, "Fixture",
            ReceiverPlatform.AndroidPhone, 1, Instant.now().plusSeconds(30).toString(), PresenceState.Fresh))
        val connection = LiveCompanionConnection(process, OkHttpClient(), { 1000 }, ReceiverPlatform.AndroidPhone,
            { null }, { messages += it }, {}, { _, _ -> error("retired execute") },
            { _, request, listener -> Socket(request).also { opened += it to listener } })
        suspend fun waitFor(check: () -> Boolean) { withTimeout(5000) { while (!check()) delay(10) } }
        fun welcome() = liveJson.encodeToString<LiveServerMessage>(LiveServerMessage.Welcome(1, id(), own, Instant.now().toString()))
        try {
            withContext(main) { connection.bind(binding) }
            waitFor { opened.size == 1 }
            withContext(main) { assertTrue(connection.refresh(null)) }
            waitFor { opened.size == 2 }
            val (old, oldListener) = opened[0]; val (current, currentListener) = opened[1]
            fun response(socket: Socket) = Response.Builder().request(socket.request()).protocol(Protocol.HTTP_1_1).code(101).message("upgrade").build()
            currentListener.onOpen(current, response(current))
            oldListener.onOpen(old, response(old))
            oldListener.onMessage(old, welcome())
            currentListener.onMessage(current, welcome())
            waitFor { messages.size == 1 }
            oldListener.onFailure(old, java.io.IOException("retired"), null)
            withContext(main) { assertTrue(connection.refresh(null)) }
            assertTrue(old.sent.isEmpty())
            assertEquals(1, current.sent.count { liveJson.decodeFromString<LiveClientMessage>(it) is LiveClientMessage.Hello })
            assertEquals(2, opened.size)
            assertEquals(1, messages.size)
        } finally { withContext(main) { connection.close() }; process.cancel(); main.close() }
    }

}
