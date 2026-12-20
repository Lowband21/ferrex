package com.ferrex.android.core.channels

import org.junit.Assert.*
import org.junit.Test

class ChannelUnavailableItemTest {
    @Test fun aNoticeRejectsAPreviousDetailActionAndCannotLeakThroughSearchOrTheLibraryCache() {
        val binding = channelBinding()
        val saved = personalSession(binding)
        val definition = ChannelDocument.Personal(personalDefinition())
        val state = ChannelFeatureState(
            binding = binding, scene = ChannelScene(1, ChannelSurface.TurnBoard, CH_CHANNEL),
            status = ChannelFeatureStatus.Ready, selected = definition, session = ChannelSessionDocument.Personal(saved),
        )
        val identity = ChannelMediaIdentity("From cache", 2, 4, "poster")
        val displayed = state.board { _, _, _ -> identity }!!.current!!.items.single()
        val turn = saved.current_turn!!
        val blocked = turn.items.single().copy(notice = ChannelItemNotice("unavailable", "No longer available"))
        val replacement = ChannelSessionDocument.Personal(saved.copy(current_turn = turn.copy(items = listOf(blocked)),
            ticket = null, future = saved.future.copy(turns = emptyList()), status = PersonalSessionStatus.NeedsAttention))
        val board = state.copy(session = replacement).board { _, _, _ -> error("No metadata lookup for withdrawn items") }!!
        val placeholder = board.current!!.items.single()
        assertEquals(displayed.key, placeholder.key)
        assertTrue(placeholder.unavailable)
        assertNull(placeholder.seriesTitle)
        assertNull(placeholder.episodeLabel)
        assertNull(placeholder.posterId)
        assertEquals(0L, placeholder.positionMs)
        assertFalse(board.containsProgramme(displayed))
        assertFalse(board.containsProgramme(placeholder))
        assertFalse(displayed.canOpen(placeholder))
        val guide = definition.guideItem(null, CH_DEVICE, replacement)
        assertNull(guide.place?.title)
        assertTrue(guide.place?.needsAttention == true)
    }
}
