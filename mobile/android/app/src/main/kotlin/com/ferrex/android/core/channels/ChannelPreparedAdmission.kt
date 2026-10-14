package com.ferrex.android.core.channels

/** Exact first Services Prepared data. This is descriptive data, not a fresh execution capability. */
internal data class ChannelPreparedPlayback(val context: ChannelPlaybackContext, val initialViewingRevision: Long, val resumePositionMs: Long) {
    fun validate() {
        context.binding.validate(); require(context.modeRevision >= 0 && context.sessionRevision >= 0)
        require(initialViewingRevision > 0 && resumePositionMs >= 0)
        when (val c = context) { is ChannelPlaybackContext.Finite -> c.ticket.validate(); is ChannelPlaybackContext.Personal -> c.ticket.validate() }
    }
    val channelId: String get() = when (val c = context) { is ChannelPlaybackContext.Finite -> c.ticket.channel_id; is ChannelPlaybackContext.Personal -> c.ticket.ticket.channel_id }
}

internal fun validPreparedFacts(issued: ChannelPreparedPlayback, facts: ChannelModeResponse, session: ChannelSessionDocument): Boolean = runCatching {
    issued.validate(); val context = issued.context; val mode = facts.mode
    require(validMode(mode) && validSession(session))
    require(mode.revision == context.modeRevision && mode.active_channel_id == issued.channelId && mode.device_id == context.binding.deviceId)
    require(session.channelId == issued.channelId && session.revision == context.sessionRevision)
    when (context) {
        is ChannelPlaybackContext.Finite -> {
            val actual = (session as ChannelSessionDocument.Finite).session; val ticket = context.ticket
            val item = requireNotNull(actual.lineup.entries.getOrNull(actual.cursor))
            require(actual.ticket == ticket && actual.id == ticket.session_id && mode.generation == ticket.server_generation &&
                item.occurrence_id == ticket.occurrence_id && item.media_id == ticket.media_id)
        }
        is ChannelPlaybackContext.Personal -> {
            val actual = (session as ChannelSessionDocument.Personal).session; val ticket = context.ticket.ticket; val viewing = context.ticket.viewing_binding
            val turn = requireNotNull(actual.current_turn); val item = requireNotNull(turn.items.getOrNull(actual.item_index))
            require(actual.ticket == context.ticket && actual.id == ticket.session_id && mode.generation == ticket.server_generation &&
                turn.turn_id == viewing.turn_id && turn.source_id == viewing.source_id && turn.progress_policy == viewing.progress_policy &&
                item.occurrence_id == ticket.occurrence_id && item.media_id == ticket.media_id && item.viewing_id == viewing.viewing_id &&
                item.canonical_media_key == viewing.canonical_media_key && item.progress_policy == viewing.progress_policy &&
                item.cursor_id == viewing.cursor_id && item.cursor_cycle == viewing.cursor_cycle)
        }
    }
}.isSuccess
