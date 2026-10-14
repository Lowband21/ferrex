package com.ferrex.android.ui.home

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
class PhoneChannelRemotePlayTest {
    @Test fun heldBoardEntryRechecksLatestDefinitionSceneAndActualDestinationBeforeStaging() = runTest {
        val transport = FakeChannelTransport()
        val store = MemoryChannelStore()
        var revision = 1L
        var active = channelBinding()
        val channel = ChannelController(object : ChannelTransport by transport {
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) =
                ChannelResult.Success(ChannelDocument.Personal(personalDefinition().copy(revision = revision)))
        }, store, backgroundScope, { it == active }, RecordingChannelEffects())
        channel.bind(active); runCurrent(); channel.open(CH_CHANNEL); runCurrent()
        fun latest() = channelFeatureReadModel(channel.state.value, null, emptyList(), ChannelRuntimeReadState(false),
            ChannelMediaIdentityResolver { _, _, _ -> null }, 100)
        val authority = CompanionAuthority(active.origin, active.route.identity.accountId, "login")
        val target = CompanionTarget(ReceiverKey("receiver", "incarnation"), "Living room", CompanionPlatform.AndroidTv, 60000,
            setOf(CompanionCapability.PlayNow))
        val companion = CompanionController(object : CompanionOperationTransport {
            override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("Staging is not submission")
            override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("No recovery read")
        }, { 100 })
        companion.bindAuthority(authority); assertTrue(companion.publishTargets(companion.readFence()!!, listOf(target)))
        val selected = companion.chooseDestination(target.key)!!
        assertTrue(companion.publishSelection(selected, CompanionSelection(authority, target, "grant", 1, 60000, target.capabilities)))
        assertTrue(companion.publishObservation(selected, CompanionObservation(receiver = target.key, sequence = 1,
            sessionId = null, sessionRevision = 0, controlEpoch = 4, contextReference = null, title = "Idle",
            status = CompanionPlaybackStatus.Idle, positionMillis = null, durationMillis = null, observedAtMillis = 100,
            freshUntilMillis = 60000, capabilities = target.capabilities, contextKind = null)))
        val frame = CompanionActionFence.capture(companion.state.value)!!
        var idleSupported = true
        var callerCurrent = true
        var stages = 0
        fun capture(model: ChannelFeatureReadModel) = phoneChannelRemotePlay(model.fence!!, model.board!!, frame, ::latest,
            { callerCurrent }, { requested, captured -> idleSupported && captured.matches(companion.state.value,
                CompanionCommand.PlayItem(requested, Placement.Now)) }, { requested, captured, title ->
                assertEquals(CompanionStartTarget.PersonalChannel(CH_CHANNEL), requested)
                assertSame(frame, captured); assertEquals(model.board!!.board.title, title); stages++; true
            })!!
        val original = latest()
        val held = capture(original)
        assertTrue(held.stage(original.fence, original.board!!)); assertEquals(1, stages)
        // The leaf still passes its old model; the real factory must consult the latest owner.
        revision = 2; channel.reload(); runCurrent()
        assertFalse(held.stage(original.fence, original.board!!)); assertEquals(1, stages)
        val changed = latest(); val changedEntry = capture(changed)
        idleSupported = false
        assertFalse(changedEntry.stage(changed.fence, changed.board!!)); idleSupported = true
        callerCurrent = false
        assertFalse(changedEntry.stage(changed.fence, changed.board!!)); callerCurrent = true
        channel.showDirectory(); channel.open(CH_CHANNEL); runCurrent()
        assertFalse(changedEntry.stage(changed.fence, changed.board!!))
        val reopened = latest(); val reopenedEntry = capture(reopened)
        assertNotNull(companion.chooseDestination(target.key)) // Explicit same-target ABA is a new choice.
        assertFalse(reopenedEntry.stage(reopened.fence, reopened.board!!))
        active = channelBinding(login = "replacement"); channel.bind(active); runCurrent(); channel.open(CH_CHANNEL); runCurrent()
        assertFalse(reopenedEntry.stage(reopened.fence, reopened.board!!))
        assertEquals(1, stages); assertTrue(transport.mutations.isEmpty()); assertTrue(store.records.isEmpty())
    }
}
