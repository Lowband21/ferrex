@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.*
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.time.Instant
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicReference

/** The production socket feeds the service dispatcher and reads native results.
 * The media fixture uses a real Media3 playback queue, with controlled source facts. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class LivePlaybackConnectionTest {
    @Test fun stopOfAnAuthorizedUnobservedReturnUsesOwnershipWhileOtherControlsAndStaleOwnerRemainFenced() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val host = PlaybackSessionHost({ error("No playback source") }, MutableStateFlow(0), { error("Stop must not allocate a player") }, ownerScope = backgroundScope)
        val session = PlaybackSessionFence(rxId(90), 3)
        val authority = ReceiverPlaybackAuthority(rxId(8), 4, session, rxContext())
        val results = mutableMapOf<WireUuid, LiveOutcome>()
        var stopped = 0
        val target = LivePlaybackTarget(host, backgroundScope, { 100 }, {}, { id, outcome, _ -> results[id] = outcome },
            { authority }, { _, _ -> stopped++; true })
        try {
            target.connected()
            val original = LiveServerMessage.Execute(rxId(91), rxId(92), authority.incarnation, "2026-10-14T12:00:05Z",
                LiveControl.Stop, session, authority.controlEpoch)
            target.execute(original.copy(id = rxId(93), session = session.copy(ownershipRevision = 2)), 1000); runCurrent()
            assertEquals(LiveOutcome.Rejected, results[rxId(93)]); assertEquals(0, stopped)
            target.execute(original.copy(id = rxId(94), action = LiveControl.Pause), 1000); runCurrent()
            assertEquals(LiveOutcome.Rejected, results[rxId(94)]); assertEquals(0, stopped)
            target.execute(original.copy(id = rxId(95), session = null, controlEpoch = 0), 1000); runCurrent()
            assertEquals(LiveOutcome.Rejected, results[rxId(95)]); assertEquals(0, stopped)
            target.execute(original, 1000); runCurrent()
            assertEquals(1, stopped); assertEquals(LiveOutcome.Observed, results[original.id]); assertNull(host.player)
            target.execute(original, 1000); runCurrent(); assertEquals(1, stopped)
        } finally { target.disconnected(); host.close(); Dispatchers.resetMain() }
    }

    @Test fun socketControlsAndLocalInputsShareNativeOwnerAcrossTitleChangesAndDisconnect() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val changes = MutableStateFlow(0)
        val queues = mutableListOf<ExoPlayer>()
        val effects = mutableListOf<String>()
        val received = CopyOnWriteArrayList<LiveClientMessage>()
        val socket = AtomicReference<WebSocket?>()
        var playing = true; var volume = 0.6f; var position = 12_000L
        var loads = 0
        var holdSeek = false
        var settleSeek: (() -> Unit)? = null
        var replaceOnPause: (() -> Unit)? = null
        val host = PlaybackSessionHost({ error("No legacy playback owner") }, changes, {
            val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build().also(queues::add)
            lateinit var events: SessionPlayer.Events
            var ready = false
            var released = false
            val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE)
                .add(Player.COMMAND_GET_VOLUME).add(Player.COMMAND_SET_VOLUME).add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
            val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
                "getApplicationLooper" -> queue.applicationLooper
                "getPlaybackLooper" -> queue.playbackLooper
                "createMessage" -> {
                    check(!released) { "A released player cannot witness new queue work" }
                    queue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
                }
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getPlaybackState" -> if (ready) Player.STATE_READY else Player.STATE_IDLE
                "getCurrentPosition" -> position
                "getDuration" -> 100_000L
                "getVolume" -> volume
                "getPlayWhenReady", "isPlaying" -> playing
                "getPlayerError" -> null
                "play", "pause", "setPlayWhenReady" -> {
                    playing = if (method.name == "setPlayWhenReady") args!![0] as Boolean else method.name == "play"
                    effects += if (playing) "play" else "pause"; events.changed()
                    if (!playing) { events.paused(); replaceOnPause?.let { replaceOnPause = null; it() } }
                    null
                }
                "setVolume" -> { volume = args!![0] as Float; effects += "volume:$volume"; events.changed(); null }
                "seekTo" -> {
                    position = args!!.last() as Long; effects += "seek:$position"
                    if (holdSeek) { ready = false; settleSeek = { ready = true; events.changed() } }
                    events.changed(); null
                }
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            } } as ExoPlayer
            object : SessionPlayer {
                override val media3 = native
                override val positionMs get() = position
                override val durationMs = 100_000L
                override val playing get() = native.isPlaying
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { loads++; ready = true; events.changed() }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() { released = true; queue.release(); queues.remove(queue) }
            }
        }, ownerScope = backgroundScope)
        val server = MockWebServer()
        fun id() = WireUuid(UUID.randomUUID().toString())
        val own = LiveTarget(LiveTargetKey(id(), id(), id()), ReceiverPresence(id(), id(), id(), "Receiver", ReceiverPlatform.AndroidTv,
            1, Instant.now().plusSeconds(30).toString(), PresenceState.Fresh)).let { it.copy(receiver = it.receiver.copy(clientDeviceId = it.key.clientDeviceId)) }
        fun WebSocket.push(message: LiveServerMessage) { check(send(liveJson.encodeToString(message))) }
        server.enqueue(MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) { socket.set(webSocket) }
            override fun onMessage(webSocket: WebSocket, text: String) {
                val message = liveJson.decodeFromString<LiveClientMessage>(text); received += message
                when (message) {
                    is LiveClientMessage.Hello -> webSocket.push(LiveServerMessage.Welcome(1, id(), own, Instant.now().toString()))
                    LiveClientMessage.Ping -> webSocket.push(LiveServerMessage.Pong(Instant.now().toString()))
                    else -> Unit
                }
            }
        }))
        server.start()
        lateinit var connection: LiveCompanionConnection
        val now = { android.os.SystemClock.elapsedRealtime() }
        val target = LivePlaybackTarget(host, backgroundScope, now, { connection.publish(it) }, { id, outcome, sequence -> connection.result(id, outcome, sequence) })
        connection = LiveCompanionConnection(backgroundScope, OkHttpClient(), now, ReceiverPlatform.AndroidTv, { null }, {
            when (it) { is LiveServerMessage.Welcome -> target.connected(); is LiveServerMessage.Cancel -> target.cancel(it.id); else -> Unit }
        }, target::disconnected, target::execute)
        suspend fun awaitCondition(check: () -> Boolean) {
            val deadline = System.nanoTime() + 8_000_000_000L
            while (!check() && System.nanoTime() < deadline) { runCurrent(); Thread.sleep(5) }
            assertTrue("Production connection/native queue did not settle: $received", check())
        }
        fun states() = received.filterIsInstance<LiveClientMessage.Publish>().map { it.state }
        fun send(action: LiveControl): WireUuid {
            val command = id()
            socket.get()!!.push(LiveServerMessage.Execute(command, id(), own.receiver.incarnation, Instant.now().plusSeconds(5).toString(), action))
            return command
        }
        suspend fun result(command: WireUuid, outcome: LiveOutcome = LiveOutcome.Observed) {
            awaitCondition { received.filterIsInstance<LiveClientMessage.Result>().any { it.id == command } }
            val result = received.filterIsInstance<LiveClientMessage.Result>().single { it.id == command }
            assertEquals(outcome, result.outcome)
            if (outcome == LiveOutcome.Observed) assertTrue(states().any { it.sequence == result.stateSequence })
        }
        fun launch(): PlaybackExecution {
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val binding = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource {
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", 0, 60))
            })
            return PlaybackExecution(ServiceIssuedPlaybackContext(rxContext(), 5), route, binding, changes)
        }
        try {
            val origin = server.url("/").toString().trimEnd('/')
            connection.bind(CompanionHttpBinding(CompanionAuthority(origin, own.key.accountId.value, "login", "publication", id().value,
                own.receiver.deviceSessionId.value, own.key.clientDeviceId.value), origin, "fixture-token") { true })
            awaitCondition { states().any { it.state == RuntimeState.Idle } }
            assertEquals(0, loads)
            assertTrue(host.launchExecution(launch())); runCurrent()
            awaitCondition { states().any { it.state == RuntimeState.Playing } }
            val firstGeneration = host.nativeGeneration
            result(send(LiveControl.Pause)); assertFalse(playing)
            // A paused local seek must push a confirmed result without waiting
            // for the one-second timer (test scheduler time is not advanced).
            host.screenPlayer!!.seekTo(18_000); runCurrent()
            awaitCondition { states().last().position?.positionMs == 18_000L }
            host.screenPlayer!!.play(); runCurrent()
            awaitCondition { states().last().state == RuntimeState.Playing }
            result(send(LiveControl.Volume(900))); assertEquals(0.9f, volume)
            host.screenPlayer!!.volume = 0.4f; runCurrent()
            awaitCondition { states().last().volume?.level == 400 }
            result(send(LiveControl.Seek(firstGeneration, 25_000))); assertEquals(25_000L, position)
            assertEquals(listOf("pause", "seek:18000", "play", "volume:0.9", "volume:0.4", "seek:25000"), effects)
            // Periodic durable publication reads the same native owner. Hold its
            // real playback-queue barrier while socket and local controls arrive:
            // sampling must neither reject them nor claim completion early.
            val receiverScope = rxScope()
            val facts = ReceiverEnrollmentFacts(receiverScope.endpoint,
                ReceiverPresence(receiverScope.incarnation, receiverScope.endpoint.deviceSessionId,
                    receiverScope.endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidTv,
                    1, Instant.now().plusSeconds(30).toString(), PresenceState.Fresh),
                receiverScope.controlEpoch, 0, null, Instant.now().toString())
            val snapshots = ReceiverNativeSnapshotOwner(host, receiverScope, facts, backgroundScope)
            val nativePort = Media3ReceiverNativePort(host, snapshots)
            val releaseQueue = java.util.concurrent.CountDownLatch(1)
            val queueEntered = java.util.concurrent.CountDownLatch(1)
            try {
                val native = host.player as ExoPlayer
                native.createMessage { _, _ -> queueEntered.countDown(); releaseQueue.await() }
                    .setLooper(native.playbackLooper).send()
                assertTrue(queueEntered.await(5, java.util.concurrent.TimeUnit.SECONDS))
                val sampling = backgroundScope.async { nativePort.refreshPosition() }
                runCurrent()
                assertFalse(sampling.isCompleted)
                val pauseDuringSample = send(LiveControl.Pause)
                awaitCondition { !playing }
                host.screenPlayer!!.volume = 0.5f; runCurrent()
                assertEquals(0.5f, volume)
                assertTrue(received.none { it is LiveClientMessage.Result && it.id == pauseDuringSample })
                releaseQueue.countDown()
                result(pauseDuringSample)
                awaitCondition { sampling.isCompleted }
                assertNull(sampling.await()) // The actual human volume input fences this earlier receiver observation.
                val fresh = ReceiverNativeSnapshotOwner(host, receiverScope.copy(controlEpoch = receiverScope.controlEpoch + 1),
                    facts.copy(controlEpoch = facts.controlEpoch + 1, settledLocalIntentSequence = host.localMutationSequence), backgroundScope)
                assertNotNull(fresh.snapshot()); fresh.close()
            } finally { releaseQueue.countDown(); snapshots.close() }
            host.screenPlayer!!.play(); runCurrent()
            // An old position within the seek tolerance is not a new native
            // observation. Withhold readiness until the native seek settles.
            holdSeek = true
            val buffered = send(LiveControl.Seek(firstGeneration, 25_500))
            awaitCondition { states().last().state == RuntimeState.Loading }
            runCurrent(); Thread.sleep(50)
            assertTrue(received.none { it is LiveClientMessage.Result && it.id == buffered })
            holdSeek = false; requireNotNull(settleSeek).invoke(); runCurrent()
            advanceTimeBy(25); runCurrent()
            result(buffered)
            val oldView = host.screenPlayer!!
            assertTrue(host.launchExecution(launch())); runCurrent()
            val generation = host.nativeGeneration
            // Source replacement releases the original real Media3 queue.
            // Its already-issued barriers remain the drain witnesses; a drain
            // cannot enqueue another message on that retired player.
            nativePort.joinDispatchBarrier()
            assertNotEquals(firstGeneration, generation)
            awaitCondition { states().last().generation == generation }
            oldView.seekTo(99_000); assertEquals(25_500L, position)
            result(send(LiveControl.Seek(firstGeneration, 80_000)), LiveOutcome.Rejected)
            // Replace A after its setter, before its observation. B's paused state cannot confirm A's command.
            var replacedBeforeObservation = false
            replaceOnPause = { replacedBeforeObservation = true; assertTrue(host.launchExecution(launch())) }
            result(send(LiveControl.Pause), LiveOutcome.Rejected)
            assertTrue(replacedBeforeObservation)
            result(send(LiveControl.Pause)); assertFalse(playing)
            val gate = CompletableDeferred<Boolean>()
            var transfer = true
            var resolving = false
            host.transferResolutionRequired = { transfer }
            host.resolveTransferForInput = { resolving = true; gate.await() }
            val held = send(LiveControl.Play)
            awaitCondition { resolving && received.none { it is LiveClientMessage.Result && it.id == held } && effects.last() == "pause" }
            // Replace A while its generationless Play is deferred. The late input must not execute on B.
            assertFalse(host.launchExecution(launch()))
            transfer = false
            assertTrue(host.launchExecution(launch())); runCurrent()
            val effectsBeforeResolution = effects.toList()
            gate.complete(true); runCurrent()
            result(held, LiveOutcome.Rejected)
            assertEquals(effectsBeforeResolution, effects)
            assertFalse(playing)
            // A disconnected command also cannot execute when a later transfer gate opens.
            val disconnectGate = CompletableDeferred<Boolean>()
            transfer = true; resolving = false
            host.resolveTransferForInput = { resolving = true; disconnectGate.await() }
            val disconnected = send(LiveControl.Play)
            awaitCondition { resolving && received.none { it is LiveClientMessage.Result && it.id == disconnected } }
            connection.close(); runCurrent(); transfer = false; disconnectGate.complete(true); runCurrent()
            assertFalse("Disconnected input must never execute after its transfer gate opens", playing)
            assertEquals(4, loads)
        } finally { connection.close(); target.disconnected(); host.close(); queues.forEach { it.release() }; server.close(); Dispatchers.resetMain() }
    }
}
