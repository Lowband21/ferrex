package com.ferrex.android.qa

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.home.ContinueDetailsAvailability
import org.junit.Assert.*
import org.junit.Test

class PhoneContinueCaptionQaFixturesTest {
    private val cards = listOf("fantastic-mr-fox", "arrival", "spirited-away", "lighthouse", "annihilation", "grand-budapest-hotel")
        .associateWith { slug -> LibraryMediaCard("movie:fixture:$slug", slug, "Actual metadata", "Fixture",
            MediaRouteArgs(BrowseMediaType.Movie, slug, "fixture", BrowseSourceSurface.HomeContinueWatching), null, null, null) }

    @Test fun unavailableCaptionNeverConflatesDetailsAndPlayCapabilitiesOrDowngradesOldStressInput() {
        val independent = authoredPhoneHomeState(cards, AuthoredHomeActionMode.NoDetailsRoute).rows.first().items.first()
        assertNull(independent.openRoute)
        assertNotNull(independent.playRoute)
        assertEquals(ContinueDetailsAvailability.Unavailable, independent.continueCaption.detailsAvailability)
        assertEquals("Details unavailable in authored fixture", independent.card.subtitle)
        assertEquals("Resume · 23:18", independent.resumeLabel)

        val disabled = authoredPhoneHomeState(cards, AuthoredHomeActionMode.NoDetailsOrPlayRoute).rows.first().items.first()
        assertNull(disabled.openRoute)
        assertNull(disabled.playRoute)
        assertEquals(independent.card.stableKey, disabled.card.stableKey)
        assertEquals(independent.continueCaption, disabled.continueCaption)
    }

    @Test fun captionCasesRetainTheSameOccurrenceArtworkProgressAndIndependentPlayRoute() {
        val baseline = authoredPhoneHomeState(cards, AuthoredHomeActionMode.NoDetailsRoute).rows.first().items.first()
        fun item(captionCase: AuthoredContinueCaptionCase) = authoredPhoneHomeState(cards,
            AuthoredHomeActionMode.NoDetailsRoute, captionCase = captionCase).rows.first().items.first()
        AuthoredContinueCaptionCase.entries.forEach { captionCase ->
            val changed = item(captionCase)
            assertEquals(baseline.card, changed.card)
            assertEquals(baseline.playRoute, changed.playRoute)
            assertEquals(baseline.continueCard.progressFraction, changed.continueCard.progressFraction)
            assertNull(changed.openRoute)
        }
        assertNull(item(AuthoredContinueCaptionCase.AbsentResume).resumeLabel)
        assertEquals("27% watched", item(AuthoredContinueCaptionCase.AbsentResume).continueCard.progressLabel)
        assertNull(item(AuthoredContinueCaptionCase.AbsentProgress).resumeLabel)
        assertEquals("", item(AuthoredContinueCaptionCase.AbsentProgress).continueCard.progressLabel)
        assertEquals("Resume · 123456:23:18", item(AuthoredContinueCaptionCase.LongResume).resumeLabel)
        assertEquals("Part 2 · Restored international edition with an intentionally long actual subtitle",
            item(AuthoredContinueCaptionCase.ActualSubtitle).continueCaption.subtitle)
    }
}
