@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.os.Looper
import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class ChannelRetainedResumeTest {
    @Test fun acknowledgedPauseResumeKeepsOneNativePreparationAndBufferAndReportsWithTheNewTicket() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try { for (personal in listOf(false, true)) {
            val f = Fixture(this, personal)
            try {
                f.start(); runCurrent()
                val original = f.host.context as ChannelExecutionContext
                val originalSource = original.channel
                val native = f.host.player; val launch = f.host.launchId; val generation = f.host.nativeGeneration
                val oldControls = f.host.screenPlayer!!
                val results = mutableListOf<PlaybackControlResult>()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false), completed = results::add)); runCurrent()
                assertEquals(listOf(PlaybackControlResult.Applied), results); assertFalse(f.wanted)
                assertEquals(1, f.preparations); assertEquals(0, f.releases)
                f.buffered = 990 // Filling while paused changes neither the issued cursor nor player.
                results.clear()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true), completed = results::add)); runCurrent()
                assertEquals(listOf(PlaybackControlResult.Applied), results)
                assertEquals(listOf("resume", "pause", "resume_retained"), f.mutations.map { it.commandKind })
                assertSame(native, f.host.player); assertEquals(launch, f.host.launchId); assertEquals(generation, f.host.nativeGeneration)
                assertEquals(1, f.allocations); assertEquals(1, f.preparations); assertEquals(0, f.releases)
                assertEquals(700L, f.position); assertEquals(990L, f.host.player!!.bufferedPosition); assertTrue(f.wanted)
                assertEquals(0, f.seeks)
                val adopted = f.host.context as ChannelExecutionContext
                assertNotSame(original, adopted); assertEquals(originalSource, original.channel)
                assertNotEquals(original.channel, adopted.channel)
                oldControls.pause(); oldControls.seekTo(0); runCurrent()
                assertTrue(f.wanted); assertEquals(0, f.seeks); assertEquals(3, f.mutations.size)
                advanceTimeBy(10_000); runCurrent()
                val checkpoint = f.mutations.last { it.commandKind == "checkpoint" }
                when (val source = adopted.channel) {
                    is ChannelPlaybackContext.Finite -> assertEquals(source.ticket,
                        (channelJson.decodeFromString<FiniteCommandRequest>(checkpoint.body).command as FiniteCommand.Checkpoint).observation.ticket)
                    is ChannelPlaybackContext.Personal -> assertEquals(source.ticket,
                        (channelJson.decodeFromString<PersonalCommandRequest>(checkpoint.body).command as PersonalCommand.Checkpoint).observation.ticket)
                }
                assertEquals(1, f.preparations); assertEquals(990L, f.buffered)
            } finally { f.close(); runCurrent() }
        } } finally { Dispatchers.resetMain() }
    }

    @Test fun heldRetainedResumeCannotAdoptAfterBackReplacementAuthorityLossOrDefinitiveFailure() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try { for (personal in listOf(false, true)) for (change in listOf("back", "replacement", "authority", "rejected")) {
            val f = Fixture(this, personal)
            val reply = CompletableDeferred<Unit>()
            try {
                f.start(); runCurrent()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false))); runCurrent()
                f.resumeGate = reply
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true))); runCurrent()
                assertTrue(f.mutations.any { it.commandKind == "resume_retained" })
                var replacement: PlaybackContext? = null
                when (change) {
                    "back" -> f.host.finish()
                    "replacement" -> {
                        replacement = object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }
                        val bound = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
                            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(f.route, "https://fixture.test/replacement", 0, 60)) })
                        assertTrue(f.host.launchExecution(PlaybackExecution(replacement, f.route, bound, f.changes)))
                    }
                    "authority" -> { f.authority = false; f.changes.value++ }
                    "rejected" -> f.rejectRetained = true
                }
                runCurrent()
                val allocations = f.allocations; val preparations = f.preparations; val launch = f.host.launchId
                reply.complete(Unit); runCurrent()
                assertEquals(allocations, f.allocations); assertEquals(preparations, f.preparations); assertEquals(launch, f.host.launchId)
                if (replacement != null) assertSame(replacement, f.host.context)
                else if (change != "rejected") assertNull(f.host.activeRoute)
                else { assertFalse(f.wanted); assertEquals(900L, f.buffered); assertEquals(0, f.releases) }
            } finally { reply.complete(Unit); f.close(); runCurrent() }
        } } finally { Dispatchers.resetMain() }
    }

    @Test fun olderServerNeverReceivesTheRetainedResumeExtension() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try {
            val f = Fixture(this, personal = true)
            try {
                f.retainedVersion = null
                f.start(); runCurrent()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false))); runCurrent()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true))); runCurrent()
                assertFalse(f.mutations.any { it.commandKind == "resume_retained" })
                assertEquals(2, f.mutations.count { it.commandKind == "resume" })
            } finally { f.close(); runCurrent() }
        } finally { Dispatchers.resetMain() }
    }

    @Test fun lostRetainedResumeAckReplaysTheOriginalReceiptAndKeepsThePreparedPlayer() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try { for (personal in listOf(false, true)) {
            val f = Fixture(this, personal)
            try {
                f.start(); runCurrent()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false))); runCurrent()
                val native = f.host.player; val generation = f.host.nativeGeneration
                f.buffered = 990; f.loseRetainedReply = true
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true))); runCurrent()
                val original = f.binding.controller.admittedState().pending!!.mutation
                assertEquals("resume_retained", original.commandKind)
                assertTrue(f.binding.controller.admittedState().pending!!.hadUncertainDelivery)
                assertSame(native, f.host.player); assertFalse(f.wanted)
                assertTrue(f.binding.controller.retryPending()); runCurrent()
                val attempts = f.mutations.filter { it.commandKind == "resume_retained" }
                assertEquals(2, attempts.size)
                assertEquals(listOf(original.operationId), attempts.map { it.operationId }.distinct())
                assertEquals(listOf(original.body), attempts.map { it.body }.distinct())
                assertNull(f.binding.controller.admittedState().pending); assertTrue(f.store.records.isEmpty())
                assertTrue(f.acknowledgements.any { it.operationId == original.operationId })
                assertSame(native, f.host.player); assertEquals(generation, f.host.nativeGeneration)
                assertEquals(1, f.preparations); assertEquals(0, f.releases)
                assertEquals(990L, f.buffered); assertTrue(f.wanted)
            } finally { f.close(); runCurrent() }
        } } finally { Dispatchers.resetMain() }
    }

    @Test fun throwingRetainedNativePlaySettlesTheAckAndReportsTheNewTicketWithoutReplayingIt() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try { for (personal in listOf(false, true)) {
            val f = Fixture(this, personal)
            try {
                f.start(); runCurrent()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false))); runCurrent()
                val oldControls = f.host.screenPlayer!!
                f.throwResumePlay = true
                val completed = mutableListOf<PlaybackControlResult>()
                assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true), completed = completed::add)); runCurrent()
                val accepted = f.mutations.single { it.commandKind == "resume_retained" }
                assertEquals(listOf(PlaybackControlResult.Rejected), completed)
                assertTrue(f.acknowledgements.any { it.operationId == accepted.operationId })
                assertNull(f.binding.controller.admittedState().pending); assertTrue(f.store.records.isEmpty())
                assertTrue(f.host.state.value is PlaybackPlayerState.Error)
                assertNull(f.host.player); assertEquals(1, f.releases)
                assertEquals(1, f.preparations); assertEquals(1, f.allocations)
                val failed = f.mutations.single { it.commandKind == "load_failed" }
                if (personal) {
                    val ticket = (channelJson.decodeFromString<PersonalCommandRequest>(failed.body).command as PersonalCommand.LoadFailed).ticket
                    assertEquals(accepted.operationId, ticket.ticket.directive_id)
                } else {
                    val ticket = (channelJson.decodeFromString<FiniteCommandRequest>(failed.body).command as FiniteCommand.LoadFailed).ticket
                    assertEquals(accepted.operationId, ticket.directive_id)
                }
                oldControls.play(); oldControls.seekTo(0); runCurrent()
                assertEquals(1, f.mutations.count { it.commandKind == "resume_retained" })
                assertEquals(0, f.seeks); assertEquals(1, f.preparations)
                assertTrue(f.binding.controller.settlement.value!!.result is ChannelResult.Success)
            } finally { f.close(); runCurrent() }
        } } finally { Dispatchers.resetMain() }
    }

    private class Fixture(private val test: TestScope, val personal: Boolean) {
        val scope = CoroutineScope(SupervisorJob() + StandardTestDispatcher(test.testScheduler))
        val changes = MutableStateFlow(0)
        var authority = true
        var wanted = true
        var position = 700L
        var buffered = 900L
        var allocations = 0; var preparations = 0; var releases = 0; var seeks = 0
        var resumeGate: CompletableDeferred<Unit>? = null
        var rejectRetained = false
        var loseRetainedReply = false
        var throwResumePlay = false
        private val retainedReceipts = mutableMapOf<String, ChannelCommandResponse>()
        val acknowledgements = mutableListOf<ChannelMutation>()
        val store = MemoryChannelStore()
        var retainedVersion: Int? = 1
        val mutations = mutableListOf<ChannelMutation>()
        val route = PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, .7, false, "source")
        private val commands = Player.Commands.Builder().addAll(Player.COMMAND_PLAY_PAUSE, Player.COMMAND_GET_VOLUME,
            Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
        private val native = java.lang.reflect.Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args ->
            when (method.name) {
                "getApplicationLooper" -> Looper.getMainLooper()
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getCurrentPosition" -> position
                "getDuration" -> 1000L
                "getBufferedPosition" -> buffered
                "getVolume" -> 1f
                "getPlaybackState" -> Player.STATE_READY
                "getPlayWhenReady", "isPlaying" -> wanted
                "setPlayWhenReady" -> {
                    val next = args!![0] as Boolean
                    if (next && throwResumePlay) { throwResumePlay = false; throw IllegalStateException("fixture native resume failed") }
                    wanted = next; null
                }
                "seekTo" -> { seeks++; position = args!![0] as Long; null }
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false; java.lang.Integer.TYPE -> 0; java.lang.Long.TYPE -> 0L
                    java.lang.Float.TYPE -> 0f; java.lang.Double.TYPE -> 0.0; else -> null
                }
            }
        } as Player
        val host = PlaybackSessionHost({ null }, changes, {
            allocations++
            object : SessionPlayer {
                override val media3 = native
                override val positionMs get() = position
                override val durationMs = 1000L
                override val playing get() = wanted
                override fun prepare(playback: PreparedPlayback) { preparations++; position = playback.startPositionMs; wanted = playback.playWhenReady }
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() { releases++; buffered = 0 }
            }
        })
        private val delegate = FakeChannelTransport()
        private val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Current", 1000, 700, finiteTicket().media_id)
        private val definition = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1,
            FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite", CH_CHANNEL,
                source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList()), false))
        private var mode = ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3)
        private var session: ChannelSessionDocument = if (personal) ChannelSessionDocument.Personal(personalSession()) else
            ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", listOf(entry)),
                0, true, 700, 1000, FiniteSessionStatus.Playing, finiteTicket()))
        private val transport = object : ChannelTransport by delegate {
            override suspend fun capabilities(binding: ChannelBinding) = ChannelResult.Success(channelCapabilities().copy(retained_resume_version = retainedVersion))
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = if (personal) delegate.list(binding, negotiation) else ChannelResult.Success(listOf(definition))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = if (personal) delegate.definition(binding, channelId, negotiation) else ChannelResult.Success(definition)
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(mode, listOf(session)))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(session)
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                mutations += mutation
                val kind = mutation.commandKind
                if (kind == "resume_retained") {
                    resumeGate?.await()
                    if (rejectRetained) return ChannelResult.Failure(ChannelFailure("channel_resume_refused", 409, ChannelDelivery.Rejected, mutation.operationId))
                    retainedReceipts[mutation.operationId]?.let { reply ->
                        return ChannelResult.Success(ChannelMutationValue.Command(reply.copy(receipt = reply.receipt!!.copy(replayed = true))))
                    }
                }
                val revision = mutation.expectedModeRevision!! + 1
                var directive: ChannelDirective? = null
                when (val old = session) {
                    is ChannelSessionDocument.Finite -> {
                        val command = channelJson.decodeFromString<FiniteCommandRequest>(mutation.body).command
                        var next = old.session.copy(revision = old.revision + 1)
                        if (command is FiniteCommand.Pause) next = next.copy(status = FiniteSessionStatus.Paused, position_ms = command.observation.position_ms)
                        if (command is FiniteCommand.LoadFailed) next = next.copy(status = FiniteSessionStatus.NeedsAttention)
                        if (kind == "resume" || kind == "resume_retained") {
                            val issued = (if (command is FiniteCommand.ResumeRetained) command.ticket else finiteTicket()).copy(
                                directive_id = mutation.operationId, server_generation = if (kind == "resume_retained") mode.generation + 1 else mode.generation,
                                resume_position_ms = next.position_ms)
                            next = next.copy(ticket = issued, status = FiniteSessionStatus.Playing); directive = ChannelDirective.Finite(issued)
                            mode = mode.copy(generation = issued.server_generation)
                        }
                        session = ChannelSessionDocument.Finite(next)
                    }
                    is ChannelSessionDocument.Personal -> {
                        val command = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body).command
                        var next = old.session.copy(revision = old.revision + 1)
                        if (command is PersonalCommand.Pause) {
                            next = next.copy(status = PersonalSessionStatus.Paused, ticket = null, position_ms = command.observation.position_ms)
                            mode = mode.copy(generation = mode.generation + 1)
                        }
                        if (command is PersonalCommand.LoadFailed) next = next.copy(status = PersonalSessionStatus.NeedsAttention)
                        if (kind == "resume" || kind == "resume_retained") {
                            val previous = if (command is PersonalCommand.ResumeRetained) command.ticket else personalTicket()
                            val issued = previous.copy(ticket = previous.ticket.copy(directive_id = mutation.operationId,
                                server_generation = if (kind == "resume_retained") mode.generation + 1 else mode.generation,
                                resume_position_ms = next.position_ms))
                            next = next.copy(ticket = issued, status = PersonalSessionStatus.Playing); directive = ChannelDirective.Personal(issued)
                            mode = mode.copy(generation = issued.ticket.server_generation)
                        }
                        session = ChannelSessionDocument.Personal(next)
                    }
                }
                mode = mode.copy(revision = revision)
                val response = ChannelCommandResponse(mode, session, directive,
                    ChannelCommandReceipt(mutation.operationId, revision, session.revision, false, true))
                if (kind == "resume_retained") {
                    retainedReceipts[mutation.operationId] = response
                    if (loseRetainedReply) {
                        loseRetainedReply = false
                        return ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, mutation.operationId))
                    }
                }
                return ChannelResult.Success(ChannelMutationValue.Command(response))
            }
        }
        val binding = ChannelRuntimeControllerBinding(host, transport, store, scope, { authority }, changes,
            routeResolver = { route }, streamPreparation = { _, _, offset -> ApiResult.Success(PreparedPlayback(route, "https://fixture.test/stream", offset ?: 700, 60)) },
            acknowledged = { _, mutation, _ -> acknowledgements += mutation }, launchRejected = {}, now = { 100 })
        fun start() {
            binding.controller.bind(channelBinding()); test.runCurrent(); binding.controller.open(CH_CHANNEL); test.runCurrent()
            assertTrue(if (personal) binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                else binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
            // The controller publishes startup asynchronously; tests assign the captured context after draining.
        }
        fun close() { host.close(); scope.cancel() }
    }
}
