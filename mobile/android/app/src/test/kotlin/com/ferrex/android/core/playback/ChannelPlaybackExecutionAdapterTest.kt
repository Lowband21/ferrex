@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35], application = android.app.Application::class)
class ChannelPlaybackExecutionAdapterTest {
    private val dispatcher = StandardTestDispatcher()
    private val changes = MutableStateFlow(0)
    private var current = true
    private var ordinaryBindings = 0
    private var position = 12000L
    private fun finishMedia() {
        position = 100_000L
        events.ended()
    }
    private var preparations = 0
    private var eofDuringPrepare = false
    private val offsets = mutableListOf<Long?>()
    private val commands = mutableListOf<Pair<ChannelPlaybackContext, ChannelRuntimeCommand>>()
    private val route = PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source")
    private val personal = ChannelPlaybackContext.Personal(channelBinding(), 3, 2, personalTicket())
    private val finite = ChannelPlaybackContext.Finite(channelBinding(), 3, 2, finiteTicket())
    private lateinit var events: SessionPlayer.Events
    private lateinit var host: PlaybackSessionHost
    @Before fun setup() {
        Dispatchers.setMain(dispatcher)
        host = PlaybackSessionHost({ ordinaryBindings++; null }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs get() = position
                override val durationMs = 100000L
                override val playing = true
                override fun prepare(playback: PreparedPlayback) { preparations++; if (eofDuringPrepare) finishMedia() }
                override fun listen(events: SessionPlayer.Events) { this@ChannelPlaybackExecutionAdapterTest.events = events }
                override fun release() {}
            }
        })
    }
    @After fun cleanup() { host.close(); Dispatchers.resetMain() }
    private fun runtimeTest(block: suspend TestScope.() -> Unit) = runTest(dispatcher) { try { block() } finally { host.close() } }
    private fun adapter(scope: CoroutineScope, wrongRoute: Boolean = false,
        submitResult: suspend (ChannelPlaybackContext, ChannelRuntimeCommand) -> ApiResult<Unit> = { _, _ -> ApiResult.Success(Unit) }) = ChannelPlaybackExecutionAdapter(host, object : ChannelPlaybackRuntimePort {
        override val changes = this@ChannelPlaybackExecutionAdapterTest.changes
        override fun isCurrent(context: ChannelPlaybackContext) = current
        override fun resolveRoute(context: ChannelPlaybackContext) = if (wrongRoute) route.copy(logicalMediaId = CH_SOURCE) else route
        override suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?): ApiResult<PreparedPlayback> {
            offsets += positionMs
            return ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", positionMs ?: 700, 60))
        }
        override suspend fun submit(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
            commands += context to command
            return submitResult(context, command)
        }
    }, scope)

    private var nativePlaying = true
    private var nativePauses = 0
    private fun installNavigationNative() {
        host.close()
        val available = androidx.media3.common.Player.Commands.Builder().addAll(
            androidx.media3.common.Player.COMMAND_PLAY_PAUSE,
            androidx.media3.common.Player.COMMAND_GET_VOLUME,
            androidx.media3.common.Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
        val native = java.lang.reflect.Proxy.newProxyInstance(androidx.media3.common.Player::class.java.classLoader,
            arrayOf(androidx.media3.common.Player::class.java)) { self, method, args ->
            when (method.name) {
                "getApplicationLooper" -> android.os.Looper.getMainLooper()
                "getAvailableCommands" -> available
                "isCommandAvailable" -> available.contains(args!![0] as Int)
                "getCurrentPosition" -> position
                "getDuration", "getBufferedPosition" -> 100000L
                "getVolume" -> 1f
                "getPlaybackState" -> androidx.media3.common.Player.STATE_READY
                "getPlayWhenReady", "isPlaying" -> nativePlaying
                "setPlayWhenReady" -> { nativePlaying = args!![0] as Boolean; if (!nativePlaying) nativePauses++; null }
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false
                    java.lang.Integer.TYPE -> 0
                    java.lang.Long.TYPE -> 0L
                    java.lang.Float.TYPE -> 0f
                    java.lang.Double.TYPE -> 0.0
                    else -> null
                }
            }
        } as androidx.media3.common.Player
        host = PlaybackSessionHost({ ordinaryBindings++; null }, changes, {
            object : SessionPlayer {
                override val media3 = native
                override val positionMs get() = position
                override val durationMs = 100000L
                override val playing get() = nativePlaying
                override fun prepare(playback: PreparedPlayback) { preparations++; nativePlaying = playback.playWhenReady }
                override fun listen(events: SessionPlayer.Events) { this@ChannelPlaybackExecutionAdapterTest.events = events }
                override fun release() {}
            }
        })
    }

    @Test fun centeredItemNavigationCapturesTheInstalledNativeSampleForBothDirectionsAndChannelKinds() = runtimeTest {
        installNavigationNative()
        for (context in listOf(finite, personal)) for (previous in listOf(false, true)) {
            commands.clear()
            val adapter = adapter(this)
            assertTrue(adapter.launch(context)); runCurrent()
            val launch = host.launchId
            position = if (previous) 45678 else 34567
            assertTrue(adapter.navigateItem(previous) is ApiResult.Success)
            assertEquals(1, commands.size); assertEquals(context, commands.single().first)
            when (val submitted = commands.single().second) {
                is ChannelRuntimeCommand.Finite -> {
                    val sample = if (previous) (submitted.command as FiniteCommand.PreviousItem).observation!!
                        else (submitted.command as FiniteCommand.NextItem).observation!!
                    assertEquals(finite.ticket, sample.ticket); assertEquals(launch, sample.local_engine_generation)
                    assertEquals(position, sample.position_ms); assertEquals(100000L, sample.duration_ms)
                    assertTrue(sample.event_sequence > 0)
                    submitted.command.validate(); assertTrue(submitted.command.mayLoad)
                    val mutation = ChannelMutation.finite(CH_CHANNEL, FiniteCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE, submitted.command), ChannelNegotiation(true, true))
                    assertEquals(if (previous) "previous_item" else "next_item", mutation.commandKind); assertTrue(mutation.critical)
                }
                is ChannelRuntimeCommand.Personal -> {
                    val sample = if (previous) (submitted.command as PersonalCommand.PreviousItem).observation!!
                        else (submitted.command as PersonalCommand.NextItem).observation!!
                    assertEquals(personal.ticket, sample.ticket); assertEquals(personal.ticket.viewing_binding, sample.ticket.viewing_binding)
                    assertEquals(launch, sample.local_engine_generation)
                    assertEquals(position, sample.position_ms); assertEquals(100000L, sample.duration_ms)
                    assertTrue(sample.event_sequence > 0)
                    submitted.command.validate(); assertTrue(submitted.command.mayLoad)
                    val mutation = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE, submitted.command), ChannelNegotiation(true, true))
                    assertEquals(if (previous) "previous_item" else "next_item", mutation.commandKind); assertTrue(mutation.critical)
                }
            }
            assertFalse(nativePlaying)
            assertTrue("A consumed item action cannot admit another action before the next source", adapter.navigateItem(!previous) is ApiResult.HttpError)
            assertEquals(1, commands.size)
        }
        assertEquals(4, nativePauses); assertEquals(0, ordinaryBindings)
    }

    @Test fun oneItemNavigationInFlightPreservesItsSampleAndFailureReleasesOnlyCurrentSteering() = runtimeTest {
        installNavigationNative()
        val reply = CompletableDeferred<ApiResult<Unit>>()
        val adapter = adapter(this, submitResult = { _, _ -> reply.await() })
        assertTrue(adapter.launch(personal)); runCurrent()
        position = 32123
        val first = backgroundScope.async { adapter.navigateItem(previous = false) }; runCurrent()
        assertFalse(first.isCompleted); assertEquals(1, commands.size)
        position = 45678
        assertTrue(adapter.navigateItem(previous = true) is ApiResult.HttpError)
        assertEquals(32123L, ((commands.single().second as ChannelRuntimeCommand.Personal).command as PersonalCommand.NextItem).observation!!.position_ms)
        reply.complete(ApiResult.HttpError(409, "Owner rejected this navigation")); runCurrent()
        assertTrue(first.await() is ApiResult.HttpError)
        assertTrue(adapter.navigateItem(previous = true) is ApiResult.HttpError) // The same supplied rejection, now delivered by the port.
        assertEquals(2, commands.size)
        val second = ((commands.last().second as ChannelRuntimeCommand.Personal).command as PersonalCommand.PreviousItem).observation!!
        val original = ((commands.first().second as ChannelRuntimeCommand.Personal).command as PersonalCommand.NextItem).observation!!
        assertEquals(45678L, second.position_ms); assertTrue(second.event_sequence > original.event_sequence)
        assertEquals(original.ticket, second.ticket)
    }

    @Test fun retiredAdapterCannotNavigateOrCaptureAReplacementEvenWhenTheMediaAndChannelAreEqual() = runtimeTest {
        installNavigationNative()
        val old = adapter(this)
        assertTrue(old.launch(personal)); runCurrent()
        val next = personal.copy(ticket = personal.ticket.copy(ticket = personal.ticket.ticket.copy(directive_id = CH_SOURCE, server_generation = 4)))
        val replacement = adapter(this)
        assertTrue(replacement.launch(next)); runCurrent()
        val replacementLaunch = host.launchId
        val installed = host.context
        assertTrue(old.navigateItem(previous = false) is ApiResult.HttpError)
        assertTrue(old.navigateItem(previous = true) is ApiResult.HttpError)
        assertNull(old.capturedObservation(personal))
        assertSame(installed, host.context); assertEquals(replacementLaunch, host.launchId)
        assertEquals(next, (host.context as ChannelExecutionContext).channel)
        assertTrue(commands.isEmpty()); assertEquals(0, ordinaryBindings)
    }

    @Test fun shortChannelStreamRetriesAtTheLastFrameBeforeOneConfirmedEnd() = runtimeTest {
        for (context in listOf(finite, personal)) {
            commands.clear()
            offsets.clear()
            val adapter = adapter(this)
            val nativeEnds = mutableListOf<NativePlaybackEnd>()
            host.onNativePlaybackEnded = { nativeEnds += it }
            position = 96_500
            assertTrue(adapter.launch(context)); runCurrent()
            val launch = host.launchId
            val source = host.context
            events.ended(); runCurrent()
            val failure = host.state.value as PlaybackPlayerState.Error
            assertTrue(failure.failure.userRetryable)
            assertTrue(nativeEnds.isEmpty())
            assertTrue(commands.isEmpty())
            assertEquals(route, host.activeRoute)
            position = 100_000
            events.ended(); host.checkpointBackground(); runCurrent()
            assertTrue(nativeEnds.isEmpty())
            assertTrue(commands.isEmpty())
            host.retry(launch); runCurrent()
            assertSame(source, host.context)
            assertEquals(listOf(null, 96_500L), offsets)
            assertTrue(commands.isEmpty())
            position = 99_904
            events.ended(); events.ended(); runCurrent()
            assertEquals(1, nativeEnds.size)
            assertEquals(context, commands.single().first)
            assertTrue(when (val sent = commands.single().second) {
                is ChannelRuntimeCommand.Finite -> sent.command is FiniteCommand.Advance
                is ChannelRuntimeCommand.Personal -> sent.command is PersonalCommand.CompleteItem
            })
            host.finish(); runCurrent()
        }
        assertEquals(0, ordinaryBindings)
    }

    @Test fun personalCheckpointAndEofRetainIndependentViewingAndNeverBecomeFiniteOrOrdinary() = runtimeTest {
        val adapter = adapter(this)
        assertTrue(adapter.launch(personal)); runCurrent()
        val id = host.launchId
        assertEquals(personal, (host.context as ChannelExecutionContext).channel)
        advanceTimeBy(10000); runCurrent()
        val checkpoint = (commands.single().second as ChannelRuntimeCommand.Personal).command as PersonalCommand.Checkpoint
        assertEquals(personal.ticket, checkpoint.observation.ticket)
        assertEquals(ProgressPolicy.Independent, checkpoint.observation.ticket.viewing_binding.progress_policy)
        assertEquals(id, checkpoint.observation.local_engine_generation)
        assertEquals(12000, checkpoint.observation.position_ms)
        position = 100000L
        events.ended(); events.ended(); runCurrent()
        host.finish(); runCurrent()
        assertEquals(3, commands.size)
        assertTrue((commands.last().second as ChannelRuntimeCommand.Personal).command is PersonalCommand.Exit)
        val completed = (commands[1].second as ChannelRuntimeCommand.Personal).command as PersonalCommand.CompleteItem
        assertEquals(PersonalCompletionReason.Eof, completed.reason)
        assertEquals(personal.ticket, completed.ticket)
        assertTrue(completed.observation.event_sequence > checkpoint.observation.event_sequence)
        assertEquals(100000, completed.observation.position_ms)
        assertEquals(0, ordinaryBindings)
        assertEquals(1, preparations)
    }

    @Test fun finiteEofUsesAdvanceAndExitReportsOutgoingActualPositionWithTheOriginalTicket() = runtimeTest {
        val adapter = adapter(this)
        assertTrue(adapter.launch(finite)); runCurrent()
        finishMedia(); runCurrent()
        val advance = (commands.single().second as ChannelRuntimeCommand.Finite).command as FiniteCommand.Advance
        assertEquals(FiniteAdvanceReason.Eof, advance.reason)
        assertEquals(finite.ticket, advance.ticket)
        assertEquals(finite, commands.single().first)
        host.finish(); runCurrent()
        assertEquals(2, commands.size)
        assertTrue((commands.last().second as ChannelRuntimeCommand.Finite).command is FiniteCommand.Exit)
        assertTrue(adapter.launch(finite)); runCurrent()
        position = 33000
        host.finish(); runCurrent()
        val exit = (commands.last().second as ChannelRuntimeCommand.Finite).command as FiniteCommand.Exit
        assertEquals(33000, exit.observation!!.position_ms)
        assertEquals(finite.ticket, exit.observation!!.ticket)
        assertEquals(0, ordinaryBindings)
    }

    @Test fun failedChannelEofRetiresOnlyItsPresentationWithoutSubmittingExit() = runtimeTest {
        for (context in listOf(finite, personal)) {
            commands.clear()
            val adapter = adapter(this) { _, _ -> ApiResult.NetworkError("original terminal outcome is unknown") }
            assertTrue(adapter.launch(context)); runCurrent()
            val ended = events
            finishMedia(); runCurrent()
            assertNull(host.activeRoute)
            assertTrue(host.state.value is PlaybackPlayerState.Idle)
            assertEquals(1, commands.size)
            assertTrue(when (val command = commands.single().second) {
                is ChannelRuntimeCommand.Finite -> command.command is FiniteCommand.Advance
                is ChannelRuntimeCommand.Personal -> command.command is PersonalCommand.CompleteItem
            })
            ended.ended(); runCurrent()
            assertEquals("late EOF must not replay the terminal operation", 1, commands.size)
        }
    }

    @Test fun channelEofDeliveredInlineDuringPrepareCanExitAfterAnImmediateRefusal() = runtimeTest {
        eofDuringPrepare = true
        val adapter = adapter(this) { _, _ -> ApiResult.NetworkError("terminal refused inline") }
        assertTrue(adapter.launch(finite)); runCurrent()
        assertNull(host.activeRoute)
        assertTrue(host.state.value is PlaybackPlayerState.Idle)
        assertEquals(1, commands.size)
        assertTrue((commands.single().second as ChannelRuntimeCommand.Finite).command is FiniteCommand.Advance)
    }

    @Test fun channelEofDeadlineReleasesPresentationWhileOriginalSubmissionKeepsReconciling() = runtimeTest {
        val reply = CompletableDeferred<ApiResult<Unit>>()
        var settled = false
        var cancelled = false
        val adapter = adapter(this) { _, _ ->
            try { reply.await().also { settled = true } }
            catch (failure: CancellationException) { cancelled = true; throw failure }
        }
        assertTrue(adapter.launch(personal)); runCurrent()
        finishMedia(); runCurrent()
        advanceTimeBy(5_001); runCurrent()
        assertNull(host.activeRoute)
        assertFalse(cancelled)
        assertFalse(settled)
        assertEquals(1, commands.size)
        reply.complete(ApiResult.Success(Unit)); runCurrent()
        assertTrue("the same original submission can still settle", settled)
        assertFalse(cancelled)
        assertEquals("presentation retirement must not submit Exit", 1, commands.size)
        assertNull(host.activeRoute)
    }

    @Test fun delayedChannelEofFailureCannotExitAReplacementWithTheSameTicket() = runtimeTest {
        val reply = CompletableDeferred<ApiResult<Unit>>()
        val adapter = adapter(this) { _, _ -> reply.await() }
        assertTrue(adapter.launch(finite)); runCurrent()
        finishMedia(); runCurrent()
        val originalLaunch = host.launchId
        assertTrue(adapter.launch(finite)); runCurrent()
        val replacementLaunch = host.launchId
        assertTrue(replacementLaunch != originalLaunch)
        advanceTimeBy(5_001); runCurrent()
        assertEquals(replacementLaunch, host.launchId)
        assertEquals(route, host.activeRoute)
        reply.complete(ApiResult.NetworkError("late original failure")); runCurrent()
        assertEquals(replacementLaunch, host.launchId)
        assertEquals(route, host.activeRoute)
        assertEquals(1, commands.size)
    }

    @Test fun channelEofDeadlineCannotExitANativeSegmentThatResumedActivity() = runtimeTest {
        val reply = CompletableDeferred<ApiResult<Unit>>()
        val adapter = adapter(this) { _, _ -> reply.await() }
        assertTrue(adapter.launch(finite)); runCurrent()
        finishMedia(); runCurrent()
        events.activity()
        advanceTimeBy(5_001); runCurrent()
        assertEquals(route, host.activeRoute)
        reply.complete(ApiResult.NetworkError("late original failure")); runCurrent()
        assertEquals(route, host.activeRoute)
        assertEquals(1, commands.size)
    }

    @Test fun personalNextCapturesOutgoingObservationAndFailedSkipReleasesSteering() = runtimeTest {
        host.close()
        var playing = true
        val available = androidx.media3.common.Player.Commands.Builder().addAll(
            androidx.media3.common.Player.COMMAND_PLAY_PAUSE,
            androidx.media3.common.Player.COMMAND_GET_VOLUME).build()
        val native = java.lang.reflect.Proxy.newProxyInstance(androidx.media3.common.Player::class.java.classLoader,
            arrayOf(androidx.media3.common.Player::class.java)) { _, method, args ->
            when (method.name) {
                "getAvailableCommands" -> available
                "getCurrentPosition" -> position
                "getDuration" -> 100000L
                "getVolume" -> 1f
                "isCommandAvailable" -> true
                "pause" -> { playing = false; events.paused(); null }
                "setPlayWhenReady" -> { playing = args!![0] as Boolean; if (!playing) events.paused(); null }
                else -> null
            }
        } as androidx.media3.common.Player
        host = PlaybackSessionHost({ ordinaryBindings++; null }, changes, {
            object : SessionPlayer {
                override val media3 = native
                override val positionMs get() = position
                override val durationMs = 100000L
                override val playing get() = playing
                override fun prepare(playback: PreparedPlayback) {}
                override fun listen(events: SessionPlayer.Events) { this@ChannelPlaybackExecutionAdapterTest.events = events }
                override fun release() {}
            }
        })
        val adapter = ChannelPlaybackExecutionAdapter(host, object : ChannelPlaybackRuntimePort {
            override val changes = this@ChannelPlaybackExecutionAdapterTest.changes
            override fun isCurrent(context: ChannelPlaybackContext) = true
            override fun resolveRoute(context: ChannelPlaybackContext) = route
            override suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?) =
                ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", 700, 60))
            override suspend fun submit(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
                commands += context to command
                return ApiResult.NetworkError("Uncertain; owner retains original operation")
            }
        }, this)
        assertTrue(adapter.launch(personal)); runCurrent()
        position = 34567
        assertTrue(adapter.skipCurrent() is ApiResult.NetworkError)
        assertFalse(playing)
        assertEquals(1, commands.size)
        val skip = (commands.single().second as ChannelRuntimeCommand.Personal).command as PersonalCommand.SkipTurn
        assertEquals(34567, skip.observation!!.position_ms)
        assertEquals(personal.ticket, skip.ticket)
        assertTrue(adapter.skipCurrent() is ApiResult.NetworkError)
        assertEquals(2, commands.size)
        finishMedia(); advanceTimeBy(10000); runCurrent()
        assertEquals(3, commands.size)
        assertTrue((commands.last().second as ChannelRuntimeCommand.Personal).command is PersonalCommand.CompleteItem)
        assertNull(host.activeRoute)
        assertFalse(host.notificationControlsCurrent)
        assertEquals(0, ordinaryBindings)
    }

    @Test fun explicitRetryRetainsTypedTicketAndActualPositionAndStaleRouteNeverLaunches() = runtimeTest {
        assertFalse(adapter(this, wrongRoute = true).launch(personal))
        val adapter = adapter(this)
        assertTrue(adapter.launch(personal)); runCurrent()
        position = 42000
        events.error(PlaybackFailureMapper.network())
        runCurrent()
        assertTrue(host.state.value is PlaybackPlayerState.Error)
        assertEquals(1, preparations) // No automatic replay of an authoritative preparation.
        host.retry(host.launchId); runCurrent()
        assertEquals(listOf(null, 42000L), offsets)
        assertEquals(personal, (host.context as ChannelExecutionContext).channel)
        current = false
        finishMedia(); runCurrent()
        assertTrue(commands.isEmpty())
        assertEquals(0, ordinaryBindings)
    }
}
