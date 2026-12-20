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
        assertEquals(replay.occurrence_id, queue.items[1].key)
        assertTrue(queue.items.any { it.key.startsWith("forecast:") }) // A different future is visible.
        assertEquals(replay.occurrence_id, queue.facts.next!!.key)
        assertEquals(replay.title, queue.facts.next!!.title)
        assertEquals(replay.occurrence_id, queue.facts.upNext!!.key)
        assertFalse(queue.facts.channelNextTurn)
        assertTrue(queue.routes.isEmpty())
        val afterTitleChange = channelPlaybackQueue(null, ChannelSessionDocument.Personal(retained.copy(next_item = replay.copy(title = "Updated metadata"))), current.occurrence_id, true)
        assertEquals(queue.facts.next!!.key, afterTitleChange.facts.next!!.key)
    }

    @Test fun withdrawnItemDoesNotHydrateAndStalePreviewNeverBecomesUpNext() {
        val original = personalSession()
        val current = original.current_turn!!.items.single()
        val revoked = current.copy(occurrence_id = CH_SOURCE, viewing_id = CH_SOURCE,
            title = "Hidden", notice = ChannelItemNotice("unavailable", "Access changed"))
        val session = original.copy(current_turn = original.current_turn!!.copy(items = listOf(current, revoked)),
            previous_item = revoked, next_item = revoked, future = original.future.copy(stale = true))
        var lookups = 0
        val queue = channelPlaybackQueue(null, ChannelSessionDocument.Personal(session), current.occurrence_id, true) {
            lookups++; null
        }
        assertEquals(1, lookups)
        assertNull(queue.facts.previous)
        assertEquals(2, queue.items.size)
        val hidden = queue.items.last()
        assertEquals("Unavailable programme", hidden.title)
        assertNull(hidden.mediaId)
        assertNull(hidden.poster)
        assertNull(hidden.durationMs)
        assertTrue(hidden.subtitle.isEmpty() && hidden.needsAttention && !hidden.available)
        assertEquals(hidden, queue.facts.upNext)
        // A neighbor can still carry old metadata after its copy in the turn was withdrawn.
        val conflicting = session.copy(current_turn = original.current_turn!!.copy(items = listOf(revoked, current)),
            item_index = 1, previous_item = revoked.copy(notice = null), next_item = null)
        val reverse = channelPlaybackQueue(null, ChannelSessionDocument.Personal(conflicting), current.occurrence_id, true) {
            lookups++; null
        }
        assertEquals(2, lookups)
        assertNull(reverse.facts.previous)
        assertNull(reverse.items.first().mediaId)
        val last = channelPlaybackQueue(null, ChannelSessionDocument.Personal(
            session.copy(item_index = 1, next_item = null)), revoked.occurrence_id, true)
        assertNull(last.facts.upNext)
    }

    @Test fun turnSkipIsSeparateFromTheReplayAndSingleTitleControls() {
        val original = personalSession()
        val ticket = original.ticket!!
        val current = original.current_turn!!.items.single()
        val second = current.copy(occurrence_id = CH_OPERATION, viewing_id = CH_OPERATION)
        val context = ChannelPlaybackContext.Personal(channelBinding(), 2, 3, ticket)
        fun action(session: PersonalChannelSession, modern: Boolean = true) =
            channelLineupAction(context, ChannelSessionDocument.Personal(session), 8, modern)
        val multi = original.copy(current_turn = original.current_turn!!.copy(items = listOf(current, second)), next_item = second)
        assertEquals(ChannelLineupAction.Kind.NextTurn, action(multi)?.kind)
        // Deferring one title is different from moving past it. Even on the last
        // visible title an ordinary turn can be put aside. A replay cannot.
        assertEquals(ChannelLineupAction.Kind.NextTurn, action(original)?.kind)
        assertNull(action(original.copy(item_replay = true)))
        assertNull(action(original.copy(next_item = second)))
        val denied = current.copy(notice = ChannelItemNotice("unavailable", "Access changed"))
        assertNull(action(multi.copy(previous_item = denied)))
        assertNull(action(multi.copy(status = PersonalSessionStatus.Paused)))
        assertNull(action(multi.copy(item_index = 1)))
        assertNull(action(multi.copy(ticket = ticket.copy(ticket = ticket.ticket.copy(directive_id = CH_SOURCE)))))
        assertEquals(ChannelLineupAction.Kind.NextTurn, action(original, false)?.kind)
    }

    @Test fun finiteNeighborsStayInTheLineupAndUnavailableOwnershipDisablesPrevious() {
        val ticket = finiteTicket()
        val entries = listOf(CH_SOURCE, CH_OCCURRENCE, CH_OPERATION).mapIndexed { index, occurrence ->
            FiniteEntry(occurrence, CollectionMediaId("episode", CH_MEDIA), "Item $index", 100000, 0, ticket.media_id, locked = index == 2)
        }
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", entries), 1,
            true, 12000, 100000, FiniteSessionStatus.Playing, ticket)
        val queue = channelPlaybackQueue(null, ChannelSessionDocument.Finite(session), CH_OCCURRENCE, true)
        assertEquals(CH_SOURCE, queue.facts.previous!!.key)
        assertEquals(CH_OPERATION, queue.facts.next!!.key)
        assertEquals("Required", queue.items.last().subtitle)
        assertEquals(listOf(CH_SOURCE, CH_OCCURRENCE, CH_OPERATION), queue.items.map { it.key })
        assertNull(channelPlaybackQueue(null, ChannelSessionDocument.Finite(session), CH_OCCURRENCE, false).facts.previous)
        val context = ChannelPlaybackContext.Finite(channelBinding(), 1, 2, ticket)
        fun action(active: FiniteChannelSession, modern: Boolean = true) =
            channelLineupAction(context, ChannelSessionDocument.Finite(active), 2, modern)
        assertNull(action(session))
        assertEquals(ChannelLineupAction.Kind.NextTitle, action(session, false)?.kind)
        val last = session.copy(lineup = session.lineup.copy(entries = entries.take(2)))
        assertEquals(ChannelLineupAction.Kind.SkipLast, action(last)?.kind)
        assertNull(action(last.copy(status = FiniteSessionStatus.Exhausted)))
    }
}
