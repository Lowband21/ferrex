package com.ferrex.android.core.playback

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.presentation.core.QueueSource
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import org.junit.Assert.*
import org.junit.Test

/** Neighbor authority comes from the server session, never from UI ordering or forecast guesses. */
class ChannelPlaybackQueueTest {
    @Test fun personalPreviousUsesTheServerNeighborEvenWhenItBelongsToAnEarlierTurn() {
        val original = personalSession()
        val current = original.current_turn!!.items.single()
        val visibleEarlier = current.copy(occurrence_id = CH_SOURCE, viewing_id = CH_SOURCE, title = "Earlier in current turn")
        val turn = original.current_turn!!.copy(items = listOf(visibleEarlier, current))
        val session = original.copy(current_turn = turn, item_index = 1)
        val withoutServerPrevious = channelPlaybackQueue(ChannelDocument.Personal(personalDefinition()), ChannelSessionDocument.Personal(session), current.occurrence_id, true)
        assertNull(withoutServerPrevious.facts.previous) // A visible older row is not a server navigation permit.
        val previous = current.copy(occurrence_id = CH_OPERATION, viewing_id = CH_OPERATION, title = "Previous committed turn")
        val issued = session.copy(previous_item = previous)
        val wire = channelJson.encodeToString(issued)
        val retained = channelJson.decodeFromString<PersonalChannelSession>(wire)
        val queue = channelPlaybackQueue(ChannelDocument.Personal(personalDefinition()), ChannelSessionDocument.Personal(retained), current.occurrence_id, true)
        assertEquals(QueueSource.CHANNEL, queue.facts.source)
        assertEquals(previous.occurrence_id, queue.facts.previous!!.key)
        assertEquals(previous.title, queue.facts.previous!!.title)
        assertTrue(queue.routes.isEmpty())
        assertNull(channelPlaybackQueue(null, ChannelSessionDocument.Personal(retained), current.occurrence_id, false).facts.previous)
    }

    @Test fun personalForwardAfterBackUsesRetainedReplayNeighborBeforeUnplayedFutureForecast() {
        val original = personalSession()
        val current = original.current_turn!!.items.single()
        val replay = current.copy(occurrence_id = CH_OPERATION, viewing_id = CH_OPERATION, title = "Already visited next item")
        val session = original.copy(next_item = replay)
        val retained = channelJson.decodeFromString<PersonalChannelSession>(channelJson.encodeToString(session))
        val queue = channelPlaybackQueue(ChannelDocument.Personal(personalDefinition()), ChannelSessionDocument.Personal(retained), current.occurrence_id, true)
        assertTrue(queue.items.any { it.key.startsWith("forecast:") }) // A different future is visible.
        assertEquals(replay.occurrence_id, queue.facts.next!!.key)
        assertEquals(replay.title, queue.facts.next!!.title)
        assertEquals(replay.occurrence_id, queue.facts.upNext!!.key)
        assertFalse(queue.facts.channelNextTurn)
        assertTrue(queue.routes.isEmpty())
        val afterTitleChange = channelPlaybackQueue(null, ChannelSessionDocument.Personal(retained.copy(next_item = replay.copy(title = "Updated metadata"))), current.occurrence_id, true)
        assertEquals(queue.facts.next!!.key, afterTitleChange.facts.next!!.key)
    }

    @Test fun finiteNeighborsStayInTheLineupAndUnavailableOwnershipDisablesPrevious() {
        val ticket = finiteTicket()
        val entries = listOf(CH_SOURCE, CH_OCCURRENCE, CH_OPERATION).mapIndexed { index, occurrence ->
            FiniteEntry(occurrence, CollectionMediaId("episode", CH_MEDIA), "Item $index", 100000, 0, ticket.media_id)
        }
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", entries), 1,
            true, 12000, 100000, FiniteSessionStatus.Playing, ticket)
        val queue = channelPlaybackQueue(null, ChannelSessionDocument.Finite(session), CH_OCCURRENCE, true)
        assertEquals(CH_SOURCE, queue.facts.previous!!.key)
        assertEquals(CH_OPERATION, queue.facts.next!!.key)
        assertEquals(listOf(CH_SOURCE, CH_OCCURRENCE, CH_OPERATION), queue.items.map { it.key })
        assertNull(channelPlaybackQueue(null, ChannelSessionDocument.Finite(session), CH_OCCURRENCE, false).facts.previous)
    }
}
