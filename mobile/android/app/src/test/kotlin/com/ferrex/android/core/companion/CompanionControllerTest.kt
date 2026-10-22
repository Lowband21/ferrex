package com.ferrex.android.core.companion

import org.junit.Assert.*
import org.junit.Test

class CompanionControllerTest {
    private var now = 100L
    private val authority = CompanionAuthority("https://server.test", "account", "login-1")
    private val capabilities = CompanionCapability.entries.toSet()
    private val tv = CompanionTarget(ReceiverKey("tv", "inc-1"), "Living room", CompanionPlatform.AndroidTv, 10_000, capabilities)
    private val iced = CompanionTarget(ReceiverKey("iced", "inc-2"), "Desktop", CompanionPlatform.Iced, 10_000, capabilities)
    private val phone = CompanionTarget(ReceiverKey("phone", "inc-3"), "This phone", CompanionPlatform.AndroidPhone, 10_000, capabilities)
    private val submitted = mutableListOf<Pair<CompanionOperation, (CompanionReceipt) -> Unit>>()
    private val reads = mutableListOf<Pair<CompanionOperation, (CompanionReceipt) -> Unit>>()
    private val controller = CompanionController(object : CompanionOperationTransport {
        override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) { submitted += operation to complete }
        override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) { reads += operation to complete }
    }, { now })

    private fun grant(target: CompanionTarget = tv) = CompanionSelection(authority, target, "grant-${target.key.deviceSessionId}", 1, 5_000, capabilities)
    private fun observation(target: CompanionTarget = tv, sequence: Long = 1) = CompanionObservation(target.key, sequence,
        "session", 1, 1, "real-context", "Series name", "S02 E03 · Episode title", CompanionPlaybackStatus.Playing,
        24_000, 300_000, now, 4_000, capabilities, CompanionNext.Episode, .5f, false,
        listOf(CompanionTrack("audio", "English", true)), listOf(CompanionTrack("sub", "English", true)), 1,
        listOf(CompanionOneOff("once", "A one-off")))
    private fun ready(target: CompanionTarget = tv) {
        controller.bindAuthority(authority)
        assertTrue(controller.publishTargets(controller.readFence()!!, listOf(tv, iced, phone)))
        val fence = controller.chooseDestination(target.key)!!
        assertTrue(controller.publishSelection(fence, grant(target)))
        assertTrue(controller.publishObservation(fence, observation(target)))
    }
    private fun receipt(index: Int, status: CompanionOperationStatus) {
        val (op, callback) = submitted[index]; callback(CompanionReceipt(op.id, status))
    }

    @Test fun unknownMoveBlocksBothParticipantsButNotAnUnrelatedReceiver() {
        ready(tv)
        controller.request(CompanionCommand.Transfer(grant(iced), grant(tv), observation(tv)))
        receipt(0, CompanionOperationStatus.Unknown)
        val state = controller.state.value
        assertFalse(CompanionController.canRequest(state, CompanionCommand.Pause, now))
        val other = state.copy(destination = DestinationIntent(phone.key, phone.label), selection = grant(phone),
            observation = observation(phone))
        assertTrue(CompanionController.canRequest(other, CompanionCommand.Pause, now))
        assertFalse(CompanionController.canRequest(other.copy(destination = DestinationIntent(iced.key, iced.label),
            selection = grant(iced), observation = observation(iced)), CompanionCommand.Pause, now))
        assertEquals(CompanionOperationStatus.Unknown, state.operationJournal.single().status)
    }

    @Test fun retiredMoveReadbackReleasesOnlyItsOriginalFenceAndCannotClearANewerMove() {
        ready(); controller.request(CompanionCommand.Transfer(grant(iced)))
        val old = submitted.single().first
        receipt(0, CompanionOperationStatus.Unknown)
        assertTrue(controller.readback(old.id))
        val callback = reads.single().second
        callback(CompanionReceipt(old.id, CompanionOperationStatus.Superseded, 5))
        assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Transfer(grant(iced)), now))
        assertNull(controller.state.value.pendingMoveSource())
        controller.request(CompanionCommand.Transfer(grant(iced)))
        val current = submitted.last().first
        assertNotEquals(old.id, current.id)
        receipt(1, CompanionOperationStatus.Accepted)
        callback(CompanionReceipt(old.id, CompanionOperationStatus.Observed, 6))
        assertEquals(current, controller.state.value.operation!!.operation)
        assertEquals(CompanionOperationStatus.Accepted, controller.state.value.operation!!.status)
        assertEquals(CompanionOperationStatus.Superseded, controller.state.value.operationJournal.single { it.operation.id == old.id }.status)
        assertFalse(CompanionController.canRequest(controller.state.value, CompanionCommand.Pause, now))
    }

    @Test fun stopUsesReceiptOwnerWhileIdleSourceRemainsSelectedAndStaleDisplayedOwnerCannotStopAgain() {
        ready()
        controller.request(CompanionCommand.Transfer(grant(iced)))
        val (original, callback) = submitted.single()
        val owner = CompanionMoveOwner(com.ferrex.android.core.companion.wire.PlaybackSessionFence(
            com.ferrex.android.core.companion.wire.WireUuid("00000000-0000-0000-0000-000000000099"), 2), iced.key)
        callback(CompanionReceipt(original.id, CompanionOperationStatus.Unknown, 4, moveOwner = owner))
        controller.publishLive(listOf(tv, iced), tv, "connection", observation().copy(sessionId = null,
            status = CompanionPlaybackStatus.Idle, contextReference = null, localGeneration = 2))
        var stopped: CompanionPendingOperation? = null
        controller.moveStopRequest = { pending -> stopped = pending; java.util.concurrent.CompletableFuture.completedFuture(
            CompanionReceipt("stop", CompanionOperationStatus.Observed)) }
        val displayed = CompanionDisplayedCommand(CompanionCommand.Stop, CompanionActionFence.capture(controller.state.value)!!)
        assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Stop, now))
        assertEquals(CompanionOperationStatus.Observed, controller.request(displayed).join().status)
        assertEquals(owner, stopped!!.moveOwner)
        assertEquals(tv.key, controller.state.value.destination!!.key)
        assertEquals(1, submitted.size)
        callback(CompanionReceipt(original.id, CompanionOperationStatus.Unknown, 5, moveOwner = owner.copy(receiver = tv.key,
            session = owner.session.copy(ownershipRevision = 3), restoringSource = true)))
        assertTrue(controller.request(displayed).isCompletedExceptionally)
        assertEquals(owner, stopped!!.moveOwner)
        val updated = CompanionDisplayedCommand(CompanionCommand.Stop, CompanionActionFence.capture(controller.state.value)!!)
        controller.request(updated).join()
        assertEquals(tv.key, stopped!!.moveOwner!!.receiver)
    }

    @Test fun successfulLiveControlDismissesOnlyThePreviousTerminalNoticeAndRetainsItsExactHistory() {
        ready()
        controller.request(CompanionCommand.PlayItem(CompanionStartTarget.Movie("fixture", CompanionStartIntent.Resume), Placement.Now))
        val (original, callback) = submitted.single()
        val busy = companionProblem("receiver_busy")
        callback(CompanionReceipt(original.id, CompanionOperationStatus.Rejected, failure = busy))
        controller.publishLive(listOf(tv, iced), tv, "connection", observation())
        val completion = java.util.concurrent.CompletableFuture<CompanionReceipt>()
        controller.liveRequest = { _, _ -> completion }
        controller.request(CompanionCommand.Pause)
        assertEquals(busy, com.ferrex.android.ui.companion.PhoneCompanionPresentation.from(controller.state.value, now).failure)
        completion.complete(CompanionReceipt("live-pause", CompanionOperationStatus.Observed))
        assertNull(com.ferrex.android.ui.companion.PhoneCompanionPresentation.from(controller.state.value, now).failure)
        val retained = controller.state.value.operationJournal.single()
        assertEquals(original, retained.operation); assertEquals(CompanionOperationStatus.Rejected, retained.status)
        assertEquals(busy, retained.failure); assertEquals(1, submitted.size); assertTrue(reads.isEmpty())
    }

    @Test fun successfulLiveControlDoesNotHideANewerRejectionOrAnUnsettledMove() {
        ready()
        controller.publishLive(listOf(tv, iced), tv, "connection", observation())
        val first = java.util.concurrent.CompletableFuture<CompanionReceipt>()
        controller.liveRequest = { _, _ -> first }
        controller.request(CompanionCommand.Pause)
        controller.request(CompanionCommand.PlayItem(CompanionStartTarget.Movie("fixture", CompanionStartIntent.Resume), Placement.Now))
        val (original, callback) = submitted.single()
        callback(CompanionReceipt(original.id, CompanionOperationStatus.Rejected, failure = companionProblem("receiver_busy")))
        first.complete(CompanionReceipt("earlier-pause", CompanionOperationStatus.Observed))
        assertEquals(original, controller.state.value.operation!!.operation)
        controller.request(CompanionCommand.Transfer(grant(iced)))
        val (move, moveCallback) = submitted.last()
        moveCallback(CompanionReceipt(move.id, CompanionOperationStatus.Unknown))
        val second = java.util.concurrent.CompletableFuture<CompanionReceipt>()
        controller.liveRequest = { _, _ -> second }
        controller.request(CompanionCommand.Pause)
        second.complete(CompanionReceipt("current-pause", CompanionOperationStatus.Observed))
        assertEquals(move, controller.state.value.operation!!.operation)
        assertEquals(CompanionOperationStatus.Unknown, controller.state.value.operation!!.status)
    }

    @Test fun liveFailureSurvivesSamplesAndCannotLeakIntoAnotherSelection() {
        ready()
        controller.publishLive(listOf(tv, iced), tv, "connection", observation())
        val completion = java.util.concurrent.CompletableFuture<CompanionReceipt>()
        controller.liveRequest = { _, _ -> completion }
        controller.request(CompanionCommand.Pause)
        val failure = companionProblem("connection_lost", uncertain = true)
        completion.complete(CompanionReceipt("live-control", CompanionOperationStatus.Unknown, failure = failure))
        controller.publishLive(listOf(tv, iced), tv, "connection", observation(sequence = 2))
        assertEquals(failure, controller.state.value.controlFailure)
        controller.publishLive(listOf(tv, iced), iced, "connection", observation(iced))
        assertNull(controller.state.value.controlFailure)
        assertTrue(submitted.isEmpty())
    }

    @Test fun typedUncertaintyIsRetainedWithTheOriginalReceiptWithoutChangingObservedPlayback() {
        ready()
        controller.request(CompanionCommand.Transfer(grant(iced), grant(tv), observation(tv)))
        val (original, callback) = submitted.single()
        val failure = companionProblem("source_pause_unconfirmed", uncertain = true)
        callback(CompanionReceipt(original.id, CompanionOperationStatus.Unknown, 3, failure = failure))
        assertEquals(failure, controller.state.value.operation!!.failure)
        assertEquals(CompanionRecoveryAction.CheckOriginal, failure.recovery)
        assertEquals(tv.key, controller.state.value.destination!!.key)
        assertEquals(CompanionPlaybackStatus.Playing, controller.state.value.observation!!.status)
        controller.readback(original.id)
        assertEquals(original, reads.single().first)
        assertEquals(1, submitted.size)
    }

    @Test fun freshPresenceExtendsTargetWithoutChangingSelectionOrOperationIdentity() {
        ready(); val fence = controller.readFence()!!
        assertTrue(controller.publishTargets(fence, listOf(tv.copy(eligibleUntilMillis = 30_000), iced, phone)))
        assertEquals(30_000, controller.state.value.selection!!.target.eligibleUntilMillis)
        assertEquals(fence, controller.readFence())
        assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Pause, now))
    }

    @Test fun liveTargetRestartRetainsUnknownHistoryWithoutBlockingTheNewInstanceOrAdoptingItsCallbacks() {
        ready()
        controller.publishLive(listOf(tv), tv, "connection", observation())
        controller.request(CompanionCommand.Next(CompanionNext.Episode))
        receipt(0, CompanionOperationStatus.Unknown)
        val original = submitted.single().first
        val restarted = tv.copy(key = tv.key.copy(incarnation = "restarted"))
        controller.publishLive(listOf(restarted), restarted, "connection", observation(restarted))
        assertNull(controller.state.value.operation)
        assertEquals(CompanionOperationStatus.Unknown, controller.state.value.operationJournal.single().status)
        assertEquals(restarted.key, controller.state.value.selection!!.target.key)
        controller.request(CompanionCommand.Next(CompanionNext.Episode))
        assertEquals(2, submitted.size)
        receipt(0, CompanionOperationStatus.Observed)
        assertEquals(submitted[1].first.id, controller.state.value.operation!!.operation.id)
        assertEquals(CompanionOperationStatus.Sending, controller.state.value.operation!!.status)
        assertEquals(CompanionOperationStatus.Observed,
            controller.state.value.operationJournal.single { it.operation.id == original.id }.status)
    }

    @Test fun displayedActionsNeverRetargetAfterDeviceContextOrQueueChangesButPassiveSamplesRemainUsable() {
        ready()
        val displayedA = CompanionActionFence.capture(controller.state.value)!!
        val commands = listOf(CompanionCommand.Pause, CompanionCommand.Seek(25_000), CompanionCommand.AudioTrack("audio"),
            CompanionCommand.SubtitleTrack("sub"), CompanionCommand.RemoveOneOff("once"), CompanionCommand.MoveOneOff("once", null))
        // Same track/entry IDs and capable playback on B must not make an old A callback applicable.
        ready(iced)
        commands.forEach { assertTrue(controller.request(CompanionDisplayedCommand(it, displayedA)).isCompletedExceptionally) }
        assertTrue(submitted.isEmpty())
        ready(tv) // Even returning to the same A grant/identity is a new explicit choice.
        assertTrue(controller.request(CompanionDisplayedCommand(CompanionCommand.Pause, displayedA)).isCompletedExceptionally)
        val displayedContext = CompanionActionFence.capture(controller.state.value)!!
        val fence = controller.readFence()!!
        assertTrue(controller.publishObservation(fence, observation(sequence = 2).copy(localGeneration = 7, sessionRevision = 2)))
        commands.forEach { assertTrue(controller.request(CompanionDisplayedCommand(it, displayedContext)).isCompletedExceptionally) }
        assertTrue(submitted.isEmpty())
        val displayedQueue = CompanionActionFence.capture(controller.state.value)!!
        assertTrue(controller.publishQueue(fence, tv.key, "session", 2, observation().oneOffs))
        assertTrue(controller.request(CompanionDisplayedCommand(CompanionCommand.RemoveOneOff("once"), displayedQueue)).isCompletedExceptionally)
        assertTrue(submitted.isEmpty())
        // Ordinary playback progress may advance without turning a callback into another context.
        val displayedPassive = CompanionActionFence.capture(controller.state.value)!!
        assertTrue(controller.publishObservation(fence, controller.state.value.observation!!.copy(sequence = 3, positionMillis = 28_000)))
        controller.request(CompanionDisplayedCommand(CompanionCommand.Seek(25_000), displayedPassive))
        assertEquals(1, submitted.size)
        assertEquals(tv.key, submitted.single().first.selection.target.key)
        assertEquals(7L, submitted.single().first.expectedObservation!!.localGeneration)
        assertEquals(CompanionCommand.Seek(25_000), submitted.single().first.command)
    }

    @Test fun anyPairCompletionFollowsReceiverWhileNormalDestinationIsDifferentAndFencesLaterChoice() {
        ready(phone)
        val source = grant(tv)
        val command = CompanionCommand.Transfer(grant(iced), source, observation(tv))
        assertTrue(CompanionController.canRequest(controller.state.value, command, now))
        controller.request(command)
        val op = submitted.single().first
        assertEquals(phone.key, op.normalDestination)
        assertEquals(tv.key, op.selection.target.key)
        assertTrue(controller.publishCompletedTransfer(op.id, observation(iced)))
        assertEquals(iced.key, controller.state.value.destination!!.key)
        assertFalse(controller.publishCompletedTransfer(op.id, observation(iced, 2)))
    }

    @Test fun accountAndLoginReplacementInvalidateTargetsAndEveryDelayedCallback() {
        ready(); val fence = controller.readFence()!!
        val completion = controller.request(CompanionCommand.Pause)
        controller.bindAuthority(authority.copy(loginGeneration = "login-2"))
        assertEquals(CompanionOperationStatus.Superseded, completion.join().status)
        assertFalse(controller.publishTargets(fence, listOf(tv)))
        assertFalse(controller.publishSelection(fence, grant()))
        assertFalse(controller.publishObservation(fence, observation(sequence = 2)))
        receipt(0, CompanionOperationStatus.Observed)
        assertNull(controller.state.value.destination); assertNull(controller.state.value.observation)
    }

    @Test fun selectionRaceCannotInstallOldTargetAndUnavailableNeverFallsBackToPhone() {
        ready(); val old = controller.readFence()!!
        val selectedPhone = controller.chooseDestination(phone.key)!!
        assertFalse(controller.publishSelection(old, grant()))
        assertTrue(controller.publishSelection(selectedPhone, grant(phone)))
        controller.publishTargets(selectedPhone, listOf(tv, iced))
        assertEquals("This phone", controller.state.value.destination?.label)
        assertEquals(DestinationStatus.Unavailable, controller.state.value.destinationStatus)
        assertNull(controller.state.value.selection)
        assertTrue(controller.request(CompanionCommand.Play).isCompletedExceptionally)
    }

    @Test fun lostAcknowledgementReadsOriginalOperationAndNeverReplaysOnReconnect() {
        ready(); controller.request(CompanionCommand.Pause)
        receipt(0, CompanionOperationStatus.Unknown)
        assertTrue(controller.request(CompanionCommand.Pause).isCompletedExceptionally)
        assertTrue(controller.readback()); assertTrue(controller.readback())
        assertEquals(1, submitted.size)
        assertEquals(submitted.single().first, reads[0].first)
        assertEquals(reads[0].first, reads[1].first)
        reads[1].second(CompanionReceipt(reads[1].first.id, CompanionOperationStatus.Accepted))
        assertEquals(CompanionPlaybackStatus.Playing, controller.state.value.observation?.status)
        assertEquals(24_000L, controller.state.value.observation?.positionMillis)
        assertEquals(CompanionOperationStatus.Accepted, controller.state.value.operation?.status)
    }

    @Test fun newerFactualUnknownUpdatesAcceptanceWhileTransportFailureAndStaleReceiptDoNot() {
        ready(); controller.request(CompanionCommand.Pause)
        val (operation, callback) = submitted.single()
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Accepted, 2))
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown))
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown, 1))
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown, 2))
        assertEquals(CompanionOperationStatus.Accepted, controller.state.value.operation!!.status)
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown, 3))
        assertEquals(CompanionOperationStatus.Unknown, controller.state.value.operation!!.status)
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Accepted, 2))
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Observed, 2))
        assertEquals(CompanionOperationStatus.Unknown, controller.state.value.operation!!.status)
        assertEquals(3L, controller.state.value.operation!!.serverSequence)
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Observed, 4))
        assertEquals(CompanionOperationStatus.Observed, controller.state.value.operation!!.status)
        assertNull(controller.state.value.problem)
        assertEquals(CompanionPlaybackStatus.Playing, controller.state.value.observation!!.status)
    }

    @Test fun receiptCorrelationAndRemoteSupersessionPreventOldSuccessFromTakingOver() {
        ready(); val fence = controller.readFence()!!
        controller.request(CompanionCommand.Pause)
        submitted[0].second(CompanionReceipt("different", CompanionOperationStatus.Observed))
        assertEquals(CompanionOperationStatus.Sending, controller.state.value.operation?.status)
        assertTrue(controller.publishObservation(fence, observation(sequence = 2).copy(controlEpoch = 2)))
        receipt(0, CompanionOperationStatus.Observed)
        assertEquals(CompanionOperationStatus.Superseded, controller.state.value.operation?.status)
    }

    @Test fun ownObservedEpochChangeDoesNotSupersedeTheCorrelatedOperation() {
        ready(); val fence = controller.readFence()!!
        controller.request(CompanionCommand.Pause)
        val id = submitted.single().first.id
        assertTrue(controller.publishObservation(fence, observation(sequence = 2).copy(controlEpoch = 2,
            status = CompanionPlaybackStatus.Paused, causedByOperationId = id)))
        receipt(0, CompanionOperationStatus.Observed)
        assertEquals(CompanionOperationStatus.Observed, controller.state.value.operation?.status)
        assertEquals(CompanionPlaybackStatus.Paused, controller.state.value.observation?.status)
    }

    @Test fun capabilityIntersectionTrackIdsNextKindAndExpiryGateActualCommands() {
        ready(); val s = controller.state.value
        assertTrue(CompanionController.canRequest(s, CompanionCommand.Next(CompanionNext.Episode), now))
        assertFalse(CompanionController.canRequest(s, CompanionCommand.Next(CompanionNext.Turn), now))
        assertFalse(CompanionController.canRequest(s, CompanionCommand.AudioTrack("invented"), now))
        assertFalse(CompanionController.canRequest(s, CompanionCommand.Volume(Float.NaN), now))
        assertFalse(CompanionController.canRequest(s, CompanionCommand.Seek(400_000), now))
        assertFalse(CompanionController.canRequest(s.copy(selection = grant().copy(allowed = emptySet())), CompanionCommand.Pause, now))
        assertFalse(CompanionController.canRequest(s, CompanionCommand.Pause, 4_001))
        now = 10_001; controller.expire()
        assertEquals(DestinationStatus.Unavailable, controller.state.value.destinationStatus)
        assertEquals("Living room", controller.state.value.destination?.label)
    }

    @Test fun anyPairTransferSupportsTvToIcedAndFencesForeignOrSameDestination() {
        ready()
        assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Transfer(grant(iced)), now))
        assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Transfer(grant(phone)), now))
        assertFalse(CompanionController.canRequest(controller.state.value, CompanionCommand.Transfer(grant()), now))
        assertFalse(CompanionController.canRequest(controller.state.value,
            CompanionCommand.Transfer(grant(iced).copy(authority = authority.copy(accountId = "other"))), now))
        controller.request(CompanionCommand.Transfer(grant(iced)))
        val op = submitted.single().first
        assertEquals(tv.key, op.selection.target.key)
        assertEquals(iced.key, (op.command as CompanionCommand.Transfer).destination.target.key)
        assertEquals("real-context", controller.state.value.observation?.contextReference)
    }

    @Test fun oldIncarnationAndConflictingIcedOwnersAreIneligible() {
        ready(); val fence = controller.readFence()!!
        assertFalse(controller.publishTargets(fence, listOf(iced, iced.copy(key = iced.key.copy(incarnation = "other-mode")))))
        assertTrue(controller.publishTargets(fence, listOf(tv.copy(key = tv.key.copy(incarnation = "restarted")), iced, phone)))
        assertNull(controller.state.value.selection)
        assertNull(controller.chooseDestination(tv.key))
        assertEquals(tv.key, controller.state.value.destination?.key)
    }
    @Test fun switchingDestinationRetainsUncertainOperationForReadbackWithoutChangingNormalSelection() {
        ready(); controller.request(CompanionCommand.Pause)
        val op = submitted.single().first
        val newFence = controller.chooseDestination(phone.key)!!
        controller.publishSelection(newFence, grant(phone))
        controller.publishObservation(newFence, observation(phone))
        assertEquals(CompanionOperationStatus.Unknown, controller.state.value.operationJournal.single().status)
        assertTrue(controller.readback(op.id))
        assertEquals(op, reads.single().first)
        reads.single().second(CompanionReceipt(op.id, CompanionOperationStatus.Observed))
        assertEquals(phone.key, controller.state.value.selection?.target?.key)
        assertEquals(phone.key, controller.state.value.observation?.receiver)
        assertEquals(CompanionOperationStatus.Observed, controller.state.value.operationJournal.single().status)
    }

    @Test fun passiveNewerSnapshotKeepsOperationWhileGenerationReplacementFencesIt() {
        ready(); val fence = controller.readFence()!!
        controller.request(CompanionCommand.Pause)
        assertTrue(controller.publishObservation(fence, observation(sequence = 2).copy(positionMillis = 25_000, sessionRevision = 2)))
        assertEquals(CompanionOperationStatus.Sending, controller.state.value.operation?.status)
        assertTrue(controller.publishObservation(fence, controller.state.value.observation!!))
        assertFalse(controller.publishObservation(fence, controller.state.value.observation!!.copy(positionMillis = 26_000)))
        assertTrue(controller.publishObservation(fence, observation(sequence = 3).copy(localGeneration = 2)))
        assertEquals(CompanionOperationStatus.Superseded, controller.state.value.operation?.status)
    }

    @Test fun playNextAllowsOnlyIndividualMoviesAndEpisodesWhileChannelsRequireNow() {
        ready(); val s = controller.state.value
        assertTrue(CompanionController.canRequest(s, CompanionCommand.PlayItem(
            CompanionStartTarget.Movie("movie", CompanionStartIntent.Resume), Placement.Next), now))
        assertTrue(CompanionController.canRequest(s, CompanionCommand.PlayItem(
            CompanionStartTarget.Episode("episode", CompanionStartIntent.Resume), Placement.Next), now))
        assertFalse(CompanionController.canRequest(s, CompanionCommand.PlayItem(CompanionStartTarget.FiniteChannel("finite"), Placement.Next), now))
        assertFalse(CompanionController.canRequest(s, CompanionCommand.PlayItem(CompanionStartTarget.PersonalChannel("personal"), Placement.Next), now))
        assertTrue(CompanionController.canRequest(s, CompanionCommand.PlayItem(CompanionStartTarget.PersonalChannel("personal"), Placement.Now), now))
    }

    @Test fun expiryTickPublishesObservationFreshnessAndCurrentTargetsNarrowBothTransferEndpoints() {
        ready(); val fence = controller.readFence()!!
        val active = controller.state.value
        assertTrue(active.observationFresh)
        assertTrue(controller.publishTargets(fence, listOf(tv.copy(capabilities = capabilities - CompanionCapability.Seek),
            iced.copy(capabilities = capabilities - CompanionCapability.Transfer), phone)))
        assertFalse(CompanionController.canRequest(controller.state.value, CompanionCommand.Seek(20_000), now))
        assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Pause, now))
        assertFalse(CompanionController.canRequest(controller.state.value, CompanionCommand.Transfer(grant(iced)), now))
        val beforeExpiry = controller.state.value
        now = 4_000
        controller.expire()
        assertNotEquals(beforeExpiry, controller.state.value)
        assertEquals(DestinationStatus.Selected, controller.state.value.destinationStatus)
        assertFalse(controller.state.value.observationFresh)
        assertEquals(active.observation, controller.state.value.observation)
        assertFalse(CompanionController.canRequest(controller.state.value, CompanionCommand.Pause, now))
        assertTrue(controller.publishObservation(fence, observation(sequence = 2).copy(freshUntilMillis = 4_500)))
        assertTrue(controller.state.value.observationFresh)
        assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Pause, now))
    }

    @Test fun completionFactRetainsReceiptWithoutFollowingAndRetiredCallbackCannotPublishIt() {
        ready(); controller.request(CompanionCommand.Transfer(grant(iced)))
        val (operation, callback) = submitted.single()
        val completion = CompanionTransferCompletion(operation.id, 5, tv.key, iced.key)
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Accepted, 4, completion.copy(serverSequence = 4)))
        assertNull(controller.state.value.operation?.transferCompletion)
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Observed, 5, completion))
        assertEquals(completion, controller.state.value.operation?.transferCompletion)
        assertEquals(tv.key, controller.state.value.destination?.key)
        assertEquals(tv.key, controller.state.value.observation?.receiver)
        controller.bindAuthority(authority.copy(loginGeneration = "replacement"))
        val replaced = controller.state.value
        callback(CompanionReceipt(operation.id, CompanionOperationStatus.Observed, 6, completion.copy(serverSequence = 6)))
        assertEquals(replaced, controller.state.value)
    }

    @Test fun transferFollowsReceiverOnlyOnConfirmedCompleteAndFencesLaterExplicitChoice() {
        ready(); controller.request(CompanionCommand.Transfer(grant(iced)))
        val id = submitted.single().first.id
        receipt(0, CompanionOperationStatus.Accepted)
        assertEquals(tv.key, controller.state.value.destination?.key)
        assertTrue(controller.publishCompletedTransfer(id, observation(iced)))
        assertEquals(iced.key, controller.state.value.selection?.target?.key)
        assertEquals(iced.key, controller.state.value.observation?.receiver)
        assertEquals(CompanionOperationStatus.Observed, controller.state.value.operation?.status)
        assertFalse(controller.publishCompletedTransfer(id, observation(iced, sequence = 2)))
        val fence = controller.chooseDestination(tv.key)!!
        controller.publishSelection(fence, grant())
        controller.publishObservation(fence, observation())
        controller.request(CompanionCommand.Transfer(grant(iced)))
        val obsolete = submitted.last().first.id
        receipt(1, CompanionOperationStatus.Unknown)
        val phoneFence = controller.chooseDestination(phone.key)!!
        controller.publishSelection(phoneFence, grant(phone))
        controller.publishObservation(phoneFence, observation(phone))
        assertFalse(controller.publishCompletedTransfer(obsolete, observation(iced)))
        assertEquals(phone.key, controller.state.value.destination?.key)
    }

}
