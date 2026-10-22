@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.di

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.receiver.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.Executors

class AndroidReceiverRuntimeRootTest {
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")

    @Test fun controllerHttpAndLiveV2NegotiationCannotReplaceTheMissingNativeProcessLease() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        Dispatchers.setMain(main)
        val process = CoroutineScope(SupervisorJob() + main)
        val directory = Files.createTempDirectory("receiver-missing-lease-")
        val server = MockWebServer(); server.start()
        val origin = server.url("/").toString().trimEnd('/')
        val endpoint = rxEndpoint().copy(serverOrigin = origin)
        val time = "2026-10-14T14:00:00Z"
        val receiver = ReceiverPresence(rxId(8), endpoint.deviceSessionId, endpoint.clientDeviceId, "fixture", ReceiverPlatform.AndroidPhone,
            1, "2026-10-14T14:03:00Z", PresenceState.Fresh)
        val requests = CopyOnWriteArrayList<String>()
        val enrolled = CompletableDeferred<Unit>()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                requests += "${request.method} ${request.path}"
                return when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 60, 180, 60, 64, 64, 30, 256, time))
                    "/api/v1/companion/connected/capabilities?reliable_transfer_version=2" -> reply(ConnectedServiceCapabilities(1,
                        listOf(ContextKind.Ordinary), emptyList(), true, true, false, false, 64, 64, 15, 15, 2))
                    "/api/v1/companion/receivers/current" -> reply<ReceiverPresence?>(receiver)
                    "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/enrollment" -> reply(ReceiverEnrollment(1, receiver, 0, 0, null, time))
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }
        val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, endpoint.accountId.value, "login", "pub",
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), origin, "fixture", { true }),
            OkHttpClient(), CompanionCommandJournal(directory.resolve("commands").toFile()), reliablePlaybackRequested = true)
        // Satisfy both protocol gates deliberately: this check isolates the independent native lease requirement.
        client.liveProtocol(2)
        val host = PlaybackSessionHost({ error("No viewer") }, MutableStateFlow(0), { error("No native allocation") }, ownerScope = process)
        val root = AndroidReceiverRuntimeRoot(host, process, ReceiverExecutionFileStore({ directory.resolve("native") }),
            { endpoint }, { false }, ReceiverPlatform.AndroidPhone, { System.nanoTime() / 1_000_000 },
            ordinaryOwner = { _, _ -> null }, resolvePreparedRoute = { null }, prepareTarget = { false }, installed = {},
            retainEnrollment = { _, _ -> enrolled.complete(Unit) }, processLease = null)
        try {
            withContext(main) { root.bind(client, null, receiver.incarnation) }
            withTimeout(5000) { enrolled.await() }
            withContext(main) {
                assertTrue(client.reliableControllerAvailable()); assertTrue(client.reliableAvailable())
                assertNull(root.liveAuthority()); assertNull(host.player)
                assertTrue(requests.none { it.startsWith("POST") || it.startsWith("PUT") })
            }
        } finally {
            withContext(main) { root.close(); host.close() }; process.coroutineContext[Job]?.cancelAndJoin()
            server.shutdown(); Dispatchers.resetMain(); main.close(); directory.toFile().deleteRecursively()
        }
    }

    @Test fun idlePublicationDoesNotWaitForHistoricalClosureAndRecoveryRetainsItsOriginalIdentity() = scopedIdleRecovery(false)
    @Test fun differentCommittedClosureDoesNotChurnTheScopedIdentityOrClaimSuccess() = scopedIdleRecovery(true)
    private fun scopedIdleRecovery(conflict: Boolean) {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        Dispatchers.setMain(main)
        val process = CoroutineScope(SupervisorJob() + main)
        val directory = Files.createTempDirectory("receiver-idle-recovery-")
        val server = MockWebServer(); server.start()
        val origin = server.url("/").toString().trimEnd('/')
        val endpoint = rxEndpoint().copy(serverOrigin = origin)
        val leasePath = directory.resolve("process")
        val oldFence = ReceiverFence(rxId(8), 0, 1)
        val previous = requireNotNull(ReceiverProcessLease.acquireExclusive(leasePath))
        previous.record(endpoint, oldFence); previous.releaseForTest()
        val foreignEndpoint = endpoint.copy(deviceSessionId = rxId(70), serverAuthSessionId = rxId(71))
        val foreign = requireNotNull(ReceiverProcessLease.acquireExclusive(leasePath))
        foreign.record(foreignEndpoint, ReceiverFence(rxId(72), 0, 1))
        val foreignId = receiverUuidV7(java.time.Instant.parse("2026-10-14T14:00:00Z").toEpochMilli())
        val oldRequest = ClosePreviousExecutor(1, foreignId, "2026-10-14T14:00:00Z", rxId(8), oldFence,
            foreign.registrationExecutorId(rxId(72)), foreign.closureProof(foreign.previous(endpoint)!!, foreignId))
        val foreignBytes = foreign.captureClosure(foreignEndpoint, rxId(8), rxId(72), oldRequest).requestJson
        foreign.releaseForTest()
        val lease = requireNotNull(ReceiverProcessLease.acquireExclusive(leasePath))
        val time = "2026-10-14T14:00:00Z"
        val receiver = ReceiverPresence(rxId(9), endpoint.deviceSessionId, endpoint.clientDeviceId, "fixture", ReceiverPlatform.AndroidPhone,
            1, "2026-10-14T14:03:00Z", PresenceState.Fresh)
        val published = CompletableDeferred<ReceiverSnapshot>()
        val failedClosure = CompletableDeferred<Unit>()
        val secondReply = CompletableDeferred<Unit>()
        val postReplyPoll = CompletableDeferred<Unit>()
        val closures = CopyOnWriteArrayList<ClosePreviousExecutor>()
        val registrations = CopyOnWriteArrayList<RegisterReceiverExecutor>()
        val offset = java.util.concurrent.atomic.AtomicLong()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = when {
                request.path == "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 60, 180, 60, 64, 64, 30, 256, time))
                request.path == "/api/v1/companion/connected/capabilities?reliable_transfer_version=2" -> reply(ConnectedServiceCapabilities(1,
                    listOf(ContextKind.Ordinary), emptyList(), true, true, false, false, 64, 64, 15, 15, 2))
                request.path == "/api/v1/companion/receivers/current" -> reply<ReceiverPresence?>(receiver)
                request.path?.endsWith("/enrollment") == true -> reply(ReceiverEnrollment(1, receiver, 0, 0, null, time))
                request.path?.endsWith("/executor") == true -> {
                    val value = connectedJson.decodeFromString<RegisterReceiverExecutor>(request.body.readUtf8())
                    registrations += value; reply(value)
                }
                request.path?.endsWith("/authority") == true -> reply(ReceiverPlaybackAuthority(receiver.incarnation, 0, null, null))
                request.method == "PUT" && request.path?.endsWith("/state") == true -> {
                    val value = connectedJson.decodeFromString<ReceiverSnapshot>(request.body.readUtf8())
                    assertTrue(registrations.isNotEmpty()); published.complete(value); reply(value)
                }
                request.path?.endsWith("/close-previous-executor") == true -> {
                    closures += connectedJson.decodeFromString<ClosePreviousExecutor>(request.body.readUtf8())
                    if (closures.size == 1) failedClosure.complete(Unit)
                    if (closures.size >= 2) secondReply.complete(Unit)
                    if (closures.last().previousIncarnation != rxId(8)) MockResponse().setResponseCode(400)
                    else if (conflict) MockResponse().setResponseCode(409).setBody("""{"error":{"code":"executor_closure_changed","delivery":"rejected"}}""")
                    else if (closures.size == 1) MockResponse().setResponseCode(503)
                    else reply(ExecutorClosureFacts(true, true, true, 0))
                }
                request.path?.contains("/commands?after=") == true -> {
                    if (closures.size >= 2) postReplyPoll.complete(Unit)
                    reply(CommandEventPage(emptyList(), 0))
                }
                else -> MockResponse().setResponseCode(404)
            }
        }
        val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, endpoint.accountId.value, "login", "pub",
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), origin, "fixture", { true }),
            OkHttpClient(), CompanionCommandJournal(directory.resolve("commands").toFile()), reliablePlaybackRequested = true)
        client.liveProtocol(2)
        val host = PlaybackSessionHost({ error("No viewer") }, MutableStateFlow(0), { error("Idle publication must not allocate media") }, ownerScope = process)
        val root = AndroidReceiverRuntimeRoot(host, process, ReceiverExecutionFileStore({ directory.resolve("native") }),
            { endpoint }, { false }, ReceiverPlatform.AndroidPhone, { System.nanoTime() / 1_000_000 + offset.get() },
            ordinaryOwner = { _, _ -> null }, resolvePreparedRoute = { null }, prepareTarget = { false }, installed = {},
            retainEnrollment = { _, _ -> }, processLease = lease)
        try {
            runBlocking {
            withContext(main) { root.bind(client, null, receiver.incarnation) }
            val idle = withTimeout(5000) { published.await() }
            assertEquals(receiver.incarnation, idle.fence.incarnation)
            assertEquals(RuntimeState.Idle, idle.state); assertNull(idle.context); assertNull(idle.position)
            assertTrue("Startup publication must precede historical reconciliation", closures.isEmpty())
            withContext(main) { client.liveProtocol(0) }
            assertFalse(client.reliableAvailable()) // Socket absence does not revoke factual HTTP recovery.
            withContext(main) { assertNull(host.player); assertEquals(1L, host.nativeGeneration); offset.addAndGet(6000); root.wake() }
            withTimeout(5000) { failedClosure.await() }
            withContext(main) { assertNull(host.player) }
            withTimeout(8000) { secondReply.await() }
            withContext(main) { root.wake() }; withTimeout(5000) { postReplyPoll.await() }
            assertEquals(2, closures.size); assertEquals(closures[0], closures[1])
            assertEquals(rxId(8), closures[0].previousIncarnation)
            assertNotEquals(oldRequest.requestId, closures[0].requestId)
            assertEquals(registrations.single().executorInstanceId, closures[0].executorInstanceId)
            assertScopedRecovery(conflict, lease, endpoint, leasePath, closures[0], foreignBytes)
            }
        } finally {
            runBlocking { withContext(main) { root.close(); host.close() }; process.coroutineContext[Job]?.cancelAndJoin() }
            lease.releaseForTest(); server.shutdown(); Dispatchers.resetMain(); main.close(); directory.toFile().deleteRecursively()
        }
    }

    private fun assertScopedRecovery(conflict: Boolean, lease: ReceiverProcessLease, endpoint: ReceiverEndpointIdentity,
        leasePath: java.nio.file.Path, request: ClosePreviousExecutor, foreignBytes: String) {
            if (conflict) {
                val retained = lease.predecessors(endpoint).single { it.registration.incarnation == rxId(8) }
                assertEquals(foreignBytes, retained.closure!!.requestJson)
                assertEquals(1, retained.scopedClosures.size)
                assertEquals(request, retained.latestClosure()!!.request())
            } else {
                assertEquals(rxId(72), lease.predecessors(endpoint).single().registration.incarnation)
                val file = Files.newDirectoryStream(leasePath, "*.json").use { it.single() }
                val retired = connectedJson.parseToJsonElement(String(Files.readAllBytes(file), Charsets.UTF_8)).jsonObject.getValue("retired").jsonArray.single().jsonObject
                val history = retired.getValue("history").jsonObject
                assertEquals(foreignBytes, history.getValue("closure").jsonObject.getValue("requestJson").jsonPrimitive.content)
                assertEquals(request, connectedJson.decodeFromString<ClosePreviousExecutor>(history.getValue("scopedClosures").jsonArray.single().jsonObject.getValue("requestJson").jsonPrimitive.content))
            }
    }

    @Test fun originalOwnEnrollmentAndOverlappingLocalEventsDoNotPublishAnIntermediateEpoch() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        Dispatchers.setMain(main)
        val process = CoroutineScope(SupervisorJob() + main)
        val directory = Files.createTempDirectory("receiver-root-")
        val server = MockWebServer()
        val host = PlaybackSessionHost({ error("No legacy viewer") }, MutableStateFlow(0),
            { error("No media allocation or decoder is requested") }, ownerScope = process)
        val firstLocal = CountDownLatch(1)
        val releaseFirst = CountDownLatch(1)
        var root: AndroidReceiverRuntimeRoot? = null
        try {
            server.start()
            val origin = server.url("/").toString().trimEnd('/')
            val endpoint = rxEndpoint().copy(serverOrigin = origin)
            val time = "2026-10-14T14:00:00Z"
            val receiver = ReceiverPresence(rxId(8), endpoint.deviceSessionId, endpoint.clientDeviceId, "fixture",
                ReceiverPlatform.AndroidPhone, 1, "2026-10-14T14:03:00Z", PresenceState.Fresh)
            val presence = PresenceCapabilities(1, true, true, emptyList(), false, false, 60, 180, 60, 64, 64, 30, 256, time)
            val service = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), emptyList(), true, true, false, false, 64, 64, 15, 15)
            val requests = CopyOnWriteArrayList<LocalSupersession>()
            val registrations = CopyOnWriteArrayList<RegisterReceiver>()
            val publishedEpochs = CopyOnWriteArrayList<Long>()
            val observedFacts = CopyOnWriteArrayList<Pair<Long, Long>>()
            var controlEpoch = 90L
            var localSequence = 40L
            var snapshotSequence: Long? = null
            val enrolled = CompletableDeferred<Unit>()
            val finalPublished = CompletableDeferred<Unit>()
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = synchronized(this) {
                    when {
                        request.path == "/api/v1/companion/capabilities" -> reply(presence)
                        request.path == "/api/v1/companion/connected/capabilities" -> reply(service)
                        request.path == "/api/v1/companion/receivers/current" -> reply<ReceiverPresence?>(receiver)
                        request.path == "/api/v1/companion/receivers" -> {
                            registrations += connectedJson.decodeFromString<RegisterReceiver>(request.body.readUtf8())
                            reply(receiver)
                        }
                        request.path?.endsWith("/enrollment") == true -> reply(ReceiverEnrollment(1, receiver, controlEpoch, localSequence, snapshotSequence, time))
                        request.path?.endsWith("/local-events") == true -> {
                            val event = connectedJson.decodeFromString<LocalSupersession>(request.body.readUtf8())
                            requests += event
                            assertEquals(controlEpoch, event.expectedControlEpoch)
                            assertEquals(localSequence + 1, event.localSequence)
                            controlEpoch++; localSequence = event.localSequence
                            if (requests.size == 1) { firstLocal.countDown(); check(releaseFirst.await(5, TimeUnit.SECONDS)) }
                            reply(controlEpoch)
                        }
                        request.method == "PUT" && request.path?.endsWith("/state") == true -> {
                            val snapshot = connectedJson.decodeFromString<ReceiverSnapshot>(request.body.readUtf8())
                            publishedEpochs += snapshot.fence.controlEpoch
                            snapshotSequence = snapshot.sequence
                            if (snapshot.fence.controlEpoch == 92L) finalPublished.complete(Unit)
                            reply(snapshot)
                        }
                        request.path?.contains("/commands?after=") == true -> reply(CommandEventPage(emptyList(), 0))
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            val authority = CompanionAuthority(origin, endpoint.accountId.value, "login", "pub", endpoint.serverAuthSessionId.value,
                endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, origin, "fixture-never-live", { true }),
                OkHttpClient(), CompanionCommandJournal(directory.resolve("commands").toFile()))
            root = AndroidReceiverRuntimeRoot(host, process, ReceiverExecutionFileStore({ directory.resolve("executions") }),
                { endpoint }, { false }, ReceiverPlatform.AndroidPhone, { System.nanoTime() / 1_000_000 },
                ordinaryOwner = { _, _ -> null }, resolvePreparedRoute = { null }, prepareTarget = { false }, installed = {},
                retainEnrollment = { facts, _ ->
                    observedFacts += facts.controlEpoch to facts.localSequence
                    if (facts.controlEpoch == 90L) enrolled.complete(Unit)
                })
            withContext(main) { root.bind(client, null, receiver.incarnation) }
            withTimeout(5000) { enrolled.await() }
            // These trusted hook inputs model two successive local intents while the first original POST is pending.
            withContext(main) { root.localMutation(1) }
            assertTrue(withContext(Dispatchers.IO) { firstLocal.await(5, TimeUnit.SECONDS) })
            withContext(main) { root.localMutation(2) }
            assertEquals(1, requests.size)
            releaseFirst.countDown()
            withTimeout(5000) { finalPublished.await() }
            assertEquals(listOf(LocalSupersession(90, 41), LocalSupersession(91, 42)), requests.toList())
            assertEquals(listOf(90L to 40L, 91L to 41L, 92L to 42L), observedFacts.toList())
            assertFalse(publishedEpochs.contains(91L))
            assertTrue(publishedEpochs.contains(92L))
            assertTrue("Live connection exclusively owns registration", registrations.isEmpty())
        } finally {
            releaseFirst.countDown(); withContext(main) { root?.close(); host.close() }; process.coroutineContext[Job]?.cancelAndJoin()
            server.shutdown(); Dispatchers.resetMain(); main.close(); directory.toFile().deleteRecursively()
        }
    }

    @Test fun changedPublicationRetainsTheOriginalLocalEventAndSettlesOnlyTheNewOwnReceiver() = runBlocking {
        val main = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        Dispatchers.setMain(main)
        val process = CoroutineScope(SupervisorJob() + main)
        val directory = Files.createTempDirectory("receiver-root-publication-")
        val server = MockWebServer()
        val host = PlaybackSessionHost({ error("No legacy viewer") }, MutableStateFlow(0),
            { error("No media allocation or decoder is requested") }, ownerScope = process)
        val firstLocal = CountDownLatch(1)
        val releaseFirst = CountDownLatch(1)
        var root: AndroidReceiverRuntimeRoot? = null
        try {
            server.start()
            val origin = server.url("/").toString().trimEnd('/')
            val originalEndpoint = rxEndpoint().copy(serverOrigin = origin)
            var endpoint = originalEndpoint
            val time = "2026-10-14T14:00:00Z"
            fun receiver(incarnation: WireUuid) = ReceiverPresence(incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId,
                "fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T14:03:00Z", PresenceState.Fresh)
            val originalReceiver = receiver(rxId(8))
            val replacementReceiver = receiver(rxId(18))
            val capability = PresenceCapabilities(1, true, true, emptyList(), false, false, 60, 180, 60, 64, 64, 30, 256, time)
            val service = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), emptyList(), true, true, false, false, 64, 64, 15, 15)
            val events = CopyOnWriteArrayList<Pair<String, LocalSupersession>>()
            val registrations = CopyOnWriteArrayList<RegisterReceiver>()
            val published = CopyOnWriteArrayList<ReceiverSnapshot>()
            val firstEnrollment = CompletableDeferred<Unit>()
            val replacementPublished = CompletableDeferred<Unit>()
            val replacementSettled = java.util.concurrent.atomic.AtomicBoolean(false)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    return when {
                        request.path == "/api/v1/companion/capabilities" -> reply(capability)
                        request.path == "/api/v1/companion/connected/capabilities" -> reply(service)
                        request.path == "/api/v1/companion/receivers/current" -> reply<ReceiverPresence?>(if (endpoint == originalEndpoint) originalReceiver else replacementReceiver)
                        request.path == "/api/v1/companion/receivers" -> {
                            registrations += connectedJson.decodeFromString<RegisterReceiver>(request.body.readUtf8())
                            reply(if (registrations.size == 1) originalReceiver else replacementReceiver)
                        }
                        request.path?.endsWith("/enrollment") == true -> {
                            if (request.path!!.contains(originalReceiver.incarnation.value)) reply(ReceiverEnrollment(1, originalReceiver, 90, 40, null, time))
                            else reply(ReceiverEnrollment(1, replacementReceiver, if (replacementSettled.get()) 51 else 50,
                                if (replacementSettled.get()) 401 else 400, null, time))
                        }
                        request.path?.endsWith("/local-events") == true -> {
                            val event = connectedJson.decodeFromString<LocalSupersession>(request.body.readUtf8())
                            events += request.path!! to event
                            if (request.path!!.contains(originalReceiver.incarnation.value)) {
                                firstLocal.countDown(); check(releaseFirst.await(5, TimeUnit.SECONDS)); reply(91L)
                            } else {
                                assertEquals(LocalSupersession(50, 401), event)
                                replacementSettled.set(true); reply(51L)
                            }
                        }
                        request.method == "PUT" && request.path?.endsWith("/state") == true -> {
                            val snapshot = connectedJson.decodeFromString<ReceiverSnapshot>(request.body.readUtf8())
                            published += snapshot
                            if (snapshot.fence.incarnation == replacementReceiver.incarnation) replacementPublished.complete(Unit)
                            reply(snapshot)
                        }
                        request.path?.contains("/commands?after=") == true -> reply(CommandEventPage(emptyList(), 0))
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            fun client(owner: ReceiverEndpointIdentity) = ConnectedCompanionClient(
                CompanionHttpBinding(CompanionAuthority(origin, owner.accountId.value, "login", owner.serverAuthSessionId.value,
                    owner.serverAuthSessionId.value, owner.deviceSessionId.value, owner.clientDeviceId.value), origin, "fixture-never-live", { endpoint == owner }),
                OkHttpClient(), CompanionCommandJournal(directory.resolve("commands-${owner.serverAuthSessionId.value}").toFile()))
            val originalClient = client(originalEndpoint)
            root = AndroidReceiverRuntimeRoot(host, process, ReceiverExecutionFileStore({ directory.resolve("executions") }),
                { endpoint }, { false }, ReceiverPlatform.AndroidPhone, { System.nanoTime() / 1_000_000 },
                ordinaryOwner = { _, _ -> null }, resolvePreparedRoute = { null }, prepareTarget = { false }, installed = {},
                retainEnrollment = { facts, _ -> if (facts.receiver.incarnation == originalReceiver.incarnation) firstEnrollment.complete(Unit) })
            withContext(main) { root.bind(originalClient, null, originalReceiver.incarnation) }
            withTimeout(5000) { firstEnrollment.await() }
            withContext(main) { root.localMutation(1) }
            assertTrue(withContext(Dispatchers.IO) { firstLocal.await(5, TimeUnit.SECONDS) })
            withContext(main) {
                endpoint = originalEndpoint.copy(serverAuthSessionId = rxId(66))
                root.bind(client(endpoint), null, replacementReceiver.incarnation)
            }
            withTimeout(5000) { replacementPublished.await() }
            assertTrue("Durable runtime adopts each live incarnation", registrations.isEmpty())
            assertEquals(listOf(LocalSupersession(90, 41), LocalSupersession(50, 401)), events.map { it.second })
            assertTrue(events[0].first.contains(originalReceiver.incarnation.value))
            assertTrue(events[1].first.contains(replacementReceiver.incarnation.value))
            assertTrue(published.filter { it.fence.incarnation == replacementReceiver.incarnation }.all { it.fence.controlEpoch == 51L })
            releaseFirst.countDown()
        } finally {
            releaseFirst.countDown(); withContext(main) { root?.close(); host.close() }; process.coroutineContext[Job]?.cancelAndJoin()
            server.shutdown(); Dispatchers.resetMain(); main.close(); directory.toFile().deleteRecursively()
        }
    }
}
