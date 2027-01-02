package com.ferrex.android.ui.companion

import com.ferrex.remote.core.PartySnapshot
import com.ferrex.remote.core.PartyView
import com.ferrex.remote.core.PlaybackTimeline
import java.util.UUID
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PartyHoldTest {
    private val room = PartySnapshot(UUID.randomUUID().toString(), null, null, null, emptyList(), false, false,
        PlaybackTimeline(UUID.randomUUID().toString(), 0u, 0u, 0), 1u, 1u)
    private val party = PartyView(available = true, continuous = false, browsing = false, searching = false,
        choosing = false, page = null, joining = false, reconnecting = false, current = room, rooms = emptyList(),
        problem = null)

    @Test fun aFilmThatGoesOnNeedsNoWordWhileThePartyLooksForItsServer() {
        val away = party.copy(reconnecting = true)
        assertNull(away.hold(plays = true))
        assertEquals("Reconnecting to watch party…", away.hold(plays = false))
        assertNull(away.copy(current = null).hold(plays = false))
        assertNull(party.hold(plays = false))
    }

    @Test fun theOthersAreNamedWhileTheyBuffer() {
        val waiting = party.copy(current = room.copy(waiting = true))
        for (plays in listOf(true, false)) assertEquals("Watch party · Waiting for buffering…", waiting.hold(plays))
    }
}
