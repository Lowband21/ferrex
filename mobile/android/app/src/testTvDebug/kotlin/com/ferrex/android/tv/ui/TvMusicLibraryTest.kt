package com.ferrex.android.tv.ui

import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.CatalogScreen
import com.ferrex.connectivity.CatalogFolder
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.presentation.core.CatalogVisit
import org.junit.Assert.*
import org.junit.Test

class TvMusicLibraryTest {
    private val music = CatalogFolder("records", "Records", "music", false, true)
    private val anime = CatalogFolder("shows", "Shows", "mixed_video", false, true)
    private fun screen(shelf: String, folder: CatalogFolder = music) =
        CatalogScreen(CatalogVisit(1uL, CatalogRoute.Titles(folder.id)),
            libraries = listOf(music, anime), shelf = shelf)

    @Test fun theMusicLibraryOwnsItsLayoutsAndChildrenTakePrecedence() {
        assertEquals(TvMusicLayout.Covers, screen("albums").tvMusicLayout())
        assertEquals(TvMusicLayout.Artists, screen("artists").tvMusicLayout())
        assertEquals(TvMusicLayout.Tracks, screen("songs").tvMusicLayout())
        assertEquals(TvMusicLayout.Videos, screen("videos").tvMusicLayout())
        assertNull(screen("songs", anime).tvMusicLayout())
        assertNull(screen("library", anime).tvMusicLayout())
        val child = screen("artists").copy(
            visit = CatalogVisit(2uL, CatalogRoute.Children(music.id, "parent", "album")))
        assertEquals(TvMusicLayout.Tracks, child.tvMusicLayout())
        assertEquals(TvMusicLayout.Covers, child.copy(
            visit = CatalogVisit(3uL, CatalogRoute.Children(music.id, "parent", "albums"))
        ).tvMusicLayout())
    }

    @Test fun dpadWindowFitsOnlyWholeRowsAndLeavesAReadableCaption() {
        assertEquals(1, TvMusicLayout.Tracks.columns(912.dp, 9, 4))
        assertEquals(4, TvMusicLayout.Videos.columns(912.dp, 9, 4))
        assertTrue(TvMusicLayout.Artists.columns(912.dp, 9, 4) in 5..8)
        for (capacity in listOf(144, 240, 376, 448, 798)) {
            for (layout in TvMusicLayout.entries) {
                val width = if (layout == TvMusicLayout.Videos) 218 else 124
                val window = layout.rows(capacity, 8, width, 42, 60)
                assertTrue(window.height <= capacity)
                assertTrue(window.rowHeight >= 60)
                assertEquals(window.height, window.rows * window.rowHeight + 8 * (window.rows - 1))
                val first = window.firstRow(23, 0, 30)
                assertTrue(23 in first until first + window.rows)
            }
        }
    }
}
