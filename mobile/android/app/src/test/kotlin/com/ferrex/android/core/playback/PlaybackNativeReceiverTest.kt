@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.os.Looper
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PlaybackNativeReceiverTest {
    private val dispatcher = StandardTestDispatcher()
    private val context = object : PlaybackContext { override val kind = PlaybackContextKind.PersonalChannel }
    private val route = PlaybackRouteContract("file", "episode", BrowseMediaType.Episode, 0.0, false, "source")
    private val changes = MutableStateFlow(0)
    private var current = true
    private var play = true
    private var volume = 0.6f
    private var setters = 0
    private var throwOnSet = false
    private var reports = 0
    private var ends = 0
    private var exits = 0
    private val preparations = mutableListOf<PreparedPlayback>()
    private lateinit var events: SessionPlayer.Events
    private lateinit var host: PlaybackSessionHost
    private val commands = Player.Commands.Builder()
        .add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_GET_VOLUME).add(Player.COMMAND_SET_VOLUME)
        .add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
    private val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, args ->
        when (method.name) {
            "getApplicationLooper" -> Looper.getMainLooper()
            "getAvailableCommands" -> commands
            "isCommandAvailable" -> commands.contains(args!![0] as Int)
            "getPlayWhenReady", "isPlaying" -> play
            "getPlaybackState" -> Player.STATE_READY
            "getVolume" -> volume
            "getCurrentPosition" -> 12000L
            "getDuration" -> 100000L
            "getCurrentTracks" -> Tracks.EMPTY
            "setPlayWhenReady", "pause", "play" -> {
                setters++
                if (throwOnSet) throw IllegalStateException("Unknown after dispatch")
                play = if (method.name == "setPlayWhenReady") args!![0] as Boolean else method.name == "play"
                if (!play) events.paused()
                null
            }
            "setVolume" -> {
                setters++
                volume = args!![0] as Float
                events.changed()
                null
            }
            else -> null
        }
    } as Player

    @Before fun setup() {
        Dispatchers.setMain(dispatcher)
        host = PlaybackSessionHost({ null }, changes, {
            object : SessionPlayer {
                override val media3 = player
                override val positionMs = 12000L
                override val durationMs = 100000L
                override val playing get() = play
                override fun prepare(playback: PreparedPlayback) { preparations += playback; play = playback.playWhenReady; events.changed() }
                override fun listen(events: SessionPlayer.Events) { this@PlaybackNativeReceiverTest.events = events }
                override fun release() {}
            }
        })
    }
    @After fun cleanup() { host.close(); Dispatchers.resetMain() }

    private fun launch(startState: PlaybackStartState? = null) {
        assertTrue(host.launchExecution(PlaybackExecution(context, route, BoundPlaybackSession(
            null, null, null,
            object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                    reports++; return ApiResult.Success(Unit)
                }
            }, { current }, {}, {}, { _, _ -> exits++ },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", 12000, 60)) },
            ended = { _, _ -> ends++ },
        ), changes, startState)))
    }

    private fun runtimeTest(block: suspend TestScope.() -> Unit) = runTest(dispatcher) {
        try { block() } finally { host.close() }
    }

    @Test fun pausedPreparedHandoffRetainsDeviceVolumeAndSemanticPreferencesBeforeFirstPreparation() = runtimeTest {
        val preferences = PlaybackTrackPreferences("ja", "en", false)
        launch(PlaybackStartState(false, preferences)); runCurrent()
        assertFalse(play)
        assertEquals(preferences, preparations.single().trackPreferences)
        assertFalse(preparations.single().playWhenReady)
        assertEquals(0.6f, volume, 0.0001f)
        host.setVolume(0.35f)
        host.finish(authorized = false)
        launch(PlaybackStartState(false, preferences)); runCurrent()
        assertFalse(play)
        assertEquals(0.35f, volume, 0.0001f)
        assertEquals(0, reports)
    }

    @Test fun pauseAndVolumeRemainUsableWhileSourceChangingInputWaitsForTransferResolution() = runtimeTest {
        launch(); runCurrent()
        val resolution = kotlinx.coroutines.CompletableDeferred<Boolean>()
        host.transferResolutionRequired = { true }
        host.resolveTransferForInput = { resolution.await() }
        var sourceChanged = false
        host.dispatchOrdinary(changesSource = true) { sourceChanged = true }
        runCurrent()
        assertTrue(host.dispatchOrdinary(changesSource = false) { player.pause() })
        assertFalse(play)
        assertTrue(host.dispatchOrdinary(changesSource = false) { host.setVolume(0.25f) })
        assertEquals(0.25f, volume, 0.0001f)
        assertFalse(sourceChanged)
        resolution.complete(false); runCurrent()
        assertFalse(sourceChanged)
    }

    @Test fun passiveSnapshotsKeepControlsEligibleAndDispatchNeverClaimsObservation() = runtimeTest {
        launch(); runCurrent()
        val receiver = PlaybackNativeReceiver(host)
        val before = receiver.snapshots.value!!.eventSequence
        events.changed()
        assertTrue(receiver.snapshots.value!!.eventSequence > before)
        assertEquals(NativeDispatchResult.Dispatched, receiver.execute("execution", "operation", host.launchId, context,
            NativePlaybackAction.SetPlaying(false)) { current })
        assertFalse(play)
        assertEquals(NativeDispatchResult.AlreadyConsumed, receiver.execute("another-execution", "operation", host.launchId, context,
            NativePlaybackAction.SetPlaying(true)) { current })
        assertEquals(1, setters)
        assertFalse(play)
    }

    @Test fun finalAuthorityCheckAndGenerationMismatchCannotTouchTheEngine() = runtimeTest {
        launch(); runCurrent()
        val receiver = PlaybackNativeReceiver(host)
        var checks = 0
        assertEquals(NativeDispatchResult.Rejected, receiver.execute("e", "o", host.launchId, context,
            NativePlaybackAction.SetPlaying(false)) { ++checks == 1 })
        assertEquals(NativeDispatchResult.Rejected, receiver.execute("e2", "o2", host.launchId - 1, context,
            NativePlaybackAction.SetPlaying(false)) { true })
        assertEquals(0, setters)
        current = false // Before the asynchronous revocation collector has run.
        assertNull(receiver.currentSnapshot())
    }

    @Test fun setterFailureRemainsConsumedAndRequestedSeekCannotBeConfirmed() = runtimeTest {
        launch(); runCurrent()
        val receiver = PlaybackNativeReceiver(host)
        throwOnSet = true
        assertThrows(IllegalStateException::class.java) {
            receiver.execute("e", "o", host.launchId, context, NativePlaybackAction.SetPlaying(false)) { true }
        }
        throwOnSet = false
        assertEquals(NativeDispatchResult.AlreadyConsumed, receiver.execute("e", "o", host.launchId, context,
            NativePlaybackAction.SetPlaying(false)) { true })
        assertEquals(NativeDispatchResult.Unsupported, receiver.execute("seek-e", "seek-o", host.launchId, context,
            NativePlaybackAction.Seek(80000)) { true })
        assertEquals(1, setters)
        assertEquals(0, ends)
    }

    @Test fun muteUsesPlayerVolumeAndRestoresItsActualPreviousValue() = runtimeTest {
        launch(); runCurrent()
        val receiver = PlaybackNativeReceiver(host)
        assertEquals(NativeDispatchResult.Dispatched, receiver.execute("mute-e", "mute-o", host.launchId, context,
            NativePlaybackAction.SetMuted(true)) { true })
        assertEquals(0f, volume)
        assertTrue(receiver.snapshots.value!!.muted)
        receiver.execute("unmute-e", "unmute-o", host.launchId, context, NativePlaybackAction.SetMuted(false)) { true }
        assertEquals(0.6f, volume)
        assertFalse(receiver.snapshots.value!!.muted)
    }

    @Test fun retainedScreenPlayerCannotReplayACompletedTicketOrActAfterReplacement() = runtimeTest {
        launch(); runCurrent()
        val old = host.screenPlayer!!
        events.ended()
        old.play()
        assertEquals(0, setters)
        launch(); runCurrent()
        old.pause()
        assertEquals(0, setters)
        val fresh = host.screenPlayer!!
        fresh.pause()
        assertEquals(1, setters)
        current = false
        fresh.play()
        assertEquals(1, setters)
    }

    @Test fun ordinaryInputsShareOwnershipUntilAnActualSourceChange() = runtimeTest {
        launch(); runCurrent()
        val generation = host.nativeGeneration
        var fenced = false
        host.onLocalMutation = { generation, sequence ->
            assertEquals(host.nativeGeneration, generation)
            assertEquals(1L, sequence)
            assertEquals(2, setters)
            fenced = true
        }
        host.screenPlayer!!.volume = 0.9f
        host.screenPlayer!!.pause()
        assertFalse(fenced)
        assertEquals(2, setters)
        assertEquals(0L, host.localMutationSequence)
        assertEquals(generation, host.nativeGeneration)
        host.finish()
        assertTrue(fenced)
        assertEquals(1L, host.localMutationSequence)
        assertTrue(host.nativeGeneration > generation)
    }

    @Test fun nativeObservationBlocksPublicSettersUntilItsExactQueueWitnessIsCaptured() = runtimeTest {
        launch(); runCurrent()
        val screen = host.screenPlayer!!
        val token = host.beginNativeObservation(host.launchId, context)!!
        screen.volume = 0.9f
        screen.pause()
        assertEquals(0, setters)
        assertFalse(host.notificationControlsCurrent)
        host.endNativeObservation(token)
        screen.volume = 0.8f
        assertEquals(1, setters)
        assertTrue(host.notificationControlsCurrent)
    }

    @Test fun retryWaitsForNativeObservationThenRotatesPreparationWithoutChangingIssuedContext() = runtimeTest {
        launch(); runCurrent()
        val issuedContext = host.context
        val previousGeneration = host.nativeGeneration
        host.receiverActualPositions.sampled(previousGeneration, 12000, 100000)
        val oldToken = host.beginNativeObservation(host.launchId, context)!!
        host.retry(host.launchId); runCurrent()
        assertEquals(previousGeneration, host.nativeGeneration)
        assertFalse(host.notificationControlsCurrent)
        host.endNativeObservation(oldToken)
        host.retry(host.launchId); runCurrent()
        assertTrue(host.nativeGeneration > previousGeneration)
        assertSame(issuedContext, host.context)
        assertNull(host.receiverActualPositions.retained(host.nativeGeneration))
        assertTrue(host.notificationControlsCurrent)
        val freshToken = host.beginNativeObservation(host.launchId, context)!!
        host.endNativeObservation(oldToken)
        assertFalse(host.notificationControlsCurrent)
        host.endNativeObservation(freshToken)
        assertTrue(host.notificationControlsCurrent)
    }

    @Test fun nativeObservationFromAnOldGenerationCannotFenceOrUnlockTheReplacement() = runtimeTest {
        launch(); runCurrent()
        val previousGeneration = host.nativeGeneration
        val old = host.beginNativeObservation(host.launchId, context)!!
        launch(); runCurrent()
        assertTrue(host.nativeGeneration > previousGeneration)
        assertTrue(host.notificationControlsCurrent)
        val currentToken = host.beginNativeObservation(host.launchId, context)!!
        host.endNativeObservation(old)
        assertFalse(host.notificationControlsCurrent)
        host.endNativeObservation(currentToken)
        assertTrue(host.notificationControlsCurrent)
    }

    @Test fun transferQuiescenceRequiresFreshPausedEventAndNeverWritesCompletion() = runtimeTest {
        launch(); runCurrent()
        assertTrue(host.quiesceForTransfer(host.launchId, context))
        assertFalse(host.retireTransferred(host.launchId, context)) // Setter return alone is not the source witness.
        events.ended(); runCurrent()
        advanceTimeBy(10000); runCurrent()
        assertEquals(0, reports)
        assertEquals(0, ends)
        events.changed()
        assertTrue(host.retireTransferred(host.launchId, context))
        assertNull(host.activeRoute)
        assertEquals(0, exits)
        assertEquals(0, ends)
    }
}
