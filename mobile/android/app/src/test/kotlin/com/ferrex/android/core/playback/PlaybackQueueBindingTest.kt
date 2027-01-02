@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.app.Application
import android.os.Looper
import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PlaybackQueueBindingTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-%012d".format(n)
    private fun route(n: Int) = PlaybackRouteContract(id(100+n), id(n), BrowseMediaType.Episode, 0.0, false, "source")
    private fun row(n: Int) = QueueItem(id(n), id(n), "Episode $n", "S01 E%02d".format(n), null, 10_000uL, 0uL, false, false, true)

    private class Native(scope: CoroutineScope) {
        val changes = MutableStateFlow(0)
        var position = 1_000L
        var duration = 10_000L
        val seeks = mutableListOf<Long>()
        private val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE)
            .add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
        private val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args ->
            when (method.name) {
                "getApplicationLooper" -> Looper.getMainLooper()
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getPlaybackState" -> Player.STATE_READY
                "getCurrentPosition" -> position
                "getDuration" -> duration
                "seekTo" -> { position = args!!.last() as Long; seeks += position; null }
                "getVolume" -> 1f
                "getPlayWhenReady", "isPlaying" -> true
                "getCurrentMediaItemIndex" -> 0
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            }
        } as Player
        val host = PlaybackSessionHost({ null }, changes, {
            object : SessionPlayer {
                override val media3 = player
                override val positionMs get() = position
                override val durationMs get() = duration
                override val playing = true
                override fun prepare(playback: PreparedPlayback) {}
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() {}
            }
        }, ownerScope = scope)
        fun launch(route: PlaybackRouteContract, sequence: EpisodeSequence? = null) {
            val binding = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
                preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", 0, 60,
                    episodeSequence = sequence)) })
            assertTrue(host.launchReceived(BoundPlaybackTarget(route, binding), 0.0, false) is PlaybackAdmission.Ready)
        }
    }

    @Test fun fencedNextThenAutomaticNextUsesOrdinaryStartAndFinalEpisodeReturnsItsActualSelection() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            val starts = mutableListOf<PlaybackRouteContract>()
            val rows = (1..3).map(::row)
            val queue = PlaybackQueueBinding(native.host, read = read@ {
                val current = native.host.activeRoute ?: return@read null
                val index = rows.indexOfFirst { it.key == current.logicalMediaId }
                PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", current.logicalMediaId, 3u,
                    rows.getOrNull(index-1), rows.getOrNull(index+1), false, upNext = null, channelNextTurn = false), rows,
                    (1..3).associate { id(it) to route(it) }, QueueSeriesReturn(id(20), id(21), current.logicalMediaId, id(22)))
            }, start = { target, current, complete ->
                if (!current()) false else { starts += target; native.launch(target); complete(null); true }
            })
            native.host.queueBinding = queue
            native.launch(route(1)); runCurrent(); queue.refresh()
            assertFalse(queue.state.value!!.canPrevious)
            val retained = requireNotNull(native.host.screenPlayer)
            retained.seekToNextMediaItem(); runCurrent(); queue.refresh()
            assertEquals(route(2), native.host.activeRoute)
            assertTrue(queue.state.value!!.canPrevious)
            retained.seekToNextMediaItem()
            assertEquals(1, starts.size)
            assertTrue(queue.ended(route(2))); runCurrent(); queue.refresh()
            assertEquals(route(3), native.host.activeRoute)
            assertFalse(queue.state.value!!.canNext)
            assertTrue(queue.ended(route(3)))
            val returned = requireNotNull(native.host.queueReturnRequest.value)
            assertEquals(id(3), returned.target.episodeId)
            assertEquals(id(21), returned.target.seasonId)
            assertEquals(native.host.launchId, returned.launchId)
            assertEquals(listOf(route(2), route(3)), starts)
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

    @Test fun initialWindowContainsCurrentAcross256And512WithNeighborsOutsideWindow() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            val rows = (0..799).map(::row)
            val queue = PlaybackQueueBinding(native.host, read = read@ {
                val current = native.host.activeRoute ?: return@read null
                val cursor = rows.indexOfFirst { it.key == current.logicalMediaId }
                PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", current.logicalMediaId,
                    rows.size.toUInt(), rows.getOrNull(cursor-1), rows.getOrNull(cursor+1), false,
                    upNext=null,channelNextTurn=false), rows)
            }, start = { _,_,_ -> false })
            native.host.queueBinding = queue
            for (cursor in listOf(255,256,257,511,512,513,799)) {
                native.launch(route(cursor)); runCurrent(); queue.refresh()
                val projection = requireNotNull(queue.state.value)
                assertTrue("cursor=$cursor offset=${projection.offset}", projection.entries.any { it.isCurrent })
                assertEquals(cursor>0,projection.canPrevious)
                assertEquals(cursor<799,projection.canNext)
            }
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

    @Test fun followerEofCannotAdvanceOrReturnAndPromotionRestoresTheSameQueue() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            var follower = true
            var starts = 0
            val rows = listOf(row(1), row(2))
            val queue = PlaybackQueueBinding(native.host, read = {
                PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", id(1), 2u, null, rows[1], false, upNext = null, channelNextTurn = false),
                    rows, mapOf(id(2) to route(2)), QueueSeriesReturn(id(20), id(21), id(1), id(22)))
            }, start = { _, _, complete -> starts++; complete(null); true }, follower = { follower })
            native.host.queueBinding = queue; native.launch(route(1)); runCurrent(); queue.refresh()
            assertTrue(queue.state.value!!.entries.all { it.locked })
            assertFalse(queue.ended(route(1)))
            assertNull(native.host.queueReturnRequest.value)
            assertEquals(0, starts)
            follower = false; queue.refresh()
            assertTrue(queue.canSubmit(PlaybackControl.Next))
            assertTrue(queue.ended(route(1)))
            assertEquals(1, starts)
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

    @Test fun aStopInTheOrderOfTheSeriesWaitsForWhoeverPressesNext() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            val starts = mutableListOf<PlaybackRouteContract>()
            val rows = (1..3).map(::row)
            val order = EpisodeSequence(rows.map { it.key }, stopAfter = listOf(id(1)))
            val queue = PlaybackQueueBinding(native.host, read = read@ {
                val current = native.host.activeRoute ?: return@read null
                val index = rows.indexOfFirst { it.key == current.logicalMediaId }
                PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", current.logicalMediaId, 3u,
                    rows.getOrNull(index - 1), rows.getOrNull(index + 1), false, upNext = null, channelNextTurn = false), rows,
                    (1..3).associate { id(it) to route(it) })
            }, start = { target, current, complete ->
                if (!current()) false else { starts += target; native.launch(target, order); complete(null); true }
            })
            native.host.queueBinding = queue
            native.launch(route(1), order); runCurrent(); queue.refresh()
            assertTrue(queue.ended(route(1)))
            assertNull(native.host.activeRoute)
            assertTrue(starts.isEmpty())
            native.launch(route(1), order); runCurrent(); queue.refresh()
            requireNotNull(native.host.screenPlayer).seekToNextMediaItem(); runCurrent(); queue.refresh()
            assertEquals(route(2), native.host.activeRoute)
            assertTrue(queue.ended(route(2))); runCurrent()
            assertEquals(route(3), native.host.activeRoute)
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

    /** The viewer had chosen before the end, and the server takes its time. If their choice cannot come, this ends like any other title. */
    @Test fun anEndWaitsForTheTitleThatItsViewerAskedFor() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        for (plays in listOf(true, false)) {
            // A host takes its scope with it.
            val native = Native(CoroutineScope(backgroundScope.coroutineContext + Job()))
            try {
                val starts = mutableListOf<Pair<PlaybackRouteContract, (String?) -> Unit>>()
                val rows = (1..3).map(::row)
                val queue = PlaybackQueueBinding(native.host, read = read@ {
                    val current = native.host.activeRoute ?: return@read null
                    val index = rows.indexOfFirst { it.key == current.logicalMediaId }
                    PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", current.logicalMediaId, 3u,
                        rows.getOrNull(index - 1), rows.getOrNull(index + 1), false, upNext = null, channelNextTurn = false), rows,
                        (1..3).associate { id(it) to route(it) }, QueueSeriesReturn(id(20), id(21), current.logicalMediaId, id(22)))
                }, start = { target, current, complete ->
                    if (!current()) false else { starts += target to complete; true }
                })
                native.host.queueBinding = queue
                native.launch(route(1)); runCurrent(); queue.refresh()
                assertTrue(native.host.dispatchControl(PlaybackControl.QueueJump(id(3))))
                assertEquals(route(3), queue.asked)
                val end = async { queue.ended(route(1)) }; runCurrent()
                assertFalse(end.isCompleted)
                assertEquals(route(1), native.host.activeRoute)
                if (plays) native.launch(route(3))
                starts.single().second(if (plays) null else "It could not start."); runCurrent()
                if (!plays) {
                    assertFalse(end.isCompleted)
                    assertEquals(route(2), queue.asked)
                    native.launch(route(2)); starts.last().second(null); runCurrent()
                }
                assertTrue(end.await())
                assertNull(queue.asked)
                assertEquals(if (plays) listOf(route(3)) else listOf(route(3), route(2)), starts.map { it.first })
                assertEquals(starts.last().first, native.host.activeRoute)
                assertNull(native.host.queueReturnRequest.value)
            } finally { native.host.close() }
        }
        Dispatchers.resetMain()
    }

    @Test fun channelNextUsesItsOwnerAndNeverEntersOrdinaryAutoAdvanceOrJump() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            var ordinaryStarts = 0
            var skips = 0
            val rows = listOf(row(1), row(2))
            val queue = PlaybackQueueBinding(native.host, read = {
                PlaybackQueueSnapshot(QueueFacts(QueueSource.CHANNEL, "Channel", id(1), 2u, null, rows[1], true, upNext = null, channelNextTurn = false), rows)
            }, start = { _, _, _ -> ordinaryStarts++; false }, channelNext = { skips++; true })
            native.host.queueBinding = queue; native.launch(route(1)); runCurrent(); queue.refresh()
            assertFalse(queue.canSubmit(PlaybackControl.Previous))
            assertFalse(queue.canSubmit(PlaybackControl.QueueJump(id(2))))
            assertTrue(native.host.dispatchControl(PlaybackControl.Next))
            assertEquals(1, skips)
            assertFalse(queue.ended(route(1)))
            assertEquals(0, ordinaryStarts)
        } finally { native.host.close(); Dispatchers.resetMain() }
    }
    @Test fun backUsesCurrentSharedThresholdThenSecondBackMovesToPreviousWithoutNativePlaylistNavigation() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            val starts = mutableListOf<PlaybackRouteContract>()
            val rows = (1..2).map(::row)
            val queue = PlaybackQueueBinding(native.host, read = read@ {
                val current = native.host.activeRoute ?: return@read null
                val index = rows.indexOfFirst { it.key == current.logicalMediaId }
                PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", current.logicalMediaId, 2u,
                    rows.getOrNull(index-1), rows.getOrNull(index+1), false, upNext=null, channelNextTurn=false),
                    rows, (1..2).associate { id(it) to route(it) })
            }, start = { target, current, complete ->
                if (!current()) false else { starts += target; native.launch(target); complete(null); true }
            })
            native.host.queueBinding = queue
            native.launch(route(1)); runCurrent(); queue.refresh()
            native.duration = 2_000_000
            native.position = 39_999
            assertFalse(queue.canSubmit(PlaybackControl.Previous))
            for (position in listOf(40_000L, 40_001L, 1_999_999L)) {
                native.position = position
                assertTrue(queue.canSubmit(PlaybackControl.Previous))
                requireNotNull(native.host.screenPlayer).seekToPrevious()
                runCurrent()
                assertEquals(0L, native.position)
            }
            assertEquals(listOf(0L, 0L, 0L), native.seeks)
            assertTrue(starts.isEmpty())
            native.launch(route(2)); runCurrent(); queue.refresh()
            native.position = 40_000
            requireNotNull(native.host.screenPlayer).seekToPrevious(); runCurrent()
            assertEquals(route(2), native.host.activeRoute)
            requireNotNull(native.host.screenPlayer).seekToPrevious(); runCurrent()
            assertEquals(listOf(route(1)), starts)
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

    @Test fun ordinaryTerminalWithoutQueueOrSeriesReturnReleasesInsteadOfRetainingEndedVideo() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            for (source in listOf<QueueSource?>(null, QueueSource.ONE_OFF, QueueSource.SERIES)) {
                val queue = PlaybackQueueBinding(native.host, read = {
                    source?.let { PlaybackQueueSnapshot(QueueFacts(it, "Terminal", id(1), 1u, null, null, false,
                        upNext = null, channelNextTurn = false), listOf(row(1))) }
                }, start = { _, _, _ -> error("No successor may be invented") })
                native.host.queueBinding = queue
                native.launch(route(1)); runCurrent()
                assertTrue(queue.ended(route(1)))
                assertNull(native.host.activeRoute)
                assertTrue(native.host.state.value is PlaybackPlayerState.Idle)
            }
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

    @Test fun failedSuccessorPreparationRetiresOnlyItsStillCurrentEndedLaunch() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            var completion: ((String?) -> Unit)? = null
            val rows = listOf(row(1), row(2))
            val queue = PlaybackQueueBinding(native.host, read = {
                PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", id(1), 2u, null, rows[1], false,
                    upNext = null, channelNextTurn = false), rows, mapOf(id(2) to route(2)))
            }, start = { _, _, complete -> completion = complete; true })
            native.host.queueBinding = queue
            native.launch(route(1)); runCurrent()
            val ended = async { queue.ended(route(1)) }; runCurrent()
            requireNotNull(completion)("Next episode is unavailable")
            assertTrue(ended.await())
            assertNull(native.host.activeRoute)
            native.launch(route(1)); runCurrent()
            val stale = async { queue.ended(route(1)) }; runCurrent()
            native.launch(route(3)); runCurrent()
            requireNotNull(completion)("Late old preparation failure")
            stale.await()
            assertEquals(route(3), native.host.activeRoute)
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

    @Test fun reusedSnapshotStillPublishesNativeProgressAndChangedFacts() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val native = Native(backgroundScope)
        try {
            val rows = listOf(row(1), row(2))
            // The series source hands back one snapshot until its inputs change; ticks move only native progress.
            var snapshot = PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", id(1), 2u, null, rows[1], false,
                upNext = null, channelNextTurn = false), rows)
            val queue = PlaybackQueueBinding(native.host, read = { snapshot }, start = { _, _, _ -> false })
            native.host.queueBinding = queue; native.launch(route(1)); runCurrent()
            native.position = 1_000; queue.refresh()
            fun current() = queue.state.value!!.entries.single { it.isCurrent }
            assertEquals(1_000uL, current().item.positionMs)
            native.position = 5_000; queue.refresh()
            assertEquals(5_000uL, current().item.positionMs)
            native.duration = 20_000; queue.refresh()
            assertEquals(2_500u, current().progressBp)
            snapshot = snapshot.copy(facts = snapshot.facts.copy(title = "Renamed", next = null))
            queue.refresh()
            assertEquals("Renamed", queue.state.value!!.facts.title)
            assertFalse(queue.state.value!!.canNext)
        } finally { native.host.close(); Dispatchers.resetMain() }
    }

}
