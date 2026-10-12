package com.ferrex.android.ui.components

import com.ferrex.android.core.home.ContinueDetailsAvailability
import com.ferrex.android.core.home.HomeContinueCaption
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MobileContinueCaptionTest {
    @Test fun availableCardsKeepTheirExistingCaptionPath() {
        assertNull(unavailableContinueCaptionBlocks(
            HomeContinueCaption(ContinueDetailsAvailability.Available, "Actual subtitle"), "Resume · 23:18", "27% watched"))
    }

    @Test fun unavailableDetailsKeepsActualResumeFirstAndActualSubtitleSeparate() {
        assertEquals(listOf("Resume · 23:18", "Details unavailable", "Episode 2 · The return"),
            unavailableContinueCaptionBlocks(HomeContinueCaption(ContinueDetailsAvailability.Unavailable, "Episode 2 · The return"),
                "Resume · 23:18", "27% watched"))
    }

    @Test fun absentResumeUsesOnlySuppliedProgressAndNeverInventsATime() {
        val caption = HomeContinueCaption(ContinueDetailsAvailability.Unavailable)
        assertEquals(listOf("27% watched", "Details unavailable"), unavailableContinueCaptionBlocks(caption, null, "27% watched"))
        assertEquals(listOf("Details unavailable"), unavailableContinueCaptionBlocks(caption, "  ", ""))
        assertEquals(listOf("Details unavailable"), unavailableContinueCaptionBlocks(caption, null, null))
    }

    @Test fun longAndLocalizedSuppliedValuesAreNeitherCappedNorParsedAsEnglishStatusCopy() {
        val resume = "Reprendre · 123456:23:18 — " + "position fournie ".repeat(12)
        val subtitle = "Details unavailable is the actual episode title · " + "édition restaurée ".repeat(12)
        assertEquals(listOf(resume, "Details unavailable", subtitle), unavailableContinueCaptionBlocks(
            HomeContinueCaption(ContinueDetailsAvailability.Unavailable, subtitle), resume, "27% watched"))
    }
}
