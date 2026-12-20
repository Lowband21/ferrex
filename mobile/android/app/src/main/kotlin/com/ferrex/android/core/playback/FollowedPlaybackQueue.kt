package com.ferrex.android.core.playback

import com.ferrex.android.core.channels.*
import com.ferrex.remote.core.ChannelKind
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Session
import com.ferrex.android.core.companion.CompanionDisplay
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource

/** Pushed session facts provide ordinary order; channel order stays with its retained controller. */
internal fun followedPlaybackQueue(session: Session, positionUs: Long?, display: (Item) -> CompanionDisplay?,
    channel: Pair<ChannelDocument?, ChannelSessionDocument>? = null): PlaybackQueueSnapshot {
    session.channel?.let { descriptor ->
        val (definition, document) = channel ?: return unknownFollowedChannelQueue(session)
        if (document.channelId != descriptor.channelId || (definition != null && definition.id != descriptor.channelId)) {
            return unknownFollowedChannelQueue(session)
        }
        // A push and a runtime read can cross during a switch. Only the owner's
        // cursor can disambiguate repeated titles within the matching channel.
        val current = when (document) {
            is ChannelSessionDocument.Finite -> document.session.lineup.entries.getOrNull(document.session.cursor)
                ?.takeIf { descriptor.kind == ChannelKind.FINITE && it.media_id.id == session.item.id }?.occurrence_id
            is ChannelSessionDocument.Personal -> document.session.current_turn?.items?.getOrNull(document.session.item_index)
                ?.takeIf { descriptor.kind == ChannelKind.PERSONAL && it.media_id.id == session.item.id }?.occurrence_id
        } ?: return unknownFollowedChannelQueue(session)
        return channelPlaybackQueue(definition, document, current, canSkip = true, followed = true)
    }
    val items = listOf(session.item) + session.queue
    val rows = items.mapIndexed { index, item ->
        val metadata = display(item)
        QueueItem("remote:${session.id}:$index:${item.id}", item.id,
            metadata?.title ?: "Title unavailable", metadata?.subtitle.orEmpty(), null,
            if (index == 0) session.durationUs?.let { it / 1000uL } else null,
            if (index == 0) (positionUs ?: 0).coerceAtLeast(0).toULong() / 1000uL else 0uL,
            false, false, true)
    }
    return PlaybackQueueSnapshot(QueueFacts(if (session.queue.isEmpty()) QueueSource.ONE_OFF else QueueSource.SERIES,
        display(session.item)?.title ?: "Now Playing", rows.first().key,
        rows.size.toUInt(), null, rows.getOrNull(1), false, upNext = null, channelNextTurn = false), rows)
}

/** A pushed media ID cannot identify an occurrence in an unread channel lineup. */
internal fun unknownFollowedChannelQueue(session: Session): PlaybackQueueSnapshot = PlaybackQueueSnapshot(
    QueueFacts(QueueSource.CHANNEL, session.channel?.title ?: "Channel", null, 0u, null, null, false, upNext = null, channelNextTurn = false), emptyList())

/** Actual controller opener/refresh path: retained runtime only, never a board or ticket. */
internal suspend fun refreshFollowedPlaybackQueue(controller: ChannelController, session: Session,
    display: (Item) -> CompanionDisplay?): PlaybackQueueSnapshot {
    val descriptor = session.channel ?: return followedPlaybackQueue(session, null, display)
    if (controller.refreshRuntime(descriptor.channelId) is ChannelResult.Failure) return unknownFollowedChannelQueue(session)
    val document = controller.retainedSession(descriptor.channelId) ?: return unknownFollowedChannelQueue(session)
    return followedPlaybackQueue(session, null, display, controller.retainedDefinition(descriptor.channelId) to document)
}

/** Initial presentation page for a hydrated current occurrence; manual paging stays with the view. */
internal fun followedQueueWindowOffset(snapshot: PlaybackQueueSnapshot): Int =
    com.ferrex.presentation.ffi.queueWindowOffset(snapshot.items.indexOfFirst {it.key==snapshot.facts.currentKey}.coerceAtLeast(0).toUInt()).toInt()
