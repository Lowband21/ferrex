package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId

/** Presentation demand belongs to one exact board visit, never a playable identity. */
internal data class ChannelProgrammeViewport(val fence: ChannelFeatureFence, val visibleKeys: Set<String>)

/** Current/Next stay warm; only composed upcoming rows extend the bounded metadata budget. */
internal fun channelBoardProgrammeMedia(state: ChannelFeatureState, viewport: ChannelProgrammeViewport?): List<CollectionMediaId> {
    val board = state.board { _, _, _ -> null } ?: return emptyList()
    val visible = viewport?.takeIf { it.fence == ChannelFeatureFence(state.binding ?: return emptyList(), state.scene) }?.visibleKeys.orEmpty()
    val current = board.current
    val firstFuture = board.future.firstOrNull()
    val admitted = buildList<ChannelItemPresentation> {
        current?.items?.firstOrNull()?.let { add(it) }
        firstFuture?.items?.firstOrNull()?.let { add(it) }
        if ("current" in visible) {
            current?.items.orEmpty().forEach { add(it) }
            // The expanded layout places Next alongside Current in the same lazy row.
            firstFuture?.items.orEmpty().forEach { add(it) }
        }
        current?.items.orEmpty().filter { "current:${it.key}" in visible }.forEach { add(it) }
        board.future.filter { "future:${it.key}" in visible }.forEach { turn -> turn.items.forEach { add(it) } }
    }
    return admitted.asSequence().filterNot { it.unavailable }.map { it.mediaId }.distinct().take(24).toList()
}
