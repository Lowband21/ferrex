package com.ferrex.android.core.playback

import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.*
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.contentaccess.*
import java.time.Instant
import com.ferrex.android.ui.player.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*

@OptIn(ExperimentalCoroutinesApi::class)
class PlaybackSessionLifetimeTest {
    private val dispatcher = StandardTestDispatcher()
    private val store = ViewModelStore()
    private val changes = MutableStateFlow(0)
    private var current = true
    private var leaseState: ContentAccessState? = null
    private fun authorized() = current && (leaseState?.currentGrant() != null || leaseState == null)
    private var tickets = 0
    private var progress = 0
    private var terminals = 0
    private var terminalPosition = 0L
    private var ticketFailure = false
    private var gate: CompletableDeferred<Unit>? = null
    private val players = mutableListOf<FakePlayer>()
    private val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, null, true, "source")
    private fun owner(): PlaybackSessionViewModel {
        val config = ServerConfig().apply { setUrl("https://example.test") }
        return PlaybackSessionViewModel({
            if (!authorized()) null else BoundPlaybackSession(
                object : PlaybackTicketTransport {
                    override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> {
                        tickets++
                        gate?.let { withContext(NonCancellable) { it.await() } }
                        return if (ticketFailure) ApiResult.HttpError(404, "Missing") else ApiResult.Success(PlaybackTicket("ticket", 100))
                    }
                }, PlaybackStreamUrlFactory(config), null,
                object : PlaybackProgressReporter {
                    override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                        progress++; return ApiResult.Success(Unit)
                    }
                }, { authorized() }, {}, {}, { position, _ -> terminals++; terminalPosition = position },
                expiresInMillis = { leaseState?.remainingValidityMillis() ?: 60_000L },
            )
        }, changes, { FakePlayer().also(players::add) }).also { store.put("owner", it) }
    }
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { store.clear(); Dispatchers.resetMain() }

    @Test fun attachmentsAndDiagnosticsKeepTheActualSessionWithoutPreparingOrResettingIt() = runTest(dispatcher) {
        val owner = owner()
        assertNull(owner.activeRoute)
        assertEquals(0, tickets) // Cold owner has no executable restored state.
        assertTrue(owner.launch(route)); runCurrent()
        val player = players.single()
        val id = owner.launchId
        val first = owner.attach(id)!!
        player.position = 42000; player.isPlaying = false; player.track = "audio-2"
        val second = owner.attach(id)!!
        owner.detach(first)
        assertTrue(owner.attached(second))
        assertFalse(owner.attached(first))
        assertEquals(id, owner.launchId)
        assertEquals(42000, player.position)
        assertEquals("audio-2", player.track)
        assertFalse(player.isPlaying)
        assertEquals(1, player.preparations)
        assertEquals(1, player.listeners)
        assertEquals(1, tickets)
        owner.detach(second) // Diagnostics removes every player view.
        advanceTimeBy(10000); runCurrent()
        assertEquals(0, progress)
        val returned = owner.attach(id)!!
        assertTrue(owner.attached(returned))
        assertEquals(1, tickets)
        player.isPlaying = true
        advanceTimeBy(10000); runCurrent()
        assertEquals(1, progress) // One owner progress loop regardless of attachment count.
        owner.finish(id)
        assertEquals(1, terminals)
        assertEquals(1, player.releases)
        owner.finish(id); store.clear()
        assertEquals(1, terminals)
    }

    @Test fun errorReturnNeedsExplicitRetryAndPreparationIdsDistinguishTheSameTicket() = runTest(dispatcher) {
        ticketFailure = true
        val owner = owner(); owner.launch(route); runCurrent()
        val id = owner.launchId
        assertTrue(owner.state.value is PlaybackPlayerState.Error)
        val old = owner.attach(id)!!; owner.detach(old)
        owner.attach(id); runCurrent()
        assertEquals(1, tickets)
        assertTrue(owner.state.value is PlaybackPlayerState.Error)
        ticketFailure = false
        owner.retry(id); runCurrent()
        val firstPreparation = (owner.state.value as PlaybackPlayerState.Ready).preparationId
        assertEquals(1, players.single().preparations)
        owner.retry(id); runCurrent()
        assertTrue((owner.state.value as PlaybackPlayerState.Ready).preparationId > firstPreparation)
        assertEquals(2, players.single().preparations)
        assertEquals(3, tickets)
        owner.finish()
    }

    @Test fun endedThenBackAndFinalStoreClearReportAndReleaseOnce() = runTest(dispatcher) {
        val owner = owner(); owner.launch(route); runCurrent()
        val player = players.single()
        player.events.ended(); player.events.paused(); player.events.ended()
        runCurrent()
        assertEquals(1, terminals)
        assertEquals(player.durationMs, terminalPosition)
        assertEquals(0, progress)
        owner.finish(); store.clear()
        assertEquals(1, terminals)
        assertEquals(1, player.releases)
    }

    @Test fun seekAndReplayAfterEndedRearmProgressAndTheLaterTerminalPosition() = runTest(dispatcher) {
        val owner = owner()
        owner.launch(route)
        runCurrent()
        val player = players.single()
        player.isPlaying = false
        player.position = player.durationMs
        player.events.ended()
        player.events.changed() // Metadata/presentation changes are not replay.
        player.events.paused()
        runCurrent()
        assertEquals(1, terminals)
        assertEquals(0, progress)

        player.position = 20000
        player.events.activity() // The production adapter emits this on a real seek below the end.
        player.events.paused()
        runCurrent()
        assertEquals(1, progress)
        player.isPlaying = true
        player.events.activity()
        advanceTimeBy(10000)
        runCurrent()
        assertEquals(2, progress)
        player.position = 25000
        owner.finish()
        store.clear()
        assertEquals(2, terminals)
        assertEquals(25000, terminalPosition)
        assertEquals(1, player.releases)
    }

    @Test fun detachedRevocationStopsWithoutTerminalWriteAndLateTicketCannotPublish() = runTest(dispatcher) {
        gate = CompletableDeferred()
        val owner = owner(); owner.launch(route); runCurrent()
        assertEquals(1, tickets)
        val player = players.single()
        current = false; changes.value++; runCurrent()
        assertNull(owner.activeRoute)
        assertEquals(1, player.releases)
        gate!!.complete(Unit); runCurrent()
        assertEquals(0, player.preparations)
        assertEquals(0, terminals)
        assertEquals(PlaybackPlayerState.Idle, owner.state.value)
    }

    @Test fun staleViewCannotActBeforeRevocationCollectorRunsOrLaunchIntoAReplacementLogin() = runTest(dispatcher) {
        val owner = owner(); owner.launch(route); runCurrent()
        val id = owner.launchId
        val attachment = owner.attach(id)!!
        current = false // Do not deliver the collector event yet.
        assertFalse(owner.attached(attachment))
        owner.retry(id)
        assertEquals(1, tickets)
        current = true
        assertFalse(owner.launch(route, expectedSessionKey = "old-login"))
        assertEquals(id, owner.launchId)
        assertEquals(1, players.size)
        owner.finish()
    }

    @Test fun replacementLaunchFencesOldControlsAndOldPlayerEvents() = runTest(dispatcher) {
        val owner = owner(); owner.launch(route); runCurrent()
        val firstId = owner.launchId
        val oldPlayer = players.single()
        owner.launch(route); runCurrent()
        assertNotEquals(firstId, owner.launchId)
        owner.retry(firstId); owner.finish(firstId)
        oldPlayer.events.ended(); oldPlayer.events.error(PlaybackFailureMapper.network())
        runCurrent()
        assertEquals(2, tickets)
        assertNotNull(owner.activeRoute)
        assertEquals(1, oldPlayer.releases)
        assertEquals(1, terminals) // Authorized replacement finalized only the first launch.
        store.clear()
        assertEquals(2, terminals)
        assertEquals(1, players.last().releases)
    }

    @Test fun elapsedLeaseDeadlineStopsActivePlayerDespiteWrongWallWithoutTerminalWrite() = runTest(dispatcher) {
        val clock = LeaseTestClock()
        leaseState = leaseTestState(clock)
        val owner = owner()
        assertTrue(owner.launch(route))
        runCurrent()
        val player = players.single()
        assertEquals(1, player.preparations)
        val attachment = owner.attach(owner.launchId)!!
        clock.wall = Instant.MAX
        assertTrue(owner.attached(attachment))
        val remaining = leaseState!!.remainingValidityMillis()
        clock.elapsed += (remaining - 1) * 1_000_000L
        advanceTimeBy(remaining - 1)
        runCurrent()
        assertNotNull(owner.activeRoute)
        clock.elapsed += 2_000_000L
        advanceTimeBy(2)
        runCurrent()
        assertNull(owner.activeRoute)
        assertEquals(1, player.releases)
        assertEquals(0, terminals)
    }

    private class FakePlayer : SessionPlayer {
        override val media3: androidx.media3.common.Player? = null
        var position = 0L
        var isPlaying = true
        var track = "default"
        var preparations = 0
        var listeners = 0
        var releases = 0
        lateinit var events: SessionPlayer.Events
        override val positionMs get() = position
        override val durationMs = 100000L
        override val playing get() = isPlaying
        override fun prepare(playback: PreparedPlayback) { preparations++; position = playback.startPositionMs; isPlaying = true }
        override fun listen(events: SessionPlayer.Events) { listeners++; this.events = events }
        override fun release() { releases++ }
    }
}
