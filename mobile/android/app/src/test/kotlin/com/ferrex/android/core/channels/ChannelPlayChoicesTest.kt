package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.ChannelProgress
import org.junit.Assert.*
import org.junit.Test

class ChannelPlayChoicesTest {
    @Test fun sharedGuideAndBoardNeverUseThePreservedIndividualOrder() {
        val binding = channelBinding()
        val saved = ChannelSessionDocument.Personal(personalSession(binding))
        val access = ChannelAccess("shared", false, ChannelProgress.Shared, ChannelBookmark("Group title", 32_000))
        val definition = ChannelDocument.Personal(personalDefinition().copy(access = access))
        val state = ChannelFeatureState(
            binding = binding, scene = ChannelScene(1, ChannelSurface.TurnBoard, CH_CHANNEL),
            status = ChannelFeatureStatus.Ready, selected = definition, session = saved,
        )
        val row = definition.guideItem(null, CH_DEVICE, saved) { _, _ -> error("unexpected individual lookup") }
        assertEquals("Group title", row.place?.title)
        assertEquals(32_000L, row.place?.positionMs)
        val board = state.board { _, _, _ -> error("unexpected individual lookup") }!!
        assertNull(board.current)
        assertTrue(board.future.isEmpty())
        assertEquals(access.shared_bookmark, board.access?.shared_bookmark)
        assertEquals(saved, state.session)
        val admitted = state.copy(
            recoveryRestored = true, capabilities = channelCapabilities(), definitions = listOf(definition),
            mode = ChannelMode(3, CH_CHANNEL, CH_SOURCE, 3),
        )
        val model = channelFeatureReadModel(admitted, null, emptyList(), ChannelRuntimeReadState(true),
            { _, _, _ -> null }, 100).board!!
        assertEquals(ChannelLocalPlayAction.Together, model.localPlay.action)
        assertFalse(model.playChoices.elsewhere)
        assertFalse(model.canNextTurn)
    }

    @Test fun sharedProgressDoesNotOfferTheLocalLease() {
        for (elsewhere in listOf(false, true)) {
            val choice = ChannelPlayChoices(ChannelProgress.Shared, elsewhere)
            assertEquals("Play together", choice.primary)
            assertFalse(choice.individual)
            assertFalse(choice.confirmPrimary)
            assertFalse(choice.canStartLocally(alone = false))
            assertFalse(choice.canStartLocally(alone = true))
        }
    }

    @Test fun joiningIsDistinctFromMovingAnIndividualSession() {
        val here = ChannelPlayChoices(ChannelProgress.Individual, false)
        assertNull(here.primary)
        assertEquals("Play on my own", here.separate)
        val elsewhere = ChannelPlayChoices(ChannelProgress.Individual, true)
        assertEquals("Join playback", elsewhere.primary)
        assertFalse(elsewhere.confirmPrimary)
        assertEquals("Move playback here", elsewhere.separate)
        assertTrue(elsewhere.individual)
        assertFalse(elsewhere.canStartLocally(alone = false))
        assertTrue(elsewhere.canStartLocally(alone = true))
        assertTrue(here.canStartLocally(alone = false))
    }

    @Test fun olderServersKeepTheOriginalConfirmation() {
        val old = ChannelPlayChoices(null, true)
        assertNull(old.primary)
        assertNull(old.explanation)
        assertTrue(old.confirmPrimary)
        assertFalse(old.individual)
    }
}
