package com.ferrex.android.core.home

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.BrowseViewportDemand
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.core.watch.ContinueWatchingProgressState
import org.junit.Assert.assertEquals
import org.junit.Test

class HomeImageDemandTest {
    private val continueRow = row("continue", HomeRowKind.ContinueWatching, 3)
    private val firstShelf = row("first", HomeRowKind.Collection, 4)
    private val channels = row("channels", HomeRowKind.Channels, 2)
    private val secondShelf = row("second", HomeRowKind.Collection, 6)
    private val emptyShelf = HomeFeatureRow("empty", "Empty", "No items in this row", HomeRowKind.Collection, HomeRowState.Empty, emptyList())
    private val feature = HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(continueRow, firstShelf, channels, emptyShelf, secondShelf))

    @Test fun tvKeepsEveryPosterAndOnlyContinueWatchingBackdropsInCardOrder() {
        val expected = feature.rows.flatMap { row -> row.items.flatMap { item ->
            listOfNotNull(item.card.imageKey, item.card.backdropKey?.takeIf { row.kind == HomeRowKind.ContinueWatching })
        } }
        val keys = HomeImageDemand.keys(feature, includeStageCandidates = false)

        assertEquals(expected, keys.toList())
        assertEquals(15, keys.count { it.category == BrowseImageCategory.Poster })
        assertEquals(continueRow.items.map { it.card.backdropKey }, keys.filter { it.category == BrowseImageCategory.Backdrop })
        assertEquals(allCardsDemand().filter { it in keys }, keys.toList())
    }

    @Test fun phoneAddsOnlyTheFirstEightStageCandidatesWhereverTheirCardsSit() {
        val keys = HomeImageDemand.keys(feature, includeStageCandidates = true)
        val backdrops = keys.filter { it.category == BrowseImageCategory.Backdrop }

        // The stage takes the first eight distinct backdrops across all Home cards: three
        // Continue cards, four first-shelf cards and the first channel-row card.
        val stage = (continueRow.items + firstShelf.items + channels.items.take(1)).map { it.card.backdropKey }
        assertEquals(stage, backdrops)
        assertEquals(15, keys.count { it.category == BrowseImageCategory.Poster })
        assertEquals(allCardsDemand().filter { it in keys }, keys.toList())
    }

    @Test fun stageCandidatesCannotPushContinueWatchingBackdropsOut() {
        val longShelf = row("long", HomeRowKind.Collection, 12)
        val lateContinue = row("late", HomeRowKind.ContinueWatching, 2)
        val shaped = HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(longShelf, lateContinue))
        val backdrops = HomeImageDemand.keys(shaped, includeStageCandidates = true).filter { it.category == BrowseImageCategory.Backdrop }

        assertEquals(longShelf.items.take(8).map { it.card.backdropKey } + lateContinue.items.map { it.card.backdropKey }, backdrops)
        assertEquals(lateContinue.items.map { it.card.backdropKey }, HomeImageDemand.keys(shaped, includeStageCandidates = false)
            .filter { it.category == BrowseImageCategory.Backdrop })
    }

    private fun allCardsDemand(): List<ImageRequestKey> = BrowseViewportDemand.imageKeys(feature.cards).toList()

    private fun row(key: String, kind: HomeRowKind, count: Int): HomeFeatureRow =
        HomeFeatureRow(key, key, "", kind, HomeRowState.Ready, (0 until count).map { card(key, it) })

    private fun card(row: String, index: Int): HomeFeatureCard {
        val route = MediaRouteArgs(BrowseMediaType.Movie, "$row-$index", null, BrowseSourceSurface.HomeShelf)
        val poster = ImageRequestKey("$row-poster-$index", BrowseImageCategory.Poster)
        val backdrop = ImageRequestKey("$row-backdrop-$index", BrowseImageCategory.Backdrop, BackdropImageSize.W780)
        val media = LibraryMediaCard("$row:$index", "$row $index", "", "", route, poster, null, null, backdropKey = backdrop)
        return HomeFeatureCard(media, route, ContinueWatchingCard(media.stableKey, media.title, "", "", null,
            ContinueWatchingProgressState.Pending, poster, route))
    }
}
