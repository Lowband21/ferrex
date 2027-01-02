package com.ferrex.android.core.remote

import com.ferrex.remote.core.PartyRestart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RestartNoticeTest {
    private val stands = MutableStateFlow(false)
    private val waits = MutableStateFlow(false)
    private val restarts = "The server is restarting…"
    private val waiting = "Waiting for the server…"

    private fun TestScope.notice() = RestartNotice(backgroundScope, stands, waits).also { runCurrent() }
    private fun TestScope.after(ms: Long, notice: RestartNotice): String? {
        advanceTimeBy(ms)
        runCurrent()
        return notice.words.value
    }

    @Test fun aFilmThatGoesOnNeedsNoWordOfARestart() = runTest {
        val notice = notice()
        notice.begun()
        assertNull(after(40_000, notice))
        notice.welcomed()
        notice.party(PartyRestart.KEPT, music = false)
        notice.party(PartyRestart.KEPT, music = true)
        assertNull(after(1_000, notice))
    }

    @Test fun aFilmThatStallsSaysWhatItWaitsFor() = runTest {
        val notice = notice()
        notice.begun()
        stands.value = true
        assertNull("It may go on at once", after(900, notice))
        assertEquals(restarts, after(200, notice))
        stands.value = false
        assertNull(after(0, notice))
        // A second stall is another one.
        stands.value = true
        assertNull(after(900, notice))
        assertEquals(restarts, after(200, notice))
        notice.welcomed()
        assertNull("What still loads now does so for another reason", after(0, notice))
    }

    @Test fun aTitleThatCannotBeginYetSaysSoWithoutAnAnnouncement() = runTest {
        val notice = notice()
        waits.value = true
        assertNull(after(900, notice))
        assertEquals(waiting, after(200, notice))
        notice.begun()
        assertEquals("Now it is known why", restarts, after(0, notice))
        notice.welcomed()
        assertEquals(waiting, after(0, notice))
        waits.value = false
        assertNull(after(0, notice))
    }

    @Test fun aFilmThatLoadsWhileTheServerIsThereIsNoConcernOfThis() = runTest {
        val notice = notice()
        stands.value = true
        assertNull(after(60_000, notice))
        // A server that said it restarts and never came back is another matter by then, too.
        stands.value = false
        notice.begun()
        after(121_000, notice)
        stands.value = true
        assertNull(after(5_000, notice))
    }

    @Test fun thePartyThatEndedIsToldForAMomentAndThenWhatPlaybackWaitsFor() = runTest {
        val notice = notice()
        waits.value = true
        notice.party(PartyRestart.LOST, music = false)
        assertEquals("The server restarted, and that ended the watch party. This screen goes on by itself.", after(5_000, notice))
        assertEquals(waiting, after(4_000, notice))
        notice.party(PartyRestart.LOST, music = true)
        assertEquals("The server restarted, and that ended group listening.", after(0, notice))
        waits.value = false
        notice.clear()
        assertNull(after(0, notice))
    }
}
