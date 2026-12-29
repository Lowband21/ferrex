package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.ChannelProgress
import com.ferrex.android.core.remote.RemoteAdapter
import com.ferrex.android.core.remote.RemoteClock
import com.ferrex.remote.core.RemoteContext
import com.ferrex.android.core.remote.WatchParty
import com.ferrex.android.core.remote.deviceState
import com.ferrex.remote.core.ClientFrame
import com.ferrex.remote.core.Intent
import com.ferrex.remote.core.PartyEvent
import com.ferrex.remote.core.PartyRequest
import com.ferrex.android.core.browse.BrowseMediaType
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.*
import org.junit.*
import org.junit.Assert.*

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35], application = android.app.Application::class)
class ChannelOwnershipTest {

    @get:Rule val folder = org.junit.rules.TemporaryFolder()
    private val paused = ChannelSessionDocument.Personal(personalSession().copy(status = PersonalSessionStatus.Paused, ticket = null))
    private val sources = object : ChannelSourceReader {
        override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> =
            error("Unexpected source picker")
    }

    // Actually cross the thread boundary used by the journal and HTTP. Dispatchers.Main.immediate
    // and combine's yield on Android expose a stale emission that an unconfined test can hide.
    private class Worker : CoroutineDispatcher() {
        val jobs = java.util.concurrent.ConcurrentLinkedQueue<Runnable>()
        private val worker = java.util.concurrent.Executors.newSingleThreadExecutor()
        override fun dispatch(context: kotlin.coroutines.CoroutineContext, block: Runnable) { jobs.add(block) }
        fun close() { worker.shutdownNow() }
        fun step() {
            val task = jobs.poll() ?: error("I/O not queued")
            worker.submit(task).get(20, java.util.concurrent.TimeUnit.SECONDS)
        }
    }

    private class Wire(private val io: Worker, personal: Boolean, remoteSelected: Boolean, same: Boolean,
        oldPlaying: Boolean, val loseReply: Boolean) : ChannelTransport by FakeChannelTransport() {
        private val oldTicket = finiteTicket()
        private val items = listOf(FiniteEntry(CH_OCCURRENCE, oldTicket.media_id, "Derek", 1000, 700, oldTicket.media_id))
        private val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Lineup", CH_CHANNEL,
            source = FiniteSource.Manual(items.map { it.source_media_id })), items, emptyList())
        private val access = ChannelAccess("private", true, ChannelProgress.Individual)
        private val doc: ChannelDocument = if (personal) ChannelDocument.Personal(personalDefinition().copy(access = access))
            else ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false, access = access))
        var latest = ChannelMode(12, if (same) CH_CHANNEL else CH_TURN, if (remoteSelected) CH_SOURCE else CH_DEVICE, 3)
        var saved: ChannelSessionDocument = if (personal) ChannelSessionDocument.Personal(
            if (oldPlaying) personalSession() else personalSession().copy(status = PersonalSessionStatus.Paused, ticket = null))
            else ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", items),
                0, true, 700, 1000, if (oldPlaying) FiniteSessionStatus.Playing else FiniteSessionStatus.Paused, if (same) oldTicket else null))
        val kinds = mutableListOf<String>()
        private var committed: Pair<ChannelMutation, ChannelCommandResponse>? = null
        var replays = 0

        fun homeCard(): ChannelHomeCardPresentation {
            fun item(media: com.ferrex.android.core.collections.CollectionMediaId, occurrence: String, turn: String? = null, source: String? = null) =
                ChannelHomeItemPresentation(media, "Title", null, null, null, occurrence, turn, source)
            return when (val run = saved) {
                is ChannelSessionDocument.Personal -> {
                    val turn = checkNotNull(run.session.current_turn)
                    val current = turn.items[run.session.item_index]
                    ChannelHomeCardPresentation(CH_CHANNEL, HomeChannelKindV1.Personal, doc.title, doc.revision, run.session.id,
                        run.revision, HomeChannelServerStateV1.Personal(run.session.status), null, 1, false,
                        item(current.media_id, current.occurrence_id, turn.turn_id, turn.source_id), null, null, false)
                }
                is ChannelSessionDocument.Finite -> {
                    val current = run.session.lineup.entries[run.session.cursor]
                    ChannelHomeCardPresentation(CH_CHANNEL, HomeChannelKindV1.Finite, doc.title, doc.revision, run.session.id,
                        run.revision, HomeChannelServerStateV1.Finite(run.session.status), null, 1, false,
                        item(current.media_id, current.occurrence_id), null, null, false)
                }
            }
        }
        override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(doc))
        override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(doc)
        override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(latest, listOf(saved)))
        override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(saved)
        fun issue(device: String, command: String): ChannelCommandResponse {
            latest = ChannelMode(latest.revision + 1, CH_CHANNEL, device, latest.generation + 1)
            val ticket = oldTicket.copy(directive_id = command, server_generation = latest.generation)
            val directive = when (val prev = saved) {
                is ChannelSessionDocument.Finite -> {
                    saved = ChannelSessionDocument.Finite(prev.session.copy(revision = prev.revision + 1, ticket = ticket, status = FiniteSessionStatus.Playing))
                    ChannelDirective.Finite(ticket)
                }
                is ChannelSessionDocument.Personal -> {
                    val wrapper = personalTicket().copy(ticket = ticket)
                    saved = ChannelSessionDocument.Personal(personalSession(ticket = wrapper, revision = prev.revision + 1))
                    ChannelDirective.Personal(wrapper)
                }
            }
            return ChannelCommandResponse(latest, saved, directive, ChannelCommandReceipt(command, latest.revision, saved.revision, false, true))
        }
        override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> = withContext(io) {
            committed?.let { (original, answer) ->
                require(original.operationId == mutation.operationId && original.body == mutation.body)
                replays++
                return@withContext ChannelResult.Success(ChannelMutationValue.Command(answer.copy(
                    receipt = answer.receipt!!.copy(replayed = true))))
            }
            kinds += mutation.commandKind.toString()
            require(mutation.expectedModeRevision == latest.revision && mutation.expectedSessionRevision == saved.revision)
            if (latest.device_id != binding.deviceId) require(mutation.commandKind in setOf("take_over", "acquire_idle"))
            val response = issue(binding.deviceId, mutation.operationId)
            if (loseReply) {
                committed = mutation to response
                ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, mutation.operationId))
            } else ChannelResult.Success(ChannelMutationValue.Command(response))
        }
    }
    /** The same Rust-backed admission and publication adapters as the phone,
     * with a controllable decoder clock. A move remains a possible host. */
    private class Screen(
        private val host: PlaybackSessionHost,
        scope: CoroutineScope,
        runtime: ChannelRuntimeControllerBinding,
        private val solo: Boolean,
    ) : AutoCloseable {
        private val sent = mutableListOf<ClientFrame.Intent>()
        private val connection = RemoteContext("fixture", CH_DEVICE, 1u, 1u)
        private val clock = RemoteClock(connection, CH_SOURCE).also { it.observe(0u, 0u, 0u, 0) }
        private var at = 1L
        private var rendered = false
        private val adapter = RemoteAdapter(host, scope, { clock }, { connection }, { CH_SOURCE }, { at },
            { error("Unexpected handoff") }, {}, { _, _ -> }, deviceState("phone", true, false, 1_000_000u, null),
            sampleFacts = {
                OrdinaryPlaybackFacts(host.launchId, CH_MEDIA, at, at, 0, 700_000L, false, true, false,
                    rendered, 1f, 1f, null, 1_000_000L)
            }, channels = runtime)
        private val party = WatchParty(host, scope, { clock }, { at }, null,
            { sent.add(it as ClientFrame.Intent) }, adapter).also {
            adapter.party = it
            it.welcome(CH_SOURCE, 5u)
        }

        fun tune(idle: Boolean, start: (Boolean) -> Unit) {
            assertTrue(party.tune(CH_CHANNEL, solo, { true }, start))
            assertTrue(party.checkingChannel)
            val request = sent.single()
            assertEquals(PartyRequest.WatchChannel(CH_CHANNEL, solo), (request.intent as Intent.Party).request)
            val decision = PartyEvent.ChannelReady(request.id, CH_CHANNEL, !solo, idle)
            party.receive(decision)
            party.receive(decision)
            assertFalse(party.checkingChannel)
        }

        fun checkPausedOutput(directive: String) = runBlocking {
            sent.clear()
            adapter.sample(null)
            assertTrue("No pulse before a rendered frame", sent.isEmpty())
            rendered = true
            at += 1_000
            adapter.sample(null)
            val request = (sent.single().intent as Intent.Party).request
            if (solo) {
                assertEquals(PartyRequest.ChannelPulse(CH_CHANNEL, directive), request)
            } else {
                val output = checkNotNull((request as PartyRequest.ChannelPlayback).output)
                assertEquals(directive, output.launch)
                assertEquals(CH_CHANNEL, output.channel)
                assertEquals(700_000L, output.positionUs.toLong())
                assertFalse(output.playing)
            }
        }

        override fun close() { party.close(); clock.close() }
    }

    private fun simulate(personal: Boolean, remote: Boolean = true, same: Boolean = true, oldPlaying: Boolean = false, cold: Boolean = false, overlap: Boolean = false, move: Boolean = false,
        loseReply: Boolean = false, lateExit: Boolean = false, solo: Boolean = false) {
        val main = Dispatchers.Main.immediate
        val loop = org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
        check(!main.isDispatchNeeded(kotlin.coroutines.EmptyCoroutineContext))
        val scope = CoroutineScope(SupervisorJob() + main)
        val io = Worker()
        val wire = Wire(io, personal, remote, same, oldPlaying, loseReply)
        val dir = folder.newFolder().toPath()
        val journal = ChannelPendingFileStore({ dir }, io)
        var ack = 0
        var ready = !cold
        var prepared = 0
        var released = 0
        val source = MutableStateFlow(0)
        val host = PlaybackSessionHost({ null }, source, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs = 700L
                override val durationMs = 1000L
                override val playing = true
                override fun prepare(playback: PreparedPlayback) { prepared++ }
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() { released++ }
            }
        }, requestService = { true })
        val runtime = ChannelRuntimeControllerBinding(host, wire, journal, scope, { true }, source,
            routeResolver = { if (ready) PlaybackRouteContract(CH_SOURCE, CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source") else null },
            streamPreparation = { _, route, pos -> withContext(io) { ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", pos ?: 700, 60)) } },
            acknowledged = { _, _, _ -> ack++ }, launchRejected = { fail("Launch refused") }, now = { 100 },
            prepareRoute = { withContext(io) { ready = true }; true })
        val screen = if (solo || move) Screen(host, scope, runtime, solo) else null
        val c = runtime.controller
        val feature = ChannelFeatureAdapter(c, sources, runtime, { _, _, _ -> null }, scope, { 100 })
        val observed = mutableListOf<String>()
        host.channelDeviceName = { device -> observed += device; null }
        fun drain() {
            repeat(70) {
                loop.idle()
                if (io.jobs.isEmpty()) return
                io.step()
            }
            error("Unexpected I/O loop")
        }
        fun play() {
            if (move) c.offerMove(feature.snapshot().fence!!, wire.latest, "Living room")
            val view = feature.snapshot()
            var result: ApiResult<Unit>? = null
            fun start(idle: Boolean) {
                assertNull(result)
                val choices = view.board!!.playChoices
                val choice = when {
                    move -> ChannelPlayChoice.Move(checkNotNull(choices.move))
                    solo -> ChannelPlayChoice.Solo
                    else -> ChannelPlayChoice.Play
                }
                val admission = checkNotNull(choices.admission(idle, choice))
                scope.launch { result = feature.playLocal(view.fence!!, view, admission) }
            }
            if (screen == null) start(!move) else screen.tune(!move, ::start)
            loop.idle()
            assertTrue("Dispatch refused: " + result, result is ApiResult.Success)
            if (overlap && wire.kinds.isEmpty()) {
                // Leave a controller refresh scheduled just before journal clear returns.
                io.step()
                loop.idle()
                io.step()
                loop.idle()
                val prev = wire.saved
                val current = wire.latest
                wire.saved = paused.copy(session = paused.session.copy(future = paused.session.future.copy(evaluated_at = 101)))
                wire.latest = ChannelMode(12, CH_CHANNEL, CH_SOURCE, 3)
                android.os.Handler(android.os.Looper.getMainLooper()).post {
                    scope.launch { c.refreshRuntime(CH_CHANNEL) }
                    wire.saved = prev
                    wire.latest = current
                }
                io.step()
            }
            drain()
        }
        try {
            c.bind(channelBinding()); drain()
            c.open(CH_CHANNEL); drain()
            assertNull(host.context)
            val read = feature.snapshot()
            val card = wire.homeCard()
            assertEquals(!remote, read.canPlayFromHome(card, idle = false))
            assertTrue(read.canPlayFromHome(card, idle = true))
            assertFalse(read.canPlayFromHome(card.copy(sessionRevision = card.sessionRevision + 1), idle = true))
            val view = read.board!!
            assertEquals(if (remote) ChannelLocalPlayAction.CheckOtherDevice else ChannelLocalPlayAction.Resume, view.localPlay.action)
            assertNull(view.playChoices.move)
            if (remote) {
                assertNull(view.playChoices.admission(idle = false))
                assertFalse(c.claimSelection(read.fence!!, wire.latest, ChannelAdmission.Local))
                assertFalse(c.claimSelection(read.fence!!, wire.latest, ChannelAdmission.ConfirmedMove))
                assertFalse(c.claimSelection(read.fence!!, wire.latest.copy(revision = 11), ChannelAdmission.AcquireIdle))
                assertTrue(wire.kinds.isEmpty())
                assertEquals("Play on my own", view.playChoices.separate)
            }
            play()
            if (loseReply) {
                assertNull(host.context)
                assertEquals(0, prepared)
                assertTrue(c.admittedState().pending?.hadUncertainDelivery == true)
                assertTrue(feature.retryRecovery(read.fence!!))
                drain()
                assertEquals(1, wire.replays)
            }
            assertEquals(listOf(if (move) "take_over" else if (remote) "acquire_idle" else "resume"), wire.kinds)
            assertEquals(1, ack)
            assertEquals(CH_DEVICE, c.admittedState().mode?.device_id)
            assertNull(c.admittedState().pending)
            assertEquals(1L, host.launchId)
            assertEquals(1, prepared)
            assertEquals(0, released)
            assertTrue(observed.isEmpty())
            assertTrue(host.state.value is PlaybackPlayerState.Ready)

            val sourceTicket = when (val saved = wire.saved) {
                is ChannelSessionDocument.Finite -> saved.session.ticket!!
                is ChannelSessionDocument.Personal -> saved.session.ticket!!.ticket
            }
            screen?.checkPausedOutput(sourceTicket.directive_id)

            if (lateExit) {
                // The same phone obtained another ticket while this native
                // launch was closing. Its old Exit must not adopt the new one.
                wire.issue(CH_DEVICE, java.util.UUID.randomUUID().toString())
                host.finish()
                drain()
                assertEquals(listOf("acquire_idle"), wire.kinds)
                assertEquals(wire.latest, c.admittedState().mode)
                assertEquals(wire.saved, c.retainedSession(CH_CHANNEL))
                assertNull(c.admittedState().pending)
                return
            }

            // Only a later generation on a different device may retire this launch.
            wire.issue(CH_SOURCE, java.util.UUID.randomUUID().toString())
            var refresh: ChannelResult<Unit>? = null
            scope.launch { refresh = c.refreshRuntime(CH_CHANNEL) }
            drain()
            assertTrue(refresh is ChannelResult.Success)
            assertEquals(CH_SOURCE, c.admittedState().mode?.device_id)
            assertTrue(host.state.value is PlaybackPlayerState.Error)
            assertEquals(1, released)
            assertTrue(CH_SOURCE in observed)
            assertEquals(1, wire.kinds.size)
        } finally {
            screen?.close()
            host.close()
            scope.cancel()
            loop.idle()
            io.close()
        }
    }
    @Test fun soloLineupRenewsOnlyAfterRendering() { simulate(false, solo = true) }
    @Test fun soloRotationRenewsOnlyAfterRendering() { simulate(true, solo = true) }
    @Test fun lostReplyReplaysOneRotationClaim() { simulate(true, loseReply = true) }
    @Test fun lostReplyReplaysOneLineupClaim() { simulate(false, loseReply = true) }
    @Test fun lateExitCannotReleaseNewLineup() { simulate(false, lateExit = true) }
    @Test fun lateExitCannotReleaseNewRotation() { simulate(true, lateExit = true) }
    @Test fun confirmedMoveStartsRotationOnce() { simulate(true, move = true) }
    @Test fun confirmedMoveStartsLineupOnce() { simulate(false, move = true) }
    @Test fun pausedRotationStartsOnce() { simulate(true) }
    @Test fun abandonedPlayingRotationStartsOnce() { simulate(true, oldPlaying = true) }
    @Test fun pausedLineupStartsOnce() { simulate(false) }
    @Test fun localResumeStartsOnce() { simulate(true, remote = false) }
    @Test fun delayedRouteStartsOnce() { simulate(true, cold = true) }
    @Test fun otherSelectedChannelStartsOnce() { simulate(true, same = false) }
    @Test fun refreshQueuedBeforeJournalClearCannotRetireNewLaunch() { simulate(true, overlap = true) }
}
