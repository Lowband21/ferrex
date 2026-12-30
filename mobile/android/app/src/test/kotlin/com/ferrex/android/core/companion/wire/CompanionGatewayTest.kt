package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.noDelayServer
import com.ferrex.android.ui.companion.PhoneTransferResult
import java.time.Instant
import java.time.Duration
import java.util.UUID
import kotlinx.serialization.json.*
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class CompanionGatewayTest {
    @get:Rule val temporary = TemporaryFolder()
    private fun startServer() = noDelayServer().apply { start() }
    private val base = Instant.parse("2026-10-14T02:00:00Z")
    private fun presence(time: String) = PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, time)
    private fun service() = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Pause, ActionKind.Seek), true, true, false, false, 64, 64, 30, 15)
    private fun target() = ReceiverPresence(wireId(22), wireId(60), wireId(61), "Living room", ReceiverPlatform.AndroidTv, 1, base.plusSeconds(300).toString(), PresenceState.Fresh)
    private fun selected() = SelectionGrant(wireId(70), 1, target(), emptyList(), base.plusSeconds(300).toString(), SelectionState.Active)
    private fun connected() = ConnectedGrant(wireId(71), 1, wireId(70), wireId(22), base.plusSeconds(300).toString(), listOf(ActionKind.Pause, ActionKind.Seek))
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun authority(server: MockWebServer, session: Int) = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub-$session",
        wireId(session).value, wireId(91).value, wireId(92).value)
    private suspend fun eventually(predicate: () -> Boolean) = withTimeout(5000) { while (!predicate()) delay(10) }

    @Test fun stampedPairRetainsOriginalProjectionAcrossFreshnessOnlyCanonicalUpdates() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val canonicalSequence = AtomicLong(10)
        val monotonic = AtomicLong(1000)
        val playbackReads = CopyOnWriteArrayList<ReceiverSnapshot>()
        try {
            val queue = QueueSnapshot(1, 2, emptyList(), emptyList(), null, false)
            val context = ordinary().copy(binding = ordinary().binding.copy(deviceId = target().clientDeviceId))
            val logical = PlaybackSession(wireId(99), 1, target().clientDeviceId, target().incarnation, context, queue.revision)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.requestUrl!!.encodedPath) {
                    "/api/v1/companion/capabilities" -> reply(presence(base.toString()))
                    "/api/v1/companion/connected/capabilities" -> reply(service().copy(queue = true, transfer = true,
                        reliableTransferVersion = 2, nativeObservationVersion = 1, playbackSessionVersion = 1))
                    "/api/v1/companion/targets" -> reply(listOf(target()))
                    "/api/v1/companion/grants" -> reply(selected())
                    "/api/v1/companion/connected/grants" -> reply(connected())
                    "/api/v1/companion/connected/grants/${wireId(71).value}/playback" -> {
                        val observed = snapshot().copy(sequence = canonicalSequence.incrementAndGet(), context = context, nativeObservationRevision = 42)
                        playbackReads += observed
                        reply(SessionPlaybackProjection(1, logical, PlaybackOutputBinding(target().clientDeviceId,
                            target().incarnation, null, observed.fence, logical.ownershipRevision), observed, null, null,
                            PlaybackClockSample(wireId(98), 100, 200)))
                    }
                    "/api/v1/companion/connected/grants/${wireId(71).value}/queue" -> reply(queue)
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(temporary.newFolder()), reliablePlaybackRequested = true,
                nativeObservationRequested = true, playbackSessionRequested = true, monotonicMicros = { monotonic.getAndAdd(10) })
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
            try {
                gateway.bind(client); assertTrue(gateway.refresh())
                val pair = gateway.acquirePairEndpoint(ReceiverKey(target().deviceSessionId.value, target().incarnation.value))!!
                assertEquals(2, playbackReads.size)
                assertNotEquals(playbackReads.first().sequence, playbackReads.last().sequence)
                assertEquals(playbackReads.first(), pair.snapshot)
                assertEquals(playbackReads.first().expected(), pair.queue!!.expected)
                assertEquals(playbackReads.first().sequence, pair.observation.sequence)
                assertEquals(logical, pair.session)
                assertEquals(playbackReads.first(), pair.observation.sessionPlayback!!.projection.observation)
                assertNull(gateway.controller.state.value.destination)
                assertTrue(gateway.controller.state.value.operationJournal.isEmpty())
            } finally { gateway.close() }
        } finally { scope.cancel(); server.shutdown() }
    }

    @Test fun displayedChannelPlayEligibilityIsPureAndUsesActualCapabilitiesAndSupportedIdleOrChannelSourceBeforeStaging() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val actual = java.util.concurrent.atomic.AtomicReference(snapshot().copy(context = null, state = RuntimeState.Idle, position = null,
            capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected))))
        val advertised = java.util.concurrent.atomic.AtomicReference(service().copy(contexts = ContextKind.entries, actions = listOf(ActionKind.PlaySelected)))
        val now = AtomicLong(1000)
        try {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(presence(base.toString()))
                    "/api/v1/companion/connected/capabilities" -> reply(advertised.get())
                    "/api/v1/companion/targets" -> reply(listOf(target()))
                    "/api/v1/companion/grants" -> reply(selected())
                    "/api/v1/companion/connected/grants" -> reply(connected().copy(actions = listOf(ActionKind.PlaySelected)))
                    "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(actual.get())
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val root = temporary.newFolder()
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
            val gateway = CompanionGateway(scope, now::get); gateway.bind(client)
            assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(ReceiverKey(wireId(60).value, wireId(22).value)))
            eventually { gateway.controller.state.value.observation?.sequence == 5L }
            val actions = com.ferrex.android.ui.companion.PhoneCompanionActions(gateway, now::get)
            val finite = CompanionStartTarget.FiniteChannel(wireId(101).value)
            val personal = CompanionStartTarget.PersonalChannel(wireId(102).value)
            val displayed = CompanionActionFence.capture(gateway.controller.state.value)!!
            val before = server.requestCount; val unchanged = gateway.controller.state.value
            assertFalse(actions.canStageDisplayedPlay(finite, displayed)); assertFalse(actions.canStageDisplayedPlay(personal, displayed))
            assertEquals(before, server.requestCount); assertEquals(unchanged, gateway.controller.state.value); assertNull(actions.playChoice.value)
            assertFalse(actions.stageDisplayedPlay(finite, displayed)); assertEquals(before, server.requestCount)
            actual.set(actual.get().copy(sequence = 6, capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected))))
            assertTrue(gateway.refresh())
            val currentFrame = CompanionActionFence.capture(gateway.controller.state.value)!!
            val readyCount = server.requestCount; val readyState = gateway.controller.state.value
            assertTrue(actions.canStageDisplayedPlay(finite, currentFrame)); assertTrue(actions.canStageDisplayedPlay(personal, currentFrame))
            assertEquals(readyCount, server.requestCount); assertEquals(readyState, gateway.controller.state.value); assertNull(actions.playChoice.value)
            assertEquals(CompanionPlayAvailability(true, false), gateway.displayedPlayAvailability(finite, currentFrame))
            assertTrue(actions.stageDisplayedPlay(personal, currentFrame)); assertTrue(actions.playChoice.value!!.nowAvailable); assertFalse(actions.playChoice.value!!.nextAvailable)
            actions.closeChoices()
            actual.set(actual.get().copy(sequence = 7, context = ordinary(), state = RuntimeState.Playing, position = snapshot().position))
            assertTrue(gateway.refresh())
            val busyCount = server.requestCount
            assertFalse(actions.canStageDisplayedPlay(finite, currentFrame)); assertFalse(actions.stageDisplayedPlay(finite, currentFrame))
            val busyFrame = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertTrue(actions.canStageDisplayedPlay(finite, busyFrame)); assertTrue(actions.stageDisplayedPlay(finite, busyFrame))
            assertTrue(actions.playChoice.value!!.nowAvailable); assertFalse(actions.playChoice.value!!.nextAvailable); actions.closeChoices()
            assertTrue(actions.canStageDisplayedPlay(CompanionStartTarget.Movie(wireId(10).value, CompanionStartIntent.Resume), busyFrame))
            assertEquals(busyCount, server.requestCount); assertTrue(gateway.controller.state.value.operationJournal.isEmpty())
            val movie = CompanionStartTarget.Movie(wireId(10).value, CompanionStartIntent.Resume)
            for (sourceKind in listOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel)) {
                val resource = if (sourceKind == ContextKind.FiniteChannel) "finite_channel" else "personal_channel"
                val raw = javaClass.getResourceAsStream("/companion/actual-sdk-$resource-omitted-lease-eof.json")!!.use { it.readBytes().toString(Charsets.UTF_8) }
                val sourceContext = connectedJson.decodeFromString<SubmitQueueBoundary>(raw).snapshot.context!!
                advertised.set(advertised.get().copy(contexts = ContextKind.entries))
                actual.set(actual.get().copy(sequence = actual.get().sequence + 1, fence = actual.get().fence.copy(localGeneration = actual.get().fence.localGeneration + 1),
                    context = sourceContext, capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected))))
                assertTrue(gateway.refresh())
                val sourceFrame = CompanionActionFence.capture(gateway.controller.state.value)!!
                val count = server.requestCount; val factual = gateway.controller.state.value
                assertFalse(actions.canStageDisplayedPlay(finite, busyFrame))
                for (target in listOf(movie, finite, personal)) assertTrue(actions.canStageDisplayedPlay(target, sourceFrame))
                assertEquals(count, server.requestCount); assertEquals(factual, gateway.controller.state.value)
                assertTrue(actions.stageDisplayedPlay(finite, sourceFrame)); assertTrue(actions.playChoice.value!!.nowAvailable)
                assertFalse(actions.playChoice.value!!.nextAvailable); actions.closeChoices()
                actual.set(actual.get().copy(sequence = actual.get().sequence + 1, capabilities = ReceiverCapabilities(listOf(sourceKind), listOf(ActionKind.PlaySelected))))
                assertTrue(gateway.refresh()); val unsupportedTarget = CompanionActionFence.capture(gateway.controller.state.value)!!
                assertFalse(actions.canStageDisplayedPlay(movie, unsupportedTarget))
                assertFalse(actions.canStageDisplayedPlay(if (sourceKind == ContextKind.FiniteChannel) personal else finite, unsupportedTarget))
                actual.set(actual.get().copy(sequence = actual.get().sequence + 1, capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected))))
                advertised.set(advertised.get().copy(contexts = listOf(ContextKind.Ordinary)))
                assertTrue(gateway.refresh()); assertFalse(actions.canStageDisplayedPlay(movie, CompanionActionFence.capture(gateway.controller.state.value)!!))
                advertised.set(advertised.get().copy(contexts = ContextKind.entries))
                actual.set(actual.get().copy(sequence = actual.get().sequence + 1, capabilities = ReceiverCapabilities(ContextKind.entries, emptyList())))
                assertTrue(gateway.refresh()); assertFalse(actions.canStageDisplayedPlay(finite, CompanionActionFence.capture(gateway.controller.state.value)!!))
            }
            actual.set(actual.get().copy(sequence = actual.get().sequence + 1, capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected))))
            assertTrue(gateway.refresh()); val expired = CompanionActionFence.capture(gateway.controller.state.value)!!
            now.set(gateway.controller.state.value.observation!!.freshUntilMillis + 1)
            val staleCount = server.requestCount; assertFalse(actions.canStageDisplayedPlay(personal, expired)); assertEquals(staleCount, server.requestCount)
            assertTrue(gateway.controller.state.value.operationJournal.isEmpty())
            assertTrue((client.recover() as CompanionHttpResult.Success).value.isEmpty())
            gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }

    @Test fun pairedTransferCapturesOriginalQueuesRejectsChangedSourceAndFollowsOnlyConfirmedDestinationUntilNewExplicitChoice() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val sourceGeneration = AtomicLong(4); val destinationStarted = AtomicBoolean()
        val destinationReady = AtomicBoolean(true); val destinationSequence = AtomicLong(5)
        val sourceQueueAvailable = AtomicBoolean(true); val destinationQueueAvailable = AtomicBoolean(true)
        val sourceQueueRevision = AtomicLong(2); val movingQueueRead = AtomicBoolean(); val oneMovingQueueRead = AtomicBoolean()
        val now = AtomicLong(1000)
        val firstFollowFailed = AtomicBoolean(); val followGets = AtomicInteger()
        val mutations = CopyOnWriteArrayList<SubmitTransfer>()
        val receipt = java.util.concurrent.atomic.AtomicReference<TransferReceipt?>()
        val sourceKey = ReceiverKey(wireId(60).value, wireId(22).value)
        val destinationKey = ReceiverKey(wireId(62).value, wireId(23).value)
        val transferred = ordinary().copy(binding = ordinary().binding.copy(deviceId = wireId(63), deliveryId = wireId(94), serverGeneration = 6, revision = 7))
        val allActions = listOf(ActionKind.Transfer)
        val sourcePresence = target()
        val destinationPresence = target().copy(incarnation = wireId(23), deviceSessionId = wireId(62), clientDeviceId = wireId(63), deviceName = "Desktop")
        val sourceGrant = connected().copy(actions = allActions)
        val destinationGrant = ConnectedGrant(wireId(73), 1, wireId(72), wireId(23), base.plusSeconds(300).toString(), allActions)
        val queued = QueueEntry(wireId(100), wireId(101), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
        try {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(presence(base.toString()))
                    "/api/v1/companion/connected/capabilities" -> reply(service().copy(actions = allActions, queue = true, transfer = true))
                    "/api/v1/companion/targets" -> reply(listOf(sourcePresence, destinationPresence))
                    "/api/v1/companion/grants" -> {
                        val input = connectedJson.decodeFromString<SelectTarget>(request.body.readUtf8())
                        reply(if (input.expectedIncarnation == wireId(23)) selected().copy(grantId = wireId(72), target = destinationPresence) else selected())
                    }
                    "/api/v1/companion/connected/grants" -> {
                        val input = connectedJson.decodeFromString<ConnectSelection>(request.body.readUtf8())
                        reply(if (input.selectionGrantId == wireId(72)) destinationGrant else sourceGrant)
                    }
                    "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(snapshot().copy(
                        fence = snapshot().fence.copy(localGeneration = sourceGeneration.get()), sequence = sourceGeneration.get() + 1,
                        capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), allActions)))
                    "/api/v1/companion/connected/grants/${wireId(73).value}/state" -> if (destinationStarted.get() && followGets.incrementAndGet() == 1) {
                        firstFollowFailed.set(true); MockResponse().setResponseCode(503)
                    } else reply(snapshot().copy(fence = ReceiverFence(wireId(23), 3, if (destinationStarted.get()) 5 else 4),
                        sequence = if (destinationStarted.get()) 8 else destinationSequence.get(), context = if (destinationStarted.get()) transferred else null,
                        state = if (destinationStarted.get()) RuntimeState.Paused else RuntimeState.Idle, position = null,
                        capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), if (destinationReady.get()) allActions else emptyList())))
                    "/api/v1/companion/connected/grants/${wireId(71).value}/queue" -> {
                        if (movingQueueRead.get() || oneMovingQueueRead.compareAndSet(true, false)) sourceGeneration.incrementAndGet()
                        if (sourceQueueAvailable.get()) reply(QueueSnapshot(1, sourceQueueRevision.get(), listOf(queued), emptyList(), ContextKind.FiniteChannel, false))
                        else MockResponse().setResponseCode(404)
                    }
                    "/api/v1/companion/connected/grants/${wireId(73).value}/queue" -> if (destinationQueueAvailable.get()) reply(QueueSnapshot(1, if (destinationStarted.get()) 2 else 1,
                        if (destinationStarted.get()) listOf(queued) else emptyList(), emptyList(), if (destinationStarted.get()) ContextKind.FiniteChannel else null, false))
                        else MockResponse().setResponseCode(404)
                    "/api/v1/companion/connected/transfers" -> {
                        val original = connectedJson.decodeFromString<SubmitTransfer>(request.body.readUtf8()); mutations += original
                        val accepted = TransferReceipt(1, original.operationId, wireId(31), 1, original.issuedAt, original.expiresAt,
                            wireId(22), wireId(23), 2, 1, TransferState.Accepted, false, false, null, null, null, null, null, null)
                        receipt.set(accepted); reply(accepted)
                    }
                    else -> if (request.path?.startsWith("/api/v1/companion/connected/transfers/") == true) reply(receipt.get()!!)
                        else MockResponse().setResponseCode(404)
                }
            }
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            lateinit var gateway: CompanionGateway
            gateway = CompanionGateway(scope, now::get, queueFactory = { ConnectedQueuePort(it) }, transferFactory = {
                ConnectedTransferTransport(scope, it, { operation -> gateway.captureTransfer(operation) },
                    { operation, fact -> gateway.publishTransferCompletion(operation, fact) }, gateway::isTransferFollowCurrent)
            })
            gateway.bind(client); assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(sourceKey))
            eventually { gateway.controller.state.value.observation?.queueRevision == 2L }
            val actions = com.ferrex.android.ui.companion.PhoneCompanionActions(gateway, now::get)
            // Missing/stale reads cannot borrow the previously displayed positive
            // revision or turn the neutral zero fallback into a reviewed transfer.
            sourceQueueAvailable.set(false)
            assertFalse(actions.stageTransfer(sourceKey, destinationKey)); assertNull(actions.transferChoice.value)
            assertTrue(actions.transferProblem.value!!.contains("source device could not be confirmed"))
            sourceQueueAvailable.set(true); sourceQueueRevision.set(0)
            assertFalse(actions.stageTransfer(sourceKey, destinationKey)); assertNull(actions.transferChoice.value)
            sourceQueueRevision.set(2); destinationQueueAvailable.set(false)
            assertFalse(actions.stageTransfer(sourceKey, destinationKey)); assertNull(actions.transferChoice.value)
            assertTrue(actions.transferProblem.value!!.contains("destination could not be confirmed"))
            destinationQueueAvailable.set(true); movingQueueRead.set(true)
            assertFalse(actions.stageTransfer(sourceKey, destinationKey)); assertNull(actions.transferChoice.value)
            movingQueueRead.set(false)
            destinationReady.set(false); destinationSequence.incrementAndGet()
            assertFalse(actions.stageTransfer(sourceKey, destinationKey))
            assertTrue(actions.transferProblem.value!!.contains("destination is not ready to receive playback"))
            assertFalse(actions.transferProblem.value!!.contains("Could not confirm both devices"))
            destinationReady.set(true); destinationSequence.incrementAndGet()
            assertTrue(mutations.isEmpty()); assertTrue(gateway.controller.state.value.operationJournal.isEmpty())
            oneMovingQueueRead.set(true)
            assertTrue(actions.stageTransfer(sourceKey, destinationKey)); val old = actions.transferChoice.value!!
            assertEquals(7L, old.from.snapshot.fence.localGeneration)
            assertEquals(sourceKey, gateway.controller.state.value.destination!!.key)
            sourceGeneration.set(8); assertTrue(gateway.refresh())
            val rejected = actions.confirmTransfer(old, false)!!
            assertEquals(CompanionOperationStatus.Rejected, withContext(Dispatchers.IO) { rejected.get(5, TimeUnit.SECONDS) }.status)
            assertTrue(mutations.isEmpty())
            now.addAndGet(45_000)
            sourceGeneration.set(9); assertTrue(gateway.refresh())
            assertTrue("Fresh reads must admit an unchanged idle destination", actions.stageTransfer(sourceKey, destinationKey))
            val choice = actions.transferChoice.value!!
            assertEquals(old.to.observation.sequence, choice.to.observation.sequence)
            assertEquals(old.to.observation.observedAtMillis, choice.to.observation.observedAtMillis)
            assertTrue(choice.to.observation.freshUntilMillis > now.get())
            val submitted = actions.confirmTransfer(choice, false)!!
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { submitted.get(5, TimeUnit.SECONDS) }.status)
            assertEquals(1, mutations.size); val wire = mutations.single()
            assertEquals(2L, wire.source.expectedQueueRevision); assertEquals(1L, wire.destination.expectedQueueRevision)
            assertEquals(9L, wire.source.expected.fence.localGeneration); assertEquals(4L, wire.destination.expected.fence.localGeneration)
            assertEquals(sourceKey, gateway.controller.state.value.destination!!.key)
            val operation = gateway.controller.state.value.operationJournal.single { it.operation.id == wire.operationId.value }.operation
            val committed = receipt.get()!!.copy(sequence = 4, state = TransferState.DestinationStartAuthorized, ownershipCommitted = true,
                sourceExecutionId = wireId(50), destinationExecutionId = wireId(51), sourceQueueRevision = 3, destinationQueueRevision = 2)
            receipt.set(committed); assertTrue(gateway.checkStatus(operation.id))
            eventually { gateway.controller.state.value.operationJournal.single { it.operation.id == operation.id }.status == CompanionOperationStatus.Accepted }
            assertNull(PhoneTransferResult.from(gateway.controller.state.value, actions.transferDraft.value))
            assertEquals(sourceKey, gateway.controller.state.value.destination!!.key)
            val done = committed.copy(sequence = 5, state = TransferState.DestinationStarted, observed = ObservedEffect.Started(transferred, null))
            receipt.set(done); destinationStarted.set(true); assertTrue(gateway.startUpdates(1000))
            eventually { firstFollowFailed.get() }
            assertEquals(CompanionOperationStatus.Observed, gateway.controller.state.value.operationJournal.single { it.operation.id == operation.id }.status)
            val result = PhoneTransferResult.from(gateway.controller.state.value, actions.transferDraft.value)!!
            assertEquals(operation.id, result.operationId)
            assertEquals(choice.from.selection.target.label, result.source)
            assertEquals(choice.to.selection.target.label, result.destination)
            assertEquals(sourceKey, gateway.controller.state.value.destination!!.key)
            val originalChoiceSequence = gateway.controller.state.value.selectionSequence
            eventually { gateway.controller.state.value.destination?.key == destinationKey }
            gateway.stopUpdates()
            assertEquals(originalChoiceSequence + 1, gateway.controller.state.value.selectionSequence)
            assertEquals(1, mutations.size); assertTrue(followGets.get() >= 2)
            assertEquals(CompanionPlaybackStatus.Paused, gateway.controller.state.value.observation!!.status)
            assertNull(gateway.controller.state.value.observation!!.positionMillis)
            assertTrue(actions.beginNewTransfer(result))
            assertNull(actions.transferDraft.value.from); assertNull(actions.transferDraft.value.to)
            assertEquals(operation.id, actions.transferDraft.value.afterOperationId)
            assertNull(actions.transferChoice.value)
            assertEquals(operation.id, gateway.controller.state.value.operation!!.operation.id)
            assertEquals(destinationKey, gateway.controller.state.value.destination!!.key)
            assertEquals(1, mutations.size)
            assertFalse(actions.beginNewTransfer(result))
            assertTrue(gateway.refresh()) // The existing retained owner now reads the ACTUAL captured destination grant.
            assertEquals(destinationKey, gateway.controller.state.value.observation!!.receiver)
            assertEquals(2L, gateway.controller.state.value.observation!!.queueRevision)
            assertTrue(gateway.chooseDestination(sourceKey))
            eventually { gateway.controller.state.value.selection?.target?.key == sourceKey &&
                gateway.controller.state.value.observation?.receiver == sourceKey && gateway.controller.state.value.observation?.queueRevision == 2L }
            val beforeOldCompletion = server.requestCount
            assertFalse(gateway.publishTransferCompletion(operation, done))
            assertEquals(beforeOldCompletion, server.requestCount); assertEquals(sourceKey, gateway.controller.state.value.destination!!.key)
            gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }

    @Test fun initialQueueReadAndRefreshAreOrderedBeforeDisplayLookupAndSameRevisionAvailabilityCannotRegress() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val firstSeen = CountDownLatch(1); val releaseFirst = CountDownLatch(1)
        val queueReads = AtomicInteger(); val lateLabels = AtomicInteger(); val labels = AtomicInteger()
        val secondSeen = AtomicBoolean()
        try {
            val entry = QueueEntry(wireId(100), wireId(20), StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(101)), StartIntent.Resume))
            val available = QueueSnapshot(1, 2, listOf(entry), emptyList(), ContextKind.PersonalChannel, false)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(presence(base.toString()))
                    "/api/v1/companion/connected/capabilities" -> reply(service().copy(queue = true))
                    "/api/v1/companion/targets" -> reply(listOf(target()))
                    "/api/v1/companion/grants" -> reply(selected())
                    "/api/v1/companion/connected/grants" -> reply(connected())
                    "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(snapshot())
                    "/api/v1/companion/connected/grants/${wireId(71).value}/queue" -> when (queueReads.incrementAndGet()) {
                        1 -> { firstSeen.countDown(); check(releaseFirst.await(5, TimeUnit.SECONDS)); reply(available) }
                        else -> { secondSeen.set(true); reply(available.copy(unavailableEntryIds = listOf(entry.entryId))) }
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { scoped -> ConnectedQueuePort(scoped, CompanionQueueDisplayCache {
                if (secondSeen.get()) lateLabels.incrementAndGet()
                labels.incrementAndGet(); "Cached movie title"
            }) })
            gateway.bind(client)
            assertTrue(gateway.refresh())
            assertTrue(gateway.chooseDestination(ReceiverKey(wireId(60).value, wireId(22).value)))
            assertTrue(firstSeen.await(5, TimeUnit.SECONDS))
            val newer = async(Dispatchers.Default) { gateway.refresh() }
            delay(100)
            assertFalse(newer.isCompleted)
            assertEquals(1, queueReads.get())
            releaseFirst.countDown()
            assertTrue(withTimeout(5000) { newer.await() })
            val facts = gateway.controller.state.value.observation!!
            assertEquals(2, facts.queueRevision)
            assertEquals(listOf(CompanionOneOff(entry.entryId.value, "Unavailable item", false)), facts.oneOffs)
            assertEquals(1, labels.get())
            assertEquals(0, lateLabels.get())
            assertEquals(2, queueReads.get())
            assertEquals(CompanionPlaybackStatus.Playing, facts.status)
            assertEquals(CompanionContinuation.PersonalChannel, facts.continuation)
        } finally { releaseFirst.countDown(); scope.cancel(); server.shutdown() }
    }

    @Test fun serviceUpdatesRefreshRealSnapshotWithoutUiAndNeverSelectOrResendAfterAuthorityReplacement() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val sampleSequence = AtomicLong(5)
        val calls = CopyOnWriteArrayList<RecordedRequest>()
        try {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    calls += request
                    return when (request.path) {
                        "/api/v1/companion/capabilities" -> reply(presence(base.toString()))
                        "/api/v1/companion/connected/capabilities" -> reply(service())
                        "/api/v1/companion/targets" -> reply(listOf(target()))
                        "/api/v1/companion/grants" -> reply(selected())
                        "/api/v1/companion/connected/grants" -> reply(connected())
                        "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(snapshot().copy(sequence = sampleSequence.get(),
                            state = if (sampleSequence.get() == 5L) RuntimeState.Playing else RuntimeState.Paused,
                            capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Pause))))
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            val root = temporary.newFolder()
            fun client(session: Int) = ConnectedCompanionClient(CompanionHttpBinding(authority(server, session), server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(root))
            val gateway = CompanionGateway(scope, { 1000 })
            gateway.bind(client(90))
            assertTrue(gateway.startUpdates(1000))
            assertFalse(gateway.startUpdates(1000))
            eventually { gateway.controller.state.value.targets.isNotEmpty() && !gateway.state.value.refreshing }
            assertTrue(calls.all { it.method == "GET" })
            val key = ReceiverKey(wireId(60).value, wireId(22).value)
            assertTrue(gateway.chooseDestination(key))
            eventually { gateway.controller.state.value.observation?.sequence == 5L }
            assertEquals(CompanionPlaybackStatus.Playing, gateway.controller.state.value.observation!!.status)
            sampleSequence.set(6)
            eventually { gateway.controller.state.value.observation?.sequence == 6L }
            assertEquals(CompanionPlaybackStatus.Paused, gateway.controller.state.value.observation!!.status)
            val mutations = calls.count { it.method != "GET" }
            assertEquals(2, mutations) // The sole explicit C1 and connected selection.
            gateway.bind(client(93))
            eventually { !gateway.state.value.refreshing && calls.count { it.path == "/api/v1/companion/targets" } >= 3 }
            assertEquals(DestinationStatus.Unavailable, gateway.controller.state.value.destinationStatus)
            assertEquals(key, gateway.controller.state.value.destination!!.key)
            assertNull(gateway.controller.state.value.selection)
            assertNull(gateway.controller.state.value.observation)
            assertEquals(mutations, calls.count { it.method != "GET" })
            gateway.close()
            assertNull(gateway.controller.state.value.authority)
        } finally { scope.cancel(); server.shutdown() }
    }

    @Test fun queueFactoryKeepsOldGrantWithCapturedClientDuringReplacementAndNeverReadsItWithNewCredential() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val seen = CountDownLatch(1); val release = CountDownLatch(1)
        val releasedInTime = CompletableDeferred<Boolean>()
        val oldCurrent = AtomicBoolean(true)
        val calls = CopyOnWriteArrayList<RecordedRequest>()
        try {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    calls += request
                    return when (request.path) {
                        "/api/v1/companion/capabilities" -> reply(presence(base.toString()))
                        "/api/v1/companion/connected/capabilities" -> reply(service().copy(queue = true))
                        "/api/v1/companion/targets" -> reply(listOf(target()))
                        "/api/v1/companion/grants" -> reply(selected())
                        "/api/v1/companion/connected/grants" -> reply(connected())
                        "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(snapshot())
                        "/api/v1/companion/connected/grants/${wireId(71).value}/queue" -> {
                            seen.countDown()
                            releasedInTime.complete(release.await(5, TimeUnit.SECONDS))
                            reply(QueueSnapshot(1, 0, emptyList(), emptyList(), null, false))
                        }
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            val root = temporary.newFolder()
            fun client(session: Int, token: String, current: () -> Boolean) = ConnectedCompanionClient(
                CompanionHttpBinding(authority(server, session), server.url("/").toString(), token, current), OkHttpClient(), CompanionCommandJournal(root))
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
            gateway.bind(client(90, "old", oldCurrent::get))
            assertTrue(gateway.refresh())
            val key = ReceiverKey(wireId(60).value, wireId(22).value)
            assertTrue(gateway.chooseDestination(key))
            assertTrue(seen.await(5, TimeUnit.SECONDS))
            oldCurrent.set(false)
            gateway.bind(client(93, "new", { true }))
            // The old queue read holds the same lock as refresh. Start the new
            // read before releasing the old reply, then await both here.
            val refreshed = async(start = CoroutineStart.UNDISPATCHED) { gateway.refresh() }
            release.countDown()
            assertTrue(withTimeout(5000) { releasedInTime.await() })
            assertTrue(withTimeout(5000) { refreshed.await() })
            eventually { gateway.controller.state.value.destinationStatus == DestinationStatus.Unavailable }
            assertEquals(key, gateway.controller.state.value.destination!!.key)
            assertNull(gateway.controller.state.value.selection)
            assertNull(gateway.controller.state.value.observation)
            val oldQueue = calls.single { it.path!!.endsWith("/queue") }
            assertEquals("Bearer old", oldQueue.getHeader("Authorization"))
            assertTrue(calls.filter { it.getHeader("Authorization") == "Bearer new" }.none { it.path!!.contains("/grants/") })
        } finally { release.countDown(); scope.cancel(); server.shutdown() }
    }

    @Test fun defaultIdsAndIssueClockPassRealAdmissionAfterDelayedCapabilitiesWithDeviceClockSkew() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val now = AtomicLong(1000)
        val snapshot = snapshot().copy(position = null, capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected, ActionKind.Seek)))
        val calls = CopyOnWriteArrayList<RecordedRequest>()
        val admitted = CopyOnWriteArrayList<String>()
        val deviceWall = base.plusSeconds(7 * 86400)
        val delayed = AtomicBoolean()
        try {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    calls += request
                    if (request.method in setOf("POST", "PUT")) {
                        val body = connectedJson.parseToJsonElement(request.body.clone().readUtf8()).jsonObject
                        val id = (body["request_id"] ?: body.getValue("operation_id")).jsonPrimitive.content
                        val issued = Instant.parse(body.getValue("issued_at").jsonPrimitive.content)
                        val uuid = UUID.fromString(id)
                        // Actual repository receipt admission requires v7 and timestamp within1s of issued_at.
                        if (uuid.version() != 7 || uuid.variant() != 2 ||
                            Duration.between(Instant.ofEpochMilli(uuid.mostSignificantBits ushr 16), issued).toMillis().let { kotlin.math.abs(it) > 1000 } ||
                            issued.isAfter(base.plusMillis(now.get() - 1000)) ||
                            !issued.isAfter(base.plusMillis(now.get() - 1000).minusSeconds(30)))
                            return MockResponse().setResponseCode(400)
                        check(Duration.between(issued, deviceWall).toDays() >= 6)
                        admitted += id
                    }
                    return when (request.path) {
                        "/api/v1/companion/capabilities" -> {
                            // Model5s before the request reaches the server, then a fast response/selection.
                            if (delayed.compareAndSet(false, true)) now.addAndGet(5000)
                            reply(presence(base.plusMillis(now.get() - 1000).toString()))
                        }
                        "/api/v1/companion/connected/capabilities" -> reply(service().copy(actions = listOf(ActionKind.PlaySelected, ActionKind.Seek)))
                        "/api/v1/companion/targets" -> reply(listOf(target()))
                        "/api/v1/companion/grants" -> reply(selected())
                        "/api/v1/companion/grants/${wireId(70).value}" -> reply(selected().copy(revision = 2))
                        "/api/v1/companion/connected/grants" -> {
                            val input = connectedJson.decodeFromString<ConnectSelection>(request.body.clone().readUtf8())
                            reply(connected().copy(revision = input.expectedRevision, actions = listOf(ActionKind.PlaySelected, ActionKind.Seek)))
                        }
                        "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(snapshot)
                        "/api/v1/companion/connected/commands" -> {
                            val sent = connectedJson.decodeFromString<SubmitCommand>(request.body.clone().readUtf8())
                            reply(CommandReceipt(1, sent.operationId, 1, sent.issuedAt, sent.expiresAt, sent.expected, sent.action, Execution.Pending, null, null, null))
                        }
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val gateway = CompanionGateway(scope, now::get, CompanionDisplayCache { CompanionDisplay("Series", "S02 E03 · Episode") })
            gateway.bind(client)
            assertEquals(0, calls.size)
            assertTrue(gateway.refresh())
            assertTrue(calls.all { it.method == "GET" })
            assertNull(gateway.controller.state.value.destination)
            val key = ReceiverKey(wireId(60).value, wireId(22).value)
            assertTrue(gateway.chooseDestination(key))
            eventually { gateway.controller.state.value.observation != null }
            val state = gateway.controller.state.value
            assertNull(state.observation!!.positionMillis)
            assertEquals("S02 E03 · Episode", state.observation!!.subtitle)
            assertFalse(CompanionController.canRequest(state, CompanionCommand.Seek(1), now.get()))
            val firstDeadline = state.observation!!.freshUntilMillis
            assertTrue(gateway.renewSelected())
            assertEquals(CompanionOperationStatus.Accepted, gateway.request(CompanionCommand.PlayItem(CompanionStartTarget.Movie(wireId(101).value, CompanionStartIntent.Resume), com.ferrex.android.core.companion.Placement.Now)).get(5, java.util.concurrent.TimeUnit.SECONDS).status)
            assertEquals(CompanionPlaybackStatus.Playing, gateway.controller.state.value.observation!!.status)
            val sent = connectedJson.decodeFromString<SubmitCommand>(calls.single { it.path == "/api/v1/companion/connected/commands" }.body.clone().readUtf8())
            assertEquals(snapshot.expected(), sent.expected)
            assertEquals(Action.PlaySelected(StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(101)), StartIntent.Resume), Placement.Now), sent.action)
            assertEquals(5, admitted.size) // selection, connection, renewal, upgraded connection, command.
            assertEquals(5, admitted.distinct().size)
            assertEquals(Instant.parse(sent.issuedAt).toEpochMilli(), CompanionRequestIdentity.timestamp(sent.operationId.value).toEpochMilli())
            now.set(firstDeadline + 1)
            assertTrue(gateway.refresh())
            gateway.tick()
            assertEquals(firstDeadline, gateway.controller.state.value.observation!!.freshUntilMillis)
            assertFalse(gateway.controller.state.value.observationFresh)
            assertEquals(DestinationStatus.Selected, gateway.controller.state.value.destinationStatus)
            assertEquals(1, calls.count { it.path == "/api/v1/companion/connected/commands" })
            gateway.bind(ConnectedCompanionClient(CompanionHttpBinding(authority(server, 93), server.url("/").toString(), "new", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder())))
            assertEquals(key, gateway.controller.state.value.destination!!.key)
            assertEquals(DestinationStatus.Unavailable, gateway.controller.state.value.destinationStatus)
            assertNull(gateway.controller.state.value.selection)
            assertNull(gateway.controller.state.value.observation)
        } finally { scope.cancel(); server.shutdown() }
    }

    @Test fun coldUnknownRetainsHistoryWhileServerAloneAdmitsNewPlaybackWithoutReplayingOriginal() = runBlocking {
        val server = startServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val calls = CopyOnWriteArrayList<RecordedRequest>()
        try {
            val root = temporary.newFolder()
            val journal = CompanionCommandJournal(root)
            val old = authority(server, 90)
            val original = request()
            journal.prepare(old, connectedJson.encodeToString(original), original)
            journal.transition(old, original.operationId, CompanionJournalPhase.Uncertain)
            val facts = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Controller, true, true,
                CommandReceipt(1, original.operationId, 2, original.issuedAt, original.expiresAt, original.expected, original.action, Execution.Unknown, wireId(80), null, null), true)
            val blocker = PlaybackBlocker(original.operationId, wireId(92), wireId(22), listOf(PlaybackRecoveryAction.WaitForDestinationClosure), 2)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    calls += request
                    return when (request.path) {
                        "/api/v1/companion/capabilities" -> reply(presence(base.toString()))
                        "/api/v1/companion/connected/capabilities" -> reply(service().copy(actions = listOf(ActionKind.PlaySelected)))
                        "/api/v1/companion/targets" -> reply(listOf(target()))
                        "/api/v1/companion/grants" -> reply(selected())
                        "/api/v1/companion/connected/grants" -> reply(connected().copy(actions = listOf(ActionKind.PlaySelected)))
                        "/api/v1/companion/connected/grants/${wireId(71).value}/state" -> reply(snapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected))))
                        "/api/v1/companion/connected/commands" -> MockResponse().setResponseCode(409).setBody(
                            """{"error":{"code":"receiver_busy","delivery":"rejected","blocker":${connectedJson.encodeToString(blocker)}}}""")
                        "/api/v1/companion/connected/commands/${original.operationId.value}/recovery?original_auth_session_id=${wireId(90).value}" -> reply(facts)
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            val gateway = CompanionGateway(scope, { 1000 })
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 93), server.url("/").toString(), "new", { true }), OkHttpClient(), CompanionCommandJournal(root))
            gateway.bind(client)
            assertTrue(gateway.refresh())
            assertNull(gateway.controller.state.value.destination)
            assertTrue(gateway.chooseDestination(ReceiverKey(wireId(60).value, wireId(22).value)))
            eventually { gateway.controller.state.value.observation != null }
            val play = CompanionCommand.PlayItem(CompanionStartTarget.Movie(wireId(101).value, CompanionStartIntent.Resume), com.ferrex.android.core.companion.Placement.Now)
            assertTrue(CompanionController.canRequest(gateway.controller.state.value, play, 1000))
            assertTrue(calls.none { it.method == "POST" && it.path == "/api/v1/companion/connected/commands" })
            val rejected = gateway.request(play).get(5, TimeUnit.SECONDS)
            assertEquals(CompanionOperationStatus.Rejected, rejected.status)
            assertEquals("receiver_busy", rejected.failure!!.reasonCode)
            assertEquals(blocker, rejected.failure!!.blocker)
            val submitted = connectedJson.decodeFromString<SubmitCommand>(calls.single { it.path == "/api/v1/companion/connected/commands" }.body.clone().readUtf8())
            assertNotEquals(original.operationId, submitted.operationId)
            assertTrue(gateway.reconcileHistory())
            assertEquals(facts, gateway.state.value.history.single().retiredFacts)
            assertEquals(CompanionJournalPhase.Retired, gateway.state.value.history.single().phase)
            assertTrue(calls.filter { it.path!!.contains("/commands/") }.all { it.method == "GET" && it.path!!.contains("/recovery?") })
            assertEquals(1, calls.count { it.method == "POST" && it.path == "/api/v1/companion/connected/commands" })
            assertEquals(DestinationStatus.Selected, gateway.controller.state.value.destinationStatus)
            assertEquals(CompanionPlaybackStatus.Playing, gateway.controller.state.value.observation!!.status)
        } finally { scope.cancel(); server.shutdown() }
    }
}
