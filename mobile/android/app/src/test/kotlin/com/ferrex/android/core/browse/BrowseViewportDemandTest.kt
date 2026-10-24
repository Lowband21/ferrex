package com.ferrex.android.core.browse

import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import org.junit.Assert.assertEquals
import org.junit.Test

class BrowseViewportDemandTest {
    private val cards = (0 until 5).map { i ->
        LibraryMediaCard("movie:$i", "Movie $i", "", "Library",
            MediaRouteArgs(BrowseMediaType.Movie, "movie-$i", "library", BrowseSourceSurface.LibraryGrid),
            ImageRequestKey("poster-$i", BrowseImageCategory.Poster), null, null,
            backdropKey = ImageRequestKey("backdrop-$i", BrowseImageCategory.Backdrop, BackdropImageSize.W780).takeIf { i != 2 })
    }

    @Test fun wideDemandKeepsEachCardsPosterThenBackdrop() {
        val expected = cards.flatMap { listOfNotNull(it.imageKey, it.backdropKey) }

        assertEquals(expected, BrowseViewportDemand.imageKeys(cards).toList())
        assertEquals(expected, BrowseViewportDemand.imageKeys(cards, includeBackdrops = true).toList())
    }

    @Test fun postersDemandRequestsNoBackdropCategoryKeys() {
        val keys = BrowseViewportDemand.imageKeys(cards, includeBackdrops = false)

        assertEquals(cards.map { it.imageKey }, keys.toList())
        assertEquals(emptyList<ImageRequestKey>(), keys.filter { it.category == BrowseImageCategory.Backdrop })
    }
}
