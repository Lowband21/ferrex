package com.ferrex.android.core.playback

import org.junit.Assert.*
import org.junit.Test

class PlaybackFeedbackReducerTest {
    @Test fun shortBufferDoesNotFlashAndShownSpinnerHasMinimumDwell() {
        var memory = PlaybackFeedbackMemory(0)
        fun sample(now: Long, buffering: Boolean): PlaybackFeedback {
            val step = PlaybackFeedbackReducer.reduce(memory, PlaybackFeedbackSignals(now, rendered = true, wanted = true, buffering = buffering))
            memory = step.memory; return step.feedback
        }
        assertEquals(PlaybackFeedbackKind.None, sample(0, true).kind)
        assertEquals(PlaybackFeedbackKind.None, sample(399, true).kind)
        assertEquals(PlaybackFeedbackKind.None, sample(400, false).kind)
        sample(1000, true)
        assertTrue(sample(1400, true).spinner)
        assertTrue(sample(1500, false).spinner)
        assertTrue(sample(2199, false).spinner)
        assertFalse(sample(2200, false).spinner)
    }

    @Test fun stallRecoversOnceThenFailsAndPauseOrFullBufferDoesNotLookDisconnected() {
        var memory = PlaybackFeedbackMemory(0)
        fun sample(now: Long, wanted: Boolean = true, loading: Boolean = true): PlaybackFeedbackStep =
            PlaybackFeedbackReducer.reduce(memory, PlaybackFeedbackSignals(now, rendered = true, wanted = wanted,
                buffering = loading, loading = loading, lastByteAtMs = 0)).also { memory = it.memory }
        sample(0)
        assertEquals(PlaybackFeedbackKind.ConnectionProblem, sample(5000).feedback.kind)
        assertFalse(sample(19_999).feedback.retry)
        assertTrue(sample(20_000).feedback.retry)
        assertTrue(sample(30_000).reconnect)
        assertFalse(sample(30_001).reconnect)
        assertNotNull(sample(60_000).fail)
        assertNull(sample(61_000, wanted = false).fail)
        assertEquals(PlaybackFeedbackKind.None, sample(62_000, loading = false).feedback.kind)
    }

    @Test fun fullBufferRefillStartsANewReadBudgetInsteadOfReconnectingFromOldBytes() {
        var memory = PlaybackFeedbackMemory(0)
        fun sample(now: Long, loading: Boolean, lastByte: Long = 0) = PlaybackFeedbackReducer.reduce(memory,
            PlaybackFeedbackSignals(now, rendered = true, wanted = true, loading = loading,
                bufferedAheadMs = 30_000, lastByteAtMs = lastByte)).also { memory = it.memory }
        sample(0, true)
        assertEquals(PlaybackFeedbackKind.None, sample(89_999, false).feedback.kind)
        val refill = sample(90_000, true)
        assertEquals(PlaybackFeedbackKind.None, refill.feedback.kind)
        assertFalse(refill.reconnect)
        assertEquals(PlaybackFeedbackKind.None, sample(94_999, true).feedback.kind)
        assertEquals(PlaybackFeedbackKind.ConnectionProblem, sample(95_000, true).feedback.kind)
        assertFalse(sample(119_999, true).reconnect)
        assertTrue(sample(120_000, true).reconnect)
        assertFalse(sample(120_001, true).reconnect)
        assertNotNull(sample(150_000, true).fail)
    }

    @Test fun pauseAndSeekAfterLongIdleResetReadWaitAndNewBytesAdvanceItsBaseline() {
        var memory = PlaybackFeedbackMemory(0)
        fun step(input: PlaybackFeedbackSignals) = PlaybackFeedbackReducer.reduce(memory, input).also { memory = it.memory }
        step(PlaybackFeedbackSignals(0, rendered = true, wanted = true, loading = true, lastByteAtMs = 0))
        step(PlaybackFeedbackSignals(90_000, rendered = true, wanted = false, lastByteAtMs = 0))
        val seeking = PlaybackFeedbackSignals(150_000, rendered = true, wanted = true, loading = true, buffering = true, lastByteAtMs = 0)
        assertFalse(step(seeking).reconnect)
        assertNotEquals(PlaybackFeedbackKind.ConnectionProblem, step(seeking.copy(nowMs = 150_400)).feedback.kind)
        assertNotEquals(PlaybackFeedbackKind.ConnectionProblem, step(seeking.copy(nowMs = 155_000, lastByteAtMs = 151_000)).feedback.kind)
        assertEquals(PlaybackFeedbackKind.ConnectionProblem, step(seeking.copy(nowMs = 156_000, lastByteAtMs = 151_000)).feedback.kind)
        assertFalse(step(seeking.copy(nowMs = 156_001, lastByteAtMs = 156_001)).reconnect)
    }

    @Test fun preparingDeadlinesAndSustainedBandwidthWarningUseMeasuredFacts() {
        val memory = PlaybackFeedbackMemory(0)
        assertEquals("Still connecting", PlaybackFeedbackReducer.reduce(memory, PlaybackFeedbackSignals(8000)).feedback.text)
        assertTrue(PlaybackFeedbackReducer.reduce(memory, PlaybackFeedbackSignals(20_000)).feedback.retry)
        // Fresh-ticket Retry may retain the previous native first-frame fact until preparation
        // completes. That old frame cannot hide a new ticket wait's deadlines.
        val retryWait = PlaybackFeedbackReducer.reduce(memory, PlaybackFeedbackSignals(20_000, preparing = true, rendered = true))
        assertEquals(PlaybackFeedbackKind.Preparing, retryWait.feedback.kind)
        assertEquals("Still connecting", retryWait.feedback.text)
        assertTrue(retryWait.feedback.retry)
        val input = PlaybackFeedbackSignals(0, rendered = true, wanted = true, loading = true, bitrateBps = 80_000_000, throughputBps = 45_000_000, lastByteAtMs = 0)
        val first = PlaybackFeedbackReducer.reduce(memory, input)
        val slow = PlaybackFeedbackReducer.reduce(first.memory, input.copy(nowMs = 10_000, lastByteAtMs = 10_000))
        assertEquals(PlaybackFeedbackKind.TooSlow, slow.feedback.kind)
        assertTrue(slow.feedback.text.contains("80.0 Mbps"))
        assertTrue(slow.feedback.text.contains("45.0 Mbps"))
    }

    @Test fun typedAuthorizationFailureShowsRecoverablePanelWithoutAPlaybackIntentChange() {
        val failure = PlaybackFailureMapper.fromHttpStatus(401)
        val step = PlaybackFeedbackReducer.reduce(PlaybackFeedbackMemory(0), PlaybackFeedbackSignals(1, failure = failure))
        assertEquals(PlaybackFeedbackKind.SignInExpired, step.feedback.kind)
        assertTrue(step.feedback.panel); assertTrue(step.feedback.retry); assertTrue(step.feedback.signOut)
        assertFalse(step.reconnect)
    }
}
