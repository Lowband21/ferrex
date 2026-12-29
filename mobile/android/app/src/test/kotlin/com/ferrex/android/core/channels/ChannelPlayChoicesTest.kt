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
            assertFalse(choice.canSeparate)
            assertNull(choice.admission(idle = true))
            assertNull(choice.admission(idle = false, choice = ChannelPlayChoice.Solo))
        }
    }

    @Test fun savedSelectionOnlyOffersPlayUntilAConflictIsConfirmed() {
        val here = ChannelPlayChoices(ChannelProgress.Individual, false)
        assertNull(here.primary)
        assertEquals("Play on my own", here.separate)
        assertTrue(here.canSeparate)
        assertEquals(ChannelAdmission.Local, here.admission(idle = false))
        for (progress in listOf(ChannelProgress.Individual, null)) {
            val elsewhere = ChannelPlayChoices(progress, true)
            assertEquals("Play channel", elsewhere.primary)
            assertTrue(elsewhere.individual)
            assertEquals(progress != null, elsewhere.canSeparate)
            assertTrue(elsewhere.allows(ChannelPlayChoice.Play))
            assertEquals(progress != null, elsewhere.allows(ChannelPlayChoice.Solo))
            assertEquals("Play on my own", elsewhere.separate)
            assertNull(elsewhere.admission(idle = false))
            assertNull(elsewhere.admission(idle = false, choice = ChannelPlayChoice.Solo))
            assertEquals(ChannelAdmission.AcquireIdle, elsewhere.admission(idle = true))

            val offer = ChannelMoveOffer(ChannelScene(1, ChannelSurface.TurnBoard, CH_CHANNEL),
                ChannelMode(3, CH_CHANNEL, CH_SOURCE, 3), "Film night on Living room")
            val busy = ChannelPlayChoices(progress, true, offer)
            assertTrue(busy.canSeparate)
            val confirmed = ChannelPlayChoice.Move(offer)
            assertFalse(elsewhere.allows(confirmed))
            assertFalse(busy.allows(ChannelPlayChoice.Solo))
            assertNull(busy.admission(false, ChannelPlayChoice.Solo))
            assertNull(busy.admission(true, ChannelPlayChoice.Solo))
            assertNull(busy.admission(false, ChannelPlayChoice.Move(offer.copy(mode = offer.mode.copy(revision = 4)))))
            assertEquals("Move playback here", busy.separate)
            assertTrue(busy.confirmation.contains(offer.source))
            assertNull(busy.admission(idle = false))
            assertEquals(ChannelAdmission.ConfirmedMove, busy.admission(idle = false, choice = confirmed))
            assertEquals(ChannelAdmission.AcquireIdle, busy.admission(idle = true, choice = confirmed))
        }
    }
}
