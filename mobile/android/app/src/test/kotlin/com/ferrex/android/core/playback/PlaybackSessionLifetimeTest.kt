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
    private val hosts = mutableListOf<PlaybackSessionHost>()
    private val players = mutableListOf<FakePlayer>()
    private val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, null, true, "source")
    private fun owner(): PlaybackSessionViewModel {
        val config = ServerConfig().apply { setUrl("https://example.test") }
        return PlaybackSessionViewModel(PlaybackSessionHost({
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
            )
        }, changes, { FakePlayer().also(players::add) }).also { host -> host.definiteAuthorityLoss = { if (!current) PlaybackEndReason.AuthorityLost else null }; hosts += host }).also { store.put("owner", it) }
    }
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { store.clear(); hosts.forEach { it.close() }; Dispatchers.resetMain() }

    @Test fun backClosesLoadingReadyAndErrorEvenWithoutAttachmentAndCannotCloseANewerLoad() = runTest(dispatcher) {
        val owner = owner()
        var backs = 0
        for (mode in listOf("loading", "ready", "error")) {
            ticketFailure = mode == "error"
            gate = if (mode == "loading") CompletableDeferred() else null
            owner.launch(route); runCurrent()
            val id = owner.launchId
            owner.exitToCaller(id) { backs++ }
            assertNull(owner.activeRoute)
            gate?.complete(Unit); runCurrent()
        }
        assertEquals(3, backs)
        gate = null; ticketFailure = false
        owner.launch(route); runCurrent()
        val stale = owner.launchId
        owner.launch(route); runCurrent()
        owner.exitToCaller(stale) { fail("Stale Back cannot navigate") }
        assertNotNull(owner.activeRoute)
        val current = owner.launchId
        owner.exitToCaller(current) { owner.launch(route) }
        assertNotEquals(current, owner.launchId)
        assertNotNull(owner.activeRoute)
        owner.finish(); runCurrent()
    }

    @Test fun ordinaryStartPausedIsAppliedToInitialNativePrepareAndCancelledLoadCannotAttach() = runTest(dispatcher) {
        val owner=owner()
        assertTrue(owner.host.launch(route,startPaused=true)); runCurrent()
        assertFalse(players.single().isPlaying)
        assertEquals(1,players.single().preparations)
        players.single().position = 36_000
        players.single().events.activity() // A seek before first play.
        owner.host.checkpointBackground()
        owner.finish(); runCurrent()
        assertEquals(0, progress)
        assertEquals(0, terminals)
        gate=CompletableDeferred()
        assertTrue(owner.host.launch(route,startPaused=true)); runCurrent()
        val stale=players.last()
        owner.host.finish(priorityStop=true)
        gate!!.complete(Unit); runCurrent()
        assertEquals(0,stale.preparations)
        assertEquals(0, terminals)
        assertNull(owner.host.activeRoute)
    }

    @Test fun closingPictureDuringAnEpisodeHandoffPausesThatVisitOnly() = runTest(dispatcher) {
        val owner = owner()
        try {
            assertTrue(owner.launch(route))
            runCurrent()
            val visit = requireNotNull(owner.presentationVisit)

            gate = CompletableDeferred()
            assertTrue(owner.launch(route.copy(logicalMediaId = "next")))
            runCurrent()
            assertSame(visit, owner.presentationVisit)
            owner.host.pauseDismissedPicture(visit)
            gate!!.complete(Unit)
            runCurrent()
            assertEquals(1, players.last().preparations)
            assertFalse(players.last().isPlaying)

            owner.finish()
            gate = null
            assertTrue(owner.launch(route))
            runCurrent()
            owner.host.pauseDismissedPicture(visit)
            assertTrue(players.last().isPlaying)
        } finally {
            gate?.complete(Unit)
            owner.finish()
        }
    }

    /** A player that does not play yet hears nothing of headphones that come off. Those of before mean nothing to it. */
    @Test fun aTitleBeginsPausedWhenTheHeadphonesCameOffWhileItLoaded() = runTest(dispatcher) {
        val owner = owner()
        try {
            for (gone in listOf(false, true)) {
                owner.host.hush()
                gate = CompletableDeferred()
                assertTrue(owner.launch(route)); runCurrent()
                if (gone) owner.host.hush()
                gate!!.complete(Unit); runCurrent()
                assertEquals(1, players.last().preparations)
                assertEquals(!gone, players.last().isPlaying)
            }
        } finally {
            gate?.complete(Unit)
            owner.finish()
        }
    }

    /** Another device sent it here and counts on it that it plays. */
    @Test fun aTitleFromAnotherDeviceBeginsAsItWasSent() = runTest(dispatcher) {
        val sent = route.copy(startPositionSeconds = 0.0, startOver = false)
        for (paused in listOf(false, true)) {
            val host = owner().host
            val answer = CompletableDeferred<Unit>()
            val binding = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource {
                answer.await(); ApiResult.Success(PreparedPlayback(sent, "https://example.test/unused", 0, 60))
            })
            try {
                assertTrue(host.launchReceived(BoundPlaybackTarget(sent, binding), 0.0, paused) is PlaybackAdmission.Ready); runCurrent()
                host.hush()
                answer.complete(Unit); runCurrent()
                assertEquals(1, players.last().preparations)
                assertEquals(!paused, players.last().isPlaying)
            } finally { host.finish(authorized = false) }
        }
    }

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

    @Test fun aRetryAfterAFailedStartBeginsWhereTheFilmWasToBegin() = runTest(dispatcher) {
        ticketFailure = true
        val owner = owner(); owner.launch(route.copy(startPositionSeconds = 42.0, startOver = false)); runCurrent()
        assertTrue(owner.state.value is PlaybackPlayerState.Error)
        assertEquals("Nothing has played", 0L, players.single().position)
        ticketFailure = false
        owner.retry(owner.launchId); runCurrent()
        assertEquals(42_000L, players.single().position)
        owner.finish()
    }

    @Test fun endedThenBackAndFinalStoreClearReportAndReleaseOnce() = runTest(dispatcher) {
        val owner = owner(); owner.launch(route); runCurrent()
        val player = players.single()
        player.position = player.durationMs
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
        assertEquals(1, terminals) // UI lifetime cannot finish service-owned playback.
        assertEquals(0, players.last().releases)
        owner.host.close()
        assertEquals(2, terminals)
        assertEquals(1, players.last().releases)
    }

    @Test fun clearingAndReconstructingViewModelKeepsPlayerAndOneProgressWriter() = runTest(dispatcher) {
        val first = owner()
        assertTrue(first.launch(route))
        runCurrent()
        val host = first.host
        val id = first.launchId
        val player = players.single()
        player.position = 42000
        store.clear()
        assertEquals(0, player.releases)
        assertEquals(0, terminals)
        val replacement = PlaybackSessionViewModel(host)
        store.put("owner", replacement)
        assertEquals(id, replacement.launchId)
        assertTrue(replacement.attach(id) != null)
        assertEquals(42000, player.position)
        advanceTimeBy(10000); runCurrent()
        assertEquals(1, tickets)
        assertEquals(1, progress)
        assertEquals(1, player.preparations)
        host.close()
        assertEquals(1, terminals)
        assertEquals(1, player.releases)
    }

    @Test fun serviceGateWaitsForOwnerAndRevokedPendingLaunchNeverCreatesAPlayer() = runTest(dispatcher) {
        val config = ServerConfig().apply { setUrl("https://example.test") }
        val host = PlaybackSessionHost(
            bind = { BoundPlaybackSession(
                object : PlaybackTicketTransport {
                    override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> {
                        tickets++
                        return ApiResult.Success(PlaybackTicket("ticket", 100))
                    }
                }, PlaybackStreamUrlFactory(config), null, null, { current }, {}, {}, { _, _ -> terminals++ },
            ) }, changes = changes, makePlayer = { FakePlayer().also(players::add) }, serviceReady = false,
        ).also { it.definiteAuthorityLoss = { if (!current) PlaybackEndReason.AuthorityLost else null }; hosts += it }
        assertTrue(host.launch(route)); runCurrent()
        assertEquals(0, tickets)
        assertTrue(players.isEmpty())
        current = false; changes.value++; runCurrent()
        host.serviceAttached(); runCurrent()
        assertNull(host.activeRoute)
        assertTrue(players.isEmpty())
        assertEquals(0, terminals)
    }

    @Test fun channelBindingUsesOnlyItsPreparationAndSeparatesEndedFromExit() = runTest(dispatcher) {
        val owner = owner()
        val context = object : PlaybackContext { override val kind = PlaybackContextKind.PersonalChannel }
        var preparations = 0
        var channelProgress = 0
        var channelEnds = 0
        var channelExits = 0
        val binding = BoundPlaybackSession(
            null, null, null,
            object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                    channelProgress++; return ApiResult.Success(Unit)
                }
            }, { current }, {}, {}, { _, _ -> channelExits++ },
            preparationSource = PlaybackPreparationSource {
                preparations++
                ApiResult.Success(PreparedPlayback(route, "https://example.test/identified", 12000, 60))
            }, ended = { _, _ -> channelEnds++ },
        )
        assertTrue(owner.host.launchExecution(PlaybackExecution(context, route, binding, changes)))
        runCurrent()
        assertEquals(0, tickets)
        assertEquals(12000, players.single().position)
        advanceTimeBy(10000); runCurrent()
        assertEquals(1, channelProgress)
        players.single().events.ended(); runCurrent()
        owner.finish()
        assertEquals(1, channelEnds)
        assertEquals(0, channelExits)
        assertEquals(1, preparations)
        assertEquals(0, progress)
        assertEquals(0, terminals)
    }

    @Test fun selectingAndLosingRemoteControlsPreservesLocalEngineAndReportsOnce() = runTest(dispatcher) {
        val owner = owner(); owner.launch(route); runCurrent()
        val player = players.single()
        val remoteChanges = MutableStateFlow(0)
        var remoteCurrent = true
        var remoteClosed = 0
        val remotePlayer = java.lang.reflect.Proxy.newProxyInstance(
            androidx.media3.common.Player::class.java.classLoader,
            arrayOf(androidx.media3.common.Player::class.java),
        ) { _, _, _ -> null } as androidx.media3.common.Player
        val binding = object : RemotePlaybackBinding {
            override val player = remotePlayer
            override val changes = remoteChanges
            override fun isCurrent() = remoteCurrent
            override fun expiresInMillis() = 60000L
            override fun close() { remoteClosed++ }
        }
        assertTrue(owner.host.selectRemote(binding)); runCurrent()
        assertSame(remotePlayer, owner.host.notificationPlayer)
        advanceTimeBy(10000); runCurrent()
        assertEquals(1, progress)
        assertEquals(0, terminals)
        assertEquals(0, player.releases)
        remoteCurrent = false; remoteChanges.value++; runCurrent()
        assertNull(owner.host.notificationPlayer)
        assertFalse(owner.host.notificationControlsCurrent)
        assertEquals(1, remoteClosed)
        assertNotNull(owner.activeRoute)
        advanceTimeBy(10000); runCurrent()
        assertEquals(2, progress)
        owner.host.selectLocal()
        owner.finish()
        assertEquals(1, terminals)
        assertEquals(1, player.releases)
    }

    @Test fun decoderRetryKeepsTheCurrentSegmentAndRechecksItsOwnerAtBothMutations() = runTest(dispatcher) {
        val owner = owner(); assertTrue(owner.launch(route)); runCurrent()
        val host = hosts.single(); val player = players.single()
        val generation = host.nativeGeneration; val mutation = host.localMutationSequence
        host.receiverAudioRecoveryAllowed = { false }
        assertNull(player.events.audioDecoderRetryAuthorization())
        host.receiverAudioRecoveryAllowed = { true }
        val retry = requireNotNull(player.events.audioDecoderRetryAuthorization())
        assertTrue(retry()); assertTrue(host.audioDecoderRecoveryPending)
        player.events.paused(); player.events.ended(); runCurrent()
        assertEquals(0, progress); assertEquals(0, terminals)
        assertEquals(generation, host.nativeGeneration); assertEquals(mutation, host.localMutationSequence)
        assertEquals(1, tickets); assertEquals(1, player.preparations)
        assertTrue(retry()) // Same current owner before prepare, with no new command/counter.
        host.beforeLocalMutation()
        assertFalse(retry())
        player.events.audioDecoderRetryCompleted()
        assertFalse(host.audioDecoderRecoveryPending)
        val changedReceiver = requireNotNull(player.events.audioDecoderRetryAuthorization())
        assertTrue(changedReceiver())
        host.receiverAudioRecoveryAllowed = { true }
        assertFalse(changedReceiver())
        player.events.audioDecoderRetryCompleted()
        val revoked = requireNotNull(player.events.audioDecoderRetryAuthorization())
        current = false
        assertFalse(revoked()); assertNull(player.events.audioDecoderRetryAuthorization())
        current = true
        player.events.ended(); runCurrent()
        assertEquals(1, terminals); assertNull(player.events.audioDecoderRetryAuthorization())
        owner.finish(owner.launchId)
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
        override fun prepare(playback: PreparedPlayback) { preparations++; position = playback.startPositionMs; isPlaying = playback.playWhenReady }
        override fun listen(events: SessionPlayer.Events) { listeners++; this.events = events }
        override fun release() { releases++ }
    }
}
