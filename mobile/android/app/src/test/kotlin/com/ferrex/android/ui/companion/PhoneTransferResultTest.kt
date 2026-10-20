package com.ferrex.android.ui.companion

import com.ferrex.android.core.companion.*
import org.junit.Assert.*
import org.junit.Test

class PhoneTransferResultTest {
    private val authority = CompanionAuthority("https://server.test", "account", "login")
    private val source = CompanionSelection(authority,
        CompanionTarget(ReceiverKey("phone", "source"), "This phone", CompanionPlatform.AndroidPhone, 1000),
        "source-grant", 1, 1000, setOf(CompanionCapability.Transfer))
    private val destination = CompanionSelection(authority,
        CompanionTarget(ReceiverKey("tv", "destination"), "Living room", CompanionPlatform.AndroidTv, 1000),
        "destination-grant", 1, 1000, setOf(CompanionCapability.Transfer))
    private val observation = CompanionObservation(source.target.key, 1, "session", 1, 1, "movie", "Original title",
        status = CompanionPlaybackStatus.Paused, positionMillis = 500, durationMillis = 90_000,
        observedAtMillis = 100, freshUntilMillis = 1000, capabilities = setOf(CompanionCapability.Transfer))
    private val operation = CompanionOperation("transfer", authority, 4, source, "session", 1, 1, 1,
        CompanionCommand.Transfer(destination, source, observation), observation, 2, source.target.key)
    private val completion = CompanionTransferCompletion(operation.id, 5, source.target.key, destination.target.key)
    private val pending = CompanionPendingOperation(operation, CompanionOperationStatus.Observed, 5, completion)
    private val state = CompanionState(authority = authority, generation = 4, operation = pending)

    @Test fun genericObservedUnknownAndUncorrelatedOrRetiredFactsCannotShowSuccess() {
        val draft = PhoneTransferDraft()
        assertNull(PhoneTransferResult.from(state.copy(operation = pending.copy(transferCompletion = null)), draft))
        CompanionOperationStatus.entries.filter { it != CompanionOperationStatus.Observed }.forEach { status ->
            assertNull(status.name, PhoneTransferResult.from(state.copy(operation = pending.copy(status = status)), draft))
        }
        listOf(completion.copy(operationId = "different"), completion.copy(serverSequence = 4),
            completion.copy(source = destination.target.key), completion.copy(destination = source.target.key)).forEach { wrong ->
            assertNull(PhoneTransferResult.from(state.copy(operation = pending.copy(transferCompletion = wrong)), draft))
        }
        assertNull(PhoneTransferResult.from(state.copy(authority = authority.copy(loginGeneration = "replacement")), draft))
        assertNull(PhoneTransferResult.from(state.copy(generation = 5), draft))
    }

    @Test fun completedResultUsesCapturedLabelsAfterPlaybackEndsAndOnlyExplicitNewDraftHidesIt() {
        val ended = state.copy(targets = listOf(destination.target.copy(label = "Renamed device")),
            observation = observation.copy(receiver = destination.target.key, title = "Later title", status = CompanionPlaybackStatus.Ended),
            observationFresh = false)
        val result = PhoneTransferResult.from(ended, PhoneTransferDraft())!!
        assertEquals("This phone", result.source)
        assertEquals("Living room", result.destination)
        assertEquals("Original title", result.title)
        assertNull(PhoneTransferResult.from(ended, PhoneTransferDraft(afterOperationId = result.operationId)))
        assertEquals(result, PhoneTransferResult.from(ended, PhoneTransferDraft(afterOperationId = "older-transfer")))
    }
}
