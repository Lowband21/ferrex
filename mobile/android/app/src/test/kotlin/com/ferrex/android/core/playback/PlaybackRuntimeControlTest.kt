@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.os.Looper
import androidx.media3.common.Player
import androidx.media3.common.PlaybackParameters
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
class PlaybackRuntimeControlTest {
    private val dispatcher = StandardTestDispatcher()
    private val context = object : PlaybackContext { override val kind = PlaybackContextKind.PersonalChannel }
    private val route = PlaybackRouteContract("file", "episode", BrowseMediaType.Episode, 0.0, false, "source")
    private val changes = MutableStateFlow(0)
    private var current = true
    private var play = true
    private var volume = 0.6f
    private var parameters = PlaybackParameters.DEFAULT
    private var setters = 0
    private var throwOnSet = false
    private var nativeState = Player.STATE_READY
    private var nativeSeeks = 0
    private var reports = 0
    private var ends = 0
    private var exits = 0
    private val preparations = mutableListOf<PreparedPlayback>()
    private lateinit var events: SessionPlayer.Events
    private lateinit var host: PlaybackSessionHost
    private val commands = Player.Commands.Builder()
        .add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_SEEK_TO_DEFAULT_POSITION).add(Player.COMMAND_GET_VOLUME).add(Player.COMMAND_SET_VOLUME)
        .add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).add(Player.COMMAND_SET_SPEED_AND_PITCH).build()
    private val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, args ->
        when (method.name) {
            "getApplicationLooper" -> Looper.getMainLooper()
            "getAvailableCommands" -> commands
            "isCommandAvailable" -> commands.contains(args!![0] as Int)
            "getPlayWhenReady", "isPlaying" -> play
            "getPlaybackState" -> nativeState
            "getCurrentMediaItemIndex" -> 0
            "seekToDefaultPosition" -> { nativeSeeks++; nativeState = Player.STATE_READY; null }
            "getVolume" -> volume
            "getPlaybackParameters" -> parameters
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
            "setPlaybackParameters" -> {
                setters++
                parameters = args!![0] as PlaybackParameters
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
                override fun listen(events: SessionPlayer.Events) { this@PlaybackRuntimeControlTest.events = events }
                override fun release() {}
            }
        })
    }
    @After fun cleanup() { host.close(); Dispatchers.resetMain() }

    private fun launch(startState: PlaybackStartState? = null, replay: ((() -> Boolean, (String?) -> Unit) -> Boolean)? = null) {
        assertTrue(host.launchExecution(PlaybackExecution(context, route, BoundPlaybackSession(
            null, null, null,
            object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                    reports++; return ApiResult.Success(Unit)
                }
            }, { current }, {}, {}, { _, _ -> exits++ },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", 12000, 60)) },
            ended = { _, _ -> ends++ }, replay = replay,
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

    @Test fun allInputsUseNativeRuntimeAndSubmissionDoesNotClaimObservation() = runtimeTest {
        launch(); runCurrent()
        val before = host.currentEngineSnapshot()!!
        var result: PlaybackControlResult? = null
        assertTrue(host.dispatchControl(PlaybackControl.SetPlaying(false), completed = { result = it }))
        assertEquals(PlaybackControlResult.Applied, result)
        assertFalse(play)
        // The native event is a separate fact from successful setter submission.
        assertEquals(before.eventSequence, host.currentEngineSnapshot()!!.eventSequence)
        events.changed()
        assertTrue(host.currentEngineSnapshot()!!.eventSequence > before.eventSequence)
        assertFalse(host.currentEngineSnapshot()!!.playing)
    }

    @Test fun staleGenerationAndRevokedAuthorityCannotTouchTheEngine() = runtimeTest {
        launch(); runCurrent()
        assertFalse(host.dispatchControl(PlaybackControl.SetPlaying(false), host.nativeGeneration - 1))
        assertFalse(host.dispatchControl(PlaybackControl.SetPlaying(false), stillCurrent = { false }))
        assertEquals(0, setters)
        current = false
        assertFalse(host.dispatchControl(PlaybackControl.SetPlaying(false)))
        assertNull(host.currentEngineSnapshot())
    }

    @Test fun failedSetterReportsUnknownEffectWithoutInventingPlaybackObservation() = runtimeTest {
        launch(); runCurrent()
        throwOnSet = true
        var result: PlaybackControlResult? = null
        assertTrue(host.dispatchControl(PlaybackControl.SetPlaying(false), completed = { result = it }))
        assertEquals(PlaybackControlResult.EffectUnknown, result)
        assertEquals(1, setters)
        assertTrue(host.currentEngineSnapshot()!!.playing)
        assertEquals(0, ends)
    }

    @Test fun muteUsesPlayerVolumeAndRestoresItsActualPreviousValue() = runtimeTest {
        launch(); runCurrent()
        assertTrue(host.dispatchControl(PlaybackControl.Muted(true)))
        assertEquals(0f, volume)
        assertTrue(host.currentEngineSnapshot()!!.muted)
        assertTrue(host.dispatchControl(PlaybackControl.Muted(false)))
        assertEquals(0.6f, volume)
        assertFalse(host.currentEngineSnapshot()!!.muted)
    }

    @Test fun waitingInputCannotFollowAReplacementGeneration() = runtimeTest {
        launch(); runCurrent()
        var needsResolution = true
        val resolution = kotlinx.coroutines.CompletableDeferred<Boolean>()
        host.transferResolutionRequired = { needsResolution }
        host.resolveTransferForInput = { resolution.await() }
        var result: PlaybackControlResult? = null
        host.dispatchControl(PlaybackControl.SetPlaying(true), completed = { result = it }); runCurrent()
        needsResolution = false
        host.finish(authorized = false); launch(); runCurrent()
        resolution.complete(true); runCurrent()
        assertEquals(PlaybackControlResult.Rejected, result)
        assertEquals(0, setters)
    }

    @Test fun priorityStopRejectsQueuedInputAndLateResolutionCannotRestartPlayback() = runtimeTest {
        launch(); runCurrent()
        val resolution = kotlinx.coroutines.CompletableDeferred<Boolean>()
        host.transferResolutionRequired = { true }
        host.resolveTransferForInput = { resolution.await() }
        var result: PlaybackControlResult? = null
        host.dispatchControl(PlaybackControl.SetPlaying(true), completed = { result = it }); runCurrent()
        host.stopImmediately()
        resolution.complete(true); runCurrent()
        assertEquals(PlaybackControlResult.Rejected, result)
        assertNull(host.player)
        assertEquals(0, setters)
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

    @Test fun media3EndedPlayUsesOneFreshReplayAndNeverSeeksTheRetiredViewing() = runtimeTest {
        var requests = 0
        var currentReplay: (() -> Boolean)? = null
        var complete: ((String?) -> Unit)? = null
        launch(replay = { current, done -> requests++; currentReplay = current; complete = done; true }); runCurrent()
        nativeState = Player.STATE_ENDED; events.ended()
        val original = host.screenPlayer!!
        val generation = host.nativeGeneration
        androidx.media3.common.util.Util.handlePlayButtonAction(original)
        assertEquals(1, requests); assertEquals(0, nativeSeeks); assertEquals(0, setters)
        assertEquals(generation, host.nativeGeneration); assertEquals(1, ends)
        assertTrue(currentReplay!!())
        launch(); runCurrent()
        assertFalse(currentReplay!!())
        complete!!("Old replay failure")
        assertNull(host.controlProblem.value)
        original.seekToDefaultPosition(); original.play()
        assertEquals(1, requests); assertEquals(0, nativeSeeks)
    }

    @Test fun aCompletedViewingWithoutReplayAuthorityCannotBypassItsFenceThroughDefaultSeek() = runtimeTest {
        launch(); runCurrent(); nativeState = Player.STATE_ENDED; events.ended()
        androidx.media3.common.util.Util.handlePlayButtonAction(host.screenPlayer!!)
        assertEquals(0, nativeSeeks); assertEquals(0, setters); assertEquals(1, ends)
    }

    @Test fun localPauseResumePauseCannotHideInTheSameNativeGeneration() = runtimeTest {
        launch(); runCurrent()
        val generation = host.nativeGeneration
        val sequences = mutableListOf<Long>()
        host.onLocalMutation = { _, sequence -> sequences += sequence }
        host.screenPlayer!!.pause(); host.screenPlayer!!.play(); host.screenPlayer!!.pause()
        assertFalse(play); assertEquals(generation, host.nativeGeneration)
        assertEquals(listOf(1L, 2L, 3L), sequences); assertEquals(3, setters)
    }

    @Test fun localInputsFenceBeforeEachSetterWhileReceiverControlsPreserveTheirAuthority() = runtimeTest {
        launch(); runCurrent()
        val generation = host.nativeGeneration
        val fences = mutableListOf<Pair<Long, Int>>()
        host.onLocalMutation = { actual, sequence -> assertEquals(generation, actual); fences += sequence to setters }
        host.screenPlayer!!.volume = 0.9f
        host.screenPlayer!!.pause()
        assertEquals(listOf(1L to 0, 2L to 1), fences)
        assertEquals(2L, host.localMutationSequence); assertEquals(generation, host.nativeGeneration)
        host.dispatchControl(PlaybackControl.SetPlaying(true), origin = PlaybackInputOrigin.Receiver)
        assertEquals(2L, host.localMutationSequence); assertEquals(3, setters)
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

    @Test fun media3SpeedMenuParametersFenceBeforeNativeMutationAndStaleViewsCannotChangeThem() = runtimeTest {
        launch(); runCurrent()
        val generation = host.nativeGeneration
        val fences = mutableListOf<Pair<Long, Int>>()
        host.onLocalMutation = { actual, sequence -> assertEquals(generation, actual); fences += sequence to setters }
        val screen = host.screenPlayer!!
        // This is the exact setter used by Media3 PlayerControlView's visible speed menu.
        screen.playbackParameters = PlaybackParameters(1.5f)
        screen.setPlaybackSpeed(2f)
        assertEquals(listOf(1L to 0, 2L to 1), fences)
        assertEquals(PlaybackParameters(2f), parameters)
        assertEquals(generation, host.nativeGeneration)
        screen.playbackParameters = PlaybackParameters(3f)
        screen.playbackParameters = PlaybackParameters(1f, 1.1f)
        assertEquals(2, setters); assertEquals(2L, host.localMutationSequence)
        val token = host.beginNativeObservation(host.launchId, context)!!
        screen.playbackParameters = PlaybackParameters.DEFAULT
        assertEquals(2, setters); assertEquals(2L, host.localMutationSequence)
        host.endNativeObservation(token)
        current = false
        screen.setPlaybackSpeed(1f)
        assertEquals(2, setters); assertEquals(2L, host.localMutationSequence)
    }

    @Test fun speedMenuCannotBypassAnUnresolvedHandoffOrExecuteAfterItsInputExpires() = runtimeTest {
        launch(); runCurrent()
        val resolution = kotlinx.coroutines.CompletableDeferred<Boolean>()
        host.transferResolutionRequired = { true }
        host.resolveTransferForInput = { resolution.await() }
        host.screenPlayer!!.playbackParameters = PlaybackParameters(2f)
        runCurrent()
        assertEquals(PlaybackParameters.DEFAULT, parameters)
        assertEquals(0, setters); assertEquals(0L, host.localMutationSequence)
        testScheduler.advanceTimeBy(5_001)
        resolution.complete(true); runCurrent()
        assertEquals(PlaybackParameters.DEFAULT, parameters)
        assertEquals(0, setters); assertEquals(0L, host.localMutationSequence)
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
