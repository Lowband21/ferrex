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

    @Test fun unchangedIdleTargetCanStartAfterTenMinutesAndRenewsItsInternalGrantWithoutReplaying() = idleController(false)
    @Test fun legacyWelcomeStillExposesHttpV2BlockerAndExplicitSeparateConsentWithoutALocalExecutor() = idleController(true)
    @Test fun initialDurableReadFailureRecoversWhileLiveIdleContextStaysUnchanged() = idleController(false, Startup.ReadFailure)
    @Test fun capabilityOnlyReadinessRefreshesDurableFactsBeforeExplicitPlay() = idleController(false, Startup.CapabilityPromotion)
    @Test fun explicitRefreshReconcilesDurableReadWithoutChangingLiveContext() = idleController(false, Startup.ReadFailureRefresh)
    private enum class Startup { Ready, ReadFailure, ReadFailureRefresh, CapabilityPromotion }
    private fun idleController(reliableRecovery: Boolean, startup: Startup = Startup.Ready) = runBlocking {
        val failRead = startup in setOf(Startup.ReadFailure, Startup.ReadFailureRefresh)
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
        val actualSample = AtomicReference(if (startup == Startup.CapabilityPromotion)
            actual.copy(capabilities = actual.capabilities.copy(actions = emptyList())) else actual)
        val liveState = LivePlaybackState(50, actual.fence.localGeneration, null, RuntimeState.Idle, null, actual.volume,
            emptyList(), emptyList(), null, null, if (failRead) actual.capabilities else ReceiverCapabilities(emptyList(), emptyList()))
        val socket = AtomicReference<WebSocket?>()
        val submitted = CopyOnWriteArrayList<SubmitCommand>()
        val separate = CopyOnWriteArrayList<SubmitSeparatePlayback>()
        val paths = CopyOnWriteArrayList<String>()
        val blocker = PlaybackBlocker(wireId(112), target.key.clientDeviceId, wireId(114), listOf(PlaybackRecoveryAction.ChooseFreshPlayback), 7)
        val grants = AtomicInteger()
        val stateUnavailable = java.util.concurrent.atomic.AtomicBoolean(failRead)
        val firstPresence = java.util.concurrent.CountDownLatch(1)
        val releaseFirstPresence = java.util.concurrent.CountDownLatch(if (failRead) 1 else 0)
        val durableNotifications = AtomicInteger()
        val stateFailures = AtomicInteger()
        fun WebSocket.push(message: LiveServerMessage) { check(send(liveJson.encodeToString(message))) }
        val server = MockWebServer()
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                paths += request.path.orEmpty()
                return when (request.path) {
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
                "/api/v1/companion/capabilities" -> {
                    if (failRead && firstPresence.count > 0) {
                        firstPresence.countDown()
                        check(releaseFirstPresence.await(5, TimeUnit.SECONDS))
                    }
                    // Real preparation consumes time after the command identity is issued.
                    now.addAndGet(80)
                    reply(PresenceCapabilities(1, true, true, emptyList(), false, false,
                        10, 30, 300, 16, 64, 30, 256, time().toString()))
                }
                "/api/v1/companion/connected/capabilities?reliable_transfer_version=2" -> reply(ConnectedServiceCapabilities(1,
                    listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15, 2))
                "/api/v1/companion/connected/grants/${wireId(71).value}/session" -> reply<PlaybackSession?>(null)
                "/api/v1/companion/connected/grants/${wireId(71).value}/queue" -> reply(QueueSnapshot(1, 1, emptyList(), emptyList(), null, false))
                "/api/v1/companion/connected/commands?reliable_transfer_version=2" -> {
                    submitted += connectedJson.decodeFromString<SubmitCommand>(request.body.readUtf8())
                    MockResponse().setResponseCode(409).setBody("""{"error":{"code":"receiver_busy","delivery":"rejected","blocker":${connectedJson.encodeToString(blocker)}}}""")
                }
                "/api/v1/companion/connected/separate-starts" -> {
                    val body = connectedJson.decodeFromString<SubmitSeparatePlayback>(request.body.readUtf8()); separate += body
                    reply(CommandReceipt(1, body.command.operationId, 1, body.command.issuedAt, body.command.expiresAt, body.command.expected,
                        body.command.action, Execution.Pending, null, null, null))
                }
                "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary),
                    listOf(ActionKind.PlaySelected), true, true, false, false, 64, 64, 30, 15))
                "/api/v1/companion/grants" -> {
                    grants.incrementAndGet()
                    reply(SelectionGrant(wireId(70), 1, target.receiver, emptyList(), time().plusSeconds(300).toString(), SelectionState.Active))
                }
                "/api/v1/companion/connected/grants" -> reply(ConnectedGrant(wireId(71), 1, wireId(70), target.receiver.incarnation,
                    time().plusSeconds(300).toString(), listOf(ActionKind.PlaySelected)))
                "/api/v1/companion/connected/grants/${wireId(71).value}/state" ->
                    if (stateUnavailable.get()) {
                        stateFailures.incrementAndGet()
                        MockResponse().setResponseCode(503)
                    } else reply(actualSample.get())
                "/api/v1/companion/connected/commands" -> {
                    val command = connectedJson.decodeFromString<SubmitCommand>(request.body.readUtf8()); submitted += command
                    reply(CommandReceipt(1, command.operationId, 1, command.issuedAt, command.expiresAt, command.expected,
                        command.action, Execution.Pending, null, null, null))
                }
                else -> MockResponse().setResponseCode(404)
                }
            }
        }
        server.start()
        val origin = server.url("/").toString().trimEnd('/')
        val authority = CompanionAuthority(origin, own.key.accountId.value, "login", "publication", wireId(90).value,
            own.receiver.deviceSessionId.value, own.key.clientDeviceId.value)
        val binding = CompanionHttpBinding(authority, origin, "fixture-only-token") { true }
        val preferences = RuntimeEnvironment.getApplication().getSharedPreferences(UUID.randomUUID().toString(), Context.MODE_PRIVATE)
        val client = ConnectedCompanionClient(binding, OkHttpClient(), CompanionCommandJournal(temporary.newFolder()), reliablePlaybackRequested = reliableRecovery)
        val gateway = CompanionGateway(scope, now::get, queueFactory = if (reliableRecovery) ({ ConnectedQueuePort(it) }) else null)
        val projection = LiveCompanionController(gateway.controller, preferences, now::get, CompanionDisplayCache { null })
        val connection = LiveCompanionConnection(scope, OkHttpClient(), now::get, ReceiverPlatform.AndroidPhone,
            projection::restore, projection::event, projection::disconnected, { _, _ -> error("No receiver commands") },
            preferReliable = reliableRecovery, protocol = client::liveProtocol)
        suspend fun eventually(check: () -> Boolean) {
            try { withTimeout(5000) { while (!withContext(main) { check() }) delay(10) } }
            catch (failure: TimeoutCancellationException) {
                throw AssertionError("startup=$startup live=${gateway.controller.state.value} reads=${gateway.state.value} paths=$paths", failure)
            }
        }
        try {
            withContext(main) {
                gateway.bind(client)
                gateway.live = projection; projection.connection = connection
                projection.changed = { durableNotifications.incrementAndGet(); gateway.durableChanged() }
                connection.bind(binding)
            }
            eventually { gateway.controller.state.value.targets.size == 2 }
            withContext(main) { assertTrue(gateway.chooseDestination(ReceiverKey(target.receiver.deviceSessionId.value, target.receiver.incarnation.value))) }
            if (failRead) {
                // Choose and the first live state must both enqueue before the first HTTP read
                // finishes. Both initial reads then fail before connectivity is restored.
                eventually { firstPresence.count == 0L && durableNotifications.get() >= 2 &&
                    gateway.controller.state.value.observation != null }
                releaseFirstPresence.countDown()
                eventually { stateFailures.get() >= 2 }
            }
            eventually { gateway.controller.state.value.observation != null &&
                paths.any { it.endsWith("/state") } && (startup != Startup.Ready ||
                    CompanionCapability.PlayNow in gateway.controller.state.value.observation?.capabilities.orEmpty()) }
            val choiceSequence = gateway.controller.state.value.selectionSequence
            val actions = PhoneCompanionActions(gateway, now::get)
            val movie = CompanionStartTarget.Movie(wireId(101).value, CompanionStartIntent.Resume)
            if (startup != Startup.Ready) {
                withContext(main) {
                    val before = CompanionActionFence.capture(gateway.controller.state.value)!!
                    assertFalse(actions.stageDisplayedPlay(movie, before))
                    assertNull(actions.playChoice.value)
                    assertTrue(submitted.isEmpty())
                    if (failRead) assertEquals("receiver_read_failed", gateway.displayedPlayAvailability(movie, before).problem?.reasonCode)
                    if (failRead) {
                        stateUnavailable.set(false)
                        now.addAndGet(2_000)
                        if (startup == Startup.ReadFailureRefresh) assertTrue(gateway.refresh())
                        else assertTrue(gateway.startUpdates(1_000))
                    } else {
                        actualSample.set(actual.copy(sequence = actual.sequence + 1))
                        socket.get()!!.push(LiveServerMessage.State(target,
                            liveState.copy(sequence = 51, capabilities = actual.capabilities)))
                    }
                }
                eventually {
                    CompanionActionFence.capture(gateway.controller.state.value)?.let {
                        actions.canStageDisplayedPlay(movie, it)
                    } == true
                }
                val result = withContext(main) {
                    gateway.stopUpdates()
                    assertEquals(choiceSequence, gateway.controller.state.value.selectionSequence)
                    assertTrue(submitted.isEmpty()) // Read reconciliation must never start playback.
                    val frame = CompanionActionFence.capture(gateway.controller.state.value)!!
                    assertTrue(actions.stageDisplayedPlay(movie, frame))
                    assertTrue(actions.playChoice.value!!.nowAvailable)
                    actions.choosePlacement(Placement.Now)!!
                }
                assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
                assertEquals(1, submitted.size)
                assertEquals(actualSample.get().expected(), submitted.single().expected)
                return@runBlocking
            }
            val originalFrame = withContext(main) { CompanionActionFence.capture(gateway.controller.state.value)!! }
            if (reliableRecovery) {
                assertTrue(client.reliableControllerAvailable()); assertFalse(client.reliableAvailable())
                val request = withContext(main) { assertTrue(actions.stageDisplayedPlay(movie, originalFrame)); actions.choosePlacement(Placement.Now)!! }
                assertEquals(CompanionOperationStatus.Rejected, withContext(Dispatchers.IO) { request.get(5, TimeUnit.SECONDS) }.status)
                val rejected = gateway.controller.state.value.operation!!
                assertEquals(blocker, rejected.failure!!.blocker)
                assertEquals(CompanionRecoveryAction.StartSeparately, rejected.failure.recovery)
                withContext(main) {
                    assertTrue(actions.stageBlockedSeparateStart(rejected))
                    assertTrue(separate.isEmpty())
                    assertTrue(actions.confirmSeparateStart(actions.separateStartChoice.value!!))
                }
                eventually { gateway.controller.state.value.operation?.status == CompanionOperationStatus.Accepted }
                val fresh = separate.single()
                assertEquals(submitted.single().action, fresh.command.action)
                assertNotEquals(submitted.single().operationId, fresh.command.operationId)
                assertEquals(blocker.operationId, fresh.blockerOperationId); assertEquals(7L, fresh.expectedBlockerSequence)
                assertTrue(fresh.acknowledgePreviousOutputMayContinue)
                assertFalse(client.reliableAvailable()); assertTrue(paths.none { it.contains("/executor") || it.contains(blocker.operationId!!.value) })
                assertEquals(rejected, gateway.controller.state.value.operationJournal.single { it.operation.id == rejected.operation.id })
                return@runBlocking
            }
            assertTrue(withContext(main) { actions.canStageDisplayedPlay(movie, originalFrame) })
            now.addAndGet(11 * 60_000)
            socket.get()!!.push(LiveServerMessage.Pong(time().toString()))
            withContext(main) {
                gateway.tick()
                assertEquals(choiceSequence, gateway.controller.state.value.selectionSequence)
                assertTrue("Live idle selection must not inherit a polling sample deadline", actions.stageDisplayedPlay(movie, originalFrame))
            }
            stateUnavailable.set(true)
            val rejected = withContext(main) { actions.choosePlacement(Placement.Now)!! }
            assertEquals(CompanionOperationStatus.Rejected, withContext(Dispatchers.IO) { rejected.get(5, TimeUnit.SECONDS) }.status)
            assertTrue(submitted.isEmpty())
            stateUnavailable.set(false)
            // A known failed read is not treated as healthy cached admission. Explicit
            // Refresh reconciles facts without replaying the rejected Play.
            assertTrue(withContext(main) { gateway.refresh() })
            eventually { actions.canStageDisplayedPlay(movie, originalFrame) }
            assertTrue(submitted.isEmpty())
            assertTrue(withContext(main) { actions.stageDisplayedPlay(movie, originalFrame) })
            val result = withContext(main) { actions.choosePlacement(Placement.Now)!! }
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
            assertEquals(2, grants.get())
            assertEquals(1, submitted.size)
            assertEquals(actual.expected(), submitted.single().expected)
            assertEquals(30_000L, java.time.Duration.between(Instant.parse(submitted.single().issuedAt),
                Instant.parse(submitted.single().expiresAt)).toMillis())
            assertEquals(50L, gateway.controller.state.value.observation!!.sequence)
            withContext(main) { connection.close(); gateway.tick() }
            assertFalse(withContext(main) { actions.stageDisplayedPlay(movie, originalFrame) })
            assertEquals(1, submitted.size)
        } finally {
            releaseFirstPresence.countDown()
            withContext(main) { connection.close(); gateway.close() }
            scope.coroutineContext[Job]?.cancelAndJoin(); server.shutdown(); main.close()
        }
    }

    @Test fun liveTransferPreparesAnUnselectedIdleDesktopAfterElevenMinutesWithoutExtendingOldChoices() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        val scope = CoroutineScope(SupervisorJob() + main)
        val now = AtomicLong(1000)
        val base = Instant.parse("2026-10-15T20:00:00Z")
        fun time() = base.plusMillis(now.get())
        val source = LiveTarget(LiveTargetKey(wireId(80), wireId(81), wireId(61)),
            ReceiverPresence(wireId(22), wireId(60), wireId(61), "Shield", ReceiverPlatform.AndroidTv, 1,
                time().plusSeconds(30).toString(), PresenceState.Fresh))
        val desktop = LiveTarget(source.key.copy(clientDeviceId = wireId(63)), source.receiver.copy(
            incarnation = wireId(23), deviceSessionId = wireId(62), clientDeviceId = wireId(63),
            deviceName = "Desktop", platform = ReceiverPlatform.Iced))
        val own = LiveTarget(source.key.copy(clientDeviceId = wireId(92)), source.receiver.copy(
            incarnation = wireId(93), clientDeviceId = wireId(92), deviceSessionId = wireId(91), platform = ReceiverPlatform.AndroidPhone))
        val actionsAllowed = listOf(ActionKind.Transfer)
        val sourceActual = AtomicReference(snapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), actionsAllowed)))
        val desktopActual = snapshot().copy(fence = ReceiverFence(desktop.receiver.incarnation, 3, 4),
            context = null, state = RuntimeState.Idle, position = null,
            capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), actionsAllowed))
        fun liveSource(sequence: Long): LivePlaybackState = sourceActual.get().let { native ->
            LivePlaybackState(sequence, native.fence.localGeneration, native.context, native.state, native.position, native.volume,
                native.audioTracks, native.subtitleTracks, native.selectedAudio, native.selectedSubtitle,
                ReceiverCapabilities(listOf(ContextKind.Ordinary), emptyList()))
        }
        val socket = AtomicReference<WebSocket?>()
        val submitted = CopyOnWriteArrayList<SubmitTransfer>()
        val latestReceipt = AtomicReference<TransferReceipt?>()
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
                                webSocket.push(LiveServerMessage.Directory(listOf(own, source, desktop)))
                            }
                            is LiveClientMessage.Subscribe -> if (message.target == source.key) webSocket.push(LiveServerMessage.State(source, liveSource(50)))
                            LiveClientMessage.Ping -> webSocket.push(LiveServerMessage.Pong(time().toString()))
                            else -> Unit
                        }
                    }
                })
                "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false,
                    10, 30, 300, 16, 64, 30, 256, time().toString()))
                "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary),
                    actionsAllowed, true, true, true, true, 64, 64, 30, 15))
                "/api/v1/companion/grants" -> {
                    val input = connectedJson.decodeFromString<SelectTarget>(request.body.readUtf8())
                    val target = if (input.expectedIncarnation == desktop.receiver.incarnation) desktop else source
                    reply(SelectionGrant(if (target == desktop) wireId(72) else wireId(70), 1, target.receiver,
                        emptyList(), time().plusSeconds(300).toString(), SelectionState.Active))
                }
                "/api/v1/companion/connected/grants" -> {
                    val input = connectedJson.decodeFromString<ConnectSelection>(request.body.readUtf8())
                    val target = if (input.selectionGrantId == wireId(72)) desktop else source
                    reply(ConnectedGrant(if (target == desktop) wireId(73) else wireId(71), 1, input.selectionGrantId,
                        target.receiver.incarnation, time().plusSeconds(300).toString(), actionsAllowed))
                }
                "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(sourceActual.get())
                "/api/v1/companion/connected/grants/${wireId(73).value}/state" -> reply(desktopActual)
                "/api/v1/companion/connected/grants/${wireId(71).value}/queue" -> reply(QueueSnapshot(1, 2, emptyList(), emptyList(), null, false))
                "/api/v1/companion/connected/grants/${wireId(73).value}/queue" -> reply(QueueSnapshot(1, 1, emptyList(), emptyList(), null, false))
                "/api/v1/companion/connected/transfers" -> {
                    val transfer = connectedJson.decodeFromString<SubmitTransfer>(request.body.readUtf8()); submitted += transfer
                    val receipt = TransferReceipt(1, transfer.operationId, wireId(31), 1, transfer.issuedAt, transfer.expiresAt,
                        source.receiver.incarnation, desktop.receiver.incarnation, 2, 1, TransferState.Accepted,
                        false, false, null, null, null, null, null, null)
                    latestReceipt.set(receipt); reply(receipt)
                }
                else -> if (request.path?.startsWith("/api/v1/companion/connected/transfers/") == true && latestReceipt.get() != null)
                    reply(latestReceipt.get()!!) else MockResponse().setResponseCode(404)
            }
        }
        server.start()
        val origin = server.url("/").toString().trimEnd('/')
        val authority = CompanionAuthority(origin, own.key.accountId.value, "login", "publication", wireId(90).value,
            own.receiver.deviceSessionId.value, own.key.clientDeviceId.value)
        val binding = CompanionHttpBinding(authority, origin, "fixture-only-token") { true }
        val preferences = RuntimeEnvironment.getApplication().getSharedPreferences(UUID.randomUUID().toString(), Context.MODE_PRIVATE)
        lateinit var gateway: CompanionGateway
        gateway = CompanionGateway(scope, now::get, queueFactory = { ConnectedQueuePort(it) }, transferFactory = {
            ConnectedTransferTransport(scope, it, gateway::captureTransfer, gateway::publishTransferCompletion, gateway::isTransferFollowCurrent)
        })
        val projection = LiveCompanionController(gateway.controller, preferences, now::get, CompanionDisplayCache { null })
        val connection = LiveCompanionConnection(scope, OkHttpClient(), now::get, ReceiverPlatform.AndroidPhone,
            projection::restore, projection::event, projection::disconnected, { _, _ -> error("No receiver commands") })
        suspend fun eventually(check: () -> Boolean) { withTimeout(5000) { while (!withContext(main) { check() }) delay(10) } }
        val sourceKey = ReceiverKey(source.receiver.deviceSessionId.value, source.receiver.incarnation.value)
        val desktopKey = ReceiverKey(desktop.receiver.deviceSessionId.value, desktop.receiver.incarnation.value)
        try {
            withContext(main) {
                gateway.bind(ConnectedCompanionClient(binding, OkHttpClient(), CompanionCommandJournal(temporary.newFolder())))
                gateway.live = projection; projection.connection = connection; projection.changed = gateway::durableChanged
                connection.bind(binding)
            }
            eventually { gateway.controller.state.value.targets.size == 3 }
            withContext(main) { assertTrue(gateway.chooseDestination(sourceKey)) }
            eventually { CompanionCapability.Transfer in gateway.controller.state.value.observation?.capabilities.orEmpty() }
            val actions = PhoneCompanionActions(gateway, now::get)
            assertTrue("Pair reads must admit an unselected live target", withContext(main) { actions.stageTransfer(sourceKey, desktopKey) })
            val original = actions.transferChoice.value!!
            val choiceSequence = gateway.controller.state.value.selectionSequence
            now.addAndGet(11 * 60_000)
            socket.get()!!.push(LiveServerMessage.Pong(time().toString()))
            withContext(main) {
                assertNull("An already displayed choice must still expire", actions.confirmTransfer(original, false))
                assertTrue(actions.stageTransfer(sourceKey, desktopKey))
            }
            val refreshed = actions.transferChoice.value!!
            assertEquals(original.to.observation.sequence, refreshed.to.observation.sequence)
            assertEquals(original.to.observation.observedAtMillis, refreshed.to.observation.observedAtMillis)
            assertTrue(refreshed.to.observation.freshUntilMillis > now.get())
            assertEquals(sourceKey, gateway.controller.state.value.destination?.key)
            assertEquals(choiceSequence, gateway.controller.state.value.selectionSequence)

            // A changed source read cannot silently retarget the original pair.
            sourceActual.set(sourceActual.get().let { previous -> previous.copy(sequence = previous.sequence + 1,
                fence = previous.fence.copy(localGeneration = previous.fence.localGeneration + 1),
                context = ordinary().copy(binding = ordinary().binding.copy(viewingId = wireId(111)))) })
            withContext(main) { assertNotNull(gateway.acquirePairEndpoint(sourceKey)) }
            val rejected = withContext(main) { actions.confirmTransfer(refreshed, false)!! }
            assertEquals(CompanionOperationStatus.Rejected, withContext(Dispatchers.IO) { rejected.get(5, TimeUnit.SECONDS) }.status)
            assertTrue(submitted.isEmpty())
            socket.get()!!.push(LiveServerMessage.State(source, liveSource(51)))
            eventually { gateway.controller.state.value.observation?.localGeneration == sourceActual.get().fence.localGeneration }
            withContext(main) { assertTrue(actions.stageTransfer(sourceKey, desktopKey)) }
            val result = withContext(main) { actions.confirmTransfer(false)!! }
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
            assertEquals(1, submitted.size)
            assertEquals(sourceActual.get().expected(), submitted.single().source.expected)
            assertEquals(desktopActual.expected(), submitted.single().destination.expected)
            assertEquals(sourceKey, gateway.controller.state.value.destination?.key)
            withContext(main) { connection.close(); gateway.tick() }
            assertFalse(withContext(main) { actions.stageTransfer(sourceKey, desktopKey) })
            assertEquals(1, submitted.size)
        } finally {
            withContext(main) { connection.close(); gateway.close() }
            scope.coroutineContext[Job]?.cancelAndJoin(); server.shutdown(); main.close()
        }
    }

}
