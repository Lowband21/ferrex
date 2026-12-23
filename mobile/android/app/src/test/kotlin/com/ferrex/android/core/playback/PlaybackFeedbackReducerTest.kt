package com.ferrex.android.core.playback

import org.junit.Assert.*
import org.junit.Test

class PlaybackFeedbackReducerTest {
    private val waiting = PlaybackFeedbackSignals(0, rendered = true, wanted = true, buffering = true, loading = true)

    @Test fun shortStarvationDoesNotFlashAndRecoveryClearsWithoutMinimumDwell() {
        var memory = PlaybackFeedbackMemory(0)
        fun sample(now: Long, buffering: Boolean = true, playing: Boolean = false): PlaybackFeedback {
            val step = PlaybackFeedbackReducer.reduce(memory, waiting.copy(nowMs = now, buffering = buffering, playing = playing))
            memory = step.memory; return step.feedback
        }
        assertEquals(PlaybackFeedbackKind.None, sample(0).kind)
        assertEquals(PlaybackFeedbackKind.None, sample(399).kind)
        assertEquals(PlaybackFeedbackKind.None, sample(400, buffering = false, playing = true).kind)
        sample(1000)
        val spinner = sample(1400)
        assertTrue(spinner.spinner); assertEquals("", spinner.text)
        assertEquals(PlaybackFeedbackKind.None, sample(1401, buffering = false, playing = true).kind)
        sample(2000)
        assertEquals("Buffering", sample(5000).text)
        assertFalse(sample(5001, buffering = false, playing = true).spinner)
    }

    @Test fun readGapsRetriesAndSlowRefillStayHiddenWhileBufferedPlaybackContinues() {
        var memory = PlaybackFeedbackMemory(0)
        for (now in listOf(0L, 5000L, 30_000L, 90_000L)) {
            val step = PlaybackFeedbackReducer.reduce(memory, waiting.copy(nowMs = now,
                playing = true, buffering = false, bufferedAheadMs = 60_000, lastByteAtMs = 0,
                bitrateBps = 80_000_000, throughputBps = 1_000_000, retryCount = 6,
                loadFailure = PlaybackFailureMapper.network("Read timed out")))
            memory = step.memory
            assertEquals(PlaybackFeedbackKind.None, step.feedback.kind)
            assertFalse(step.reconnect); assertNull(step.fail)
        }
        // The starvation budget begins only when buffered playback actually stops.
        val starved = PlaybackFeedbackReducer.reduce(memory, waiting.copy(nowMs = 90_001, lastByteAtMs = 0))
        assertNull(starved.memory.connectionSinceMs)
        assertFalse(starved.reconnect)
    }

    @Test fun intentionallyPausedOrEndedClearsEvenRetainedFailuresAndPreparation() {
        val visible = PlaybackFeedbackReducer.reduce(PlaybackFeedbackMemory(0), waiting).memory
        val stalled = PlaybackFeedbackReducer.reduce(visible, waiting.copy(nowMs = 30_000)).memory
        for (input in listOf(
            waiting.copy(nowMs = 31_000, wanted = false, preparing = true),
            waiting.copy(nowMs = 31_000, ended = true),
            waiting.copy(nowMs = 31_000, playing = true))) {
            val step = PlaybackFeedbackReducer.reduce(stalled,
                input.copy(loadFailure = PlaybackFailureMapper.network("Read timed out")))
            assertEquals(PlaybackFeedbackKind.None, step.feedback.kind)
            assertFalse(step.reconnect); assertNull(step.fail)
            assertNull(step.memory.bufferingSinceMs)
            assertFalse(step.memory.autoRecovered)
        }
    }

    @Test fun genuineSilentStallRecoversOnceThenOffersExplicitRecovery() {
        var memory = PlaybackFeedbackMemory(0)
        fun sample(now: Long, lastByte: Long = 0) = PlaybackFeedbackReducer.reduce(memory,
            waiting.copy(nowMs = now, lastByteAtMs = lastByte)).also { memory = it.memory }
        sample(0)
        val connection = sample(5000)
        assertEquals("Connection problem, retrying", connection.feedback.text)
        assertFalse(connection.feedback.retry); assertFalse(connection.feedback.panel)
        assertTrue(sample(30_000).reconnect)
        assertFalse(sample(30_001).reconnect)
        assertNotNull(sample(60_000).fail)
    }

    @Test fun newBytesAndPauseStartFreshActualStarvationBudgets() {
        var memory = PlaybackFeedbackMemory(0)
        fun step(input: PlaybackFeedbackSignals) = PlaybackFeedbackReducer.reduce(memory, input).also { memory = it.memory }
        step(waiting)
        step(waiting.copy(nowMs = 90_000, wanted = false))
        val seeking = waiting.copy(nowMs = 150_000, lastByteAtMs = 0)
        assertFalse(step(seeking).reconnect)
        assertNotEquals(PlaybackFeedbackKind.ConnectionProblem, step(seeking.copy(nowMs = 150_400)).feedback.kind)
        assertNotEquals(PlaybackFeedbackKind.ConnectionProblem, step(seeking.copy(nowMs = 155_000, lastByteAtMs = 151_000)).feedback.kind)
        assertEquals(PlaybackFeedbackKind.ConnectionProblem, step(seeking.copy(nowMs = 156_000, lastByteAtMs = 151_000)).feedback.kind)
    }

    @Test fun rendererWaitWithoutActiveLoadingDoesNotPretendTheNetworkDisconnected() {
        var memory = PlaybackFeedbackMemory(0)
        for (now in listOf(0L, 5000L, 30_000L, 60_000L)) {
            val step = PlaybackFeedbackReducer.reduce(memory, waiting.copy(nowMs = now,
                loading = false, bufferedAheadMs = 60_000, lastByteAtMs = 0,
                loadFailure = PlaybackFailureMapper.network("Old read failure")))
            memory = step.memory
            assertNotEquals(PlaybackFeedbackKind.ConnectionProblem, step.feedback.kind)
            assertFalse(step.reconnect); assertNull(step.fail)
        }
    }

    @Test fun measuredIntermediateProgressIsShownOnlyDuringBufferBlocking() {
        val memory = PlaybackFeedbackReducer.reduce(PlaybackFeedbackMemory(0), waiting).memory
        for (percent in listOf(null, 0, 100)) {
            val step = PlaybackFeedbackReducer.reduce(memory, waiting.copy(nowMs = 3000, bufferReadinessPercent = percent))
            assertEquals("Buffering", step.feedback.text)
        }
        assertEquals("Buffering · 42%", PlaybackFeedbackReducer.reduce(memory,
            waiting.copy(nowMs = 3000, bufferReadinessPercent = 42)).feedback.text)
        assertEquals(PlaybackFeedbackKind.None, PlaybackFeedbackReducer.reduce(memory,
            waiting.copy(nowMs = 3001, buffering = false, bufferReadinessPercent = 42)).feedback.kind)
    }

    @Test fun pendingPreparationDeadlinesAndTypedAuthorizationFailureRemainAvailable() {
        val memory = PlaybackFeedbackMemory(0)
        val ticket = PlaybackFeedbackSignals(8000, wanted = true, preparing = true)
        assertEquals("Still connecting", PlaybackFeedbackReducer.reduce(memory, ticket).feedback.text)
        assertEquals("Connection problem, retrying", PlaybackFeedbackReducer.reduce(memory, ticket.copy(reconnecting = true)).feedback.text)
        val retryWait = PlaybackFeedbackReducer.reduce(memory, ticket.copy(nowMs = 20_000, rendered = true))
        assertEquals(PlaybackFeedbackKind.Preparing, retryWait.feedback.kind)
        assertTrue(retryWait.feedback.retry)
        val step = PlaybackFeedbackReducer.reduce(memory,
            ticket.copy(failure = PlaybackFailureMapper.fromHttpStatus(401), wanted = false))
        assertEquals(PlaybackFeedbackKind.SignInExpired, step.feedback.kind)
        assertTrue(step.feedback.panel); assertTrue(step.feedback.retry); assertTrue(step.feedback.signOut)
        assertFalse(step.reconnect)
    }
}
