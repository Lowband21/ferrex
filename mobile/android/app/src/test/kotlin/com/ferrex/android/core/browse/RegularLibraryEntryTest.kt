package com.ferrex.android.core.browse

import com.ferrex.android.ui.home.LibraryTypeChoice
import com.ferrex.connectivity.CatalogControls
import com.ferrex.connectivity.CatalogFolder
import com.ferrex.connectivity.CatalogLineupHandle
import com.ferrex.connectivity.CatalogPage
import com.ferrex.connectivity.CatalogTarget
import com.ferrex.connectivity.CatalogTitle
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.presentation.core.CatalogVisit
import org.junit.Assert.*
import org.junit.Test

class RegularLibraryEntryTest {
    private fun folder(kind: String) =
        CatalogFolder(kind, kind, kind, kind == "personal_videos", true)

    @Test fun queueEditsAndSleepRespectThePlayingOccurrence() {
        val library = java.util.UUID.randomUUID().toString()
        fun song() = CatalogTitle(CatalogTarget(library, java.util.UUID.randomUUID().toString()),
            "music.recording", "Track", 1L, true, null, null, null)
        val first = song()
        val queue = CatalogLineupHandle()
        assertTrue(queue.insert(listOf(first, first), false))
        assertTrue(queue.enqueue(listOf(song(), first), true))
        assertTrue(queue.window(0u, 4u).canUndo)
        assertTrue(queue.undo())
        val before = queue.window(0u, 4u)
        assertEquals(listOf(1uL, 2uL), before.rows.map { it.number })
        assertTrue(queue.setSleep(0u))
        assertEquals(0u, queue.window(0u, 0u).sleepMinutes)
        assertNull(queue.upcoming())
        assertFalse(queue.commitUpcoming(1uL, 2uL))
        assertTrue(queue.setSleep(null))
        assertTrue(queue.commitUpcoming(1uL, 2uL))
        assertFalse(queue.takeSleepPause())
    }

    @Test fun albumTrackRowsDoNotReplaceVideoAndArtistCards() {
        val folder = folder("music")
        val track = CatalogTitle(CatalogTarget(folder.id, "id"), "music.recording", "Track", 1L,
            true, null, "1.2 · 3:15 · Artist", null)
        val page = CatalogPage(folder.id, 1L, listOf(track), emptyList())
        val songs = CatalogScreen(CatalogVisit(1uL, CatalogRoute.Titles(folder.id)),
            libraries = listOf(folder), shelf = "songs", page = page)
        fun children(scheme: String) = songs.copy(visit = CatalogVisit(2uL,
            CatalogRoute.Children(folder.id, "parent", scheme)), shelf = "library")
        assertTrue(songs.trackRows)
        assertTrue(children("album").trackRows)
        assertFalse(children("music_videos").trackRows)
        assertFalse(songs.copy(page = page.copy(titles = listOf(track.copy(kind = "music.artist")))).trackRows)
        assertFalse(songs.copy(libraries = emptyList()).trackRows)
    }

    @Test fun animeOrderIsLimitedToTheSelectedVisibleSeriesAndAddsNoPickerEntry() {
        val shows = folder("tvshows")
        val other = shows.copy(id = "other")
        val controls = CatalogControls(animeProfiles = listOf(shows.id), create = false,
            presets = emptyList(), offlineDays = 0u, profileDownloads = false, resumeQueue = false, scan = false, owned = emptyList())
        val current = CatalogScreen(CatalogVisit(3uL, CatalogRoute.Titles(shows.id)),
            controls = controls, libraries = listOf(shows, other, folder("movies")))
        assertEquals(shows, current.selected)
        assertEquals(LibraryTypeChoice.Series, LibraryTypeChoice.forFolder(shows))
        assertEquals(LibraryTypeChoice.Movies, LibraryTypeChoice.forFolder(folder("movies")))
        assertTrue(current.seriesOrders)
        assertTrue(current.browseLibraries.isEmpty())
        assertNull(current.animeProfile(other.id))
        val films = folder("movies")
        assertNull(current.animeProfile(films.id))
        val filmView = current.copy(
            visit = CatalogVisit(4uL, CatalogRoute.Titles(films.id)),
            controls = controls.copy(animeProfiles = listOf(films.id)),
        )
        assertEquals(films, filmView.selected)
        assertTrue(filmView.profileVideo)
        assertFalse(filmView.seriesOrders)
        assertNull(filmView.animeProfile(shows.id))
        assertTrue(filmView.browseLibraries.isEmpty())
        assertNull(current.copy(controls = null).selected)
        assertNull(current.copy(libraries = listOf(shows.copy(enabled = false))).selected)
        assertNull(current.copy(libraries = listOf(shows.copy(isPrivate = true))).selected)
    }

    @Test fun browseCanOpenARegularLibraryAndNeverDefaultsToPrivateClips() {
        val directory = CatalogScreen(CatalogVisit(1uL, CatalogRoute.Libraries))
        val clips = folder("personal_videos")
        assertNull(directory.copy(libraries = listOf(clips)).firstRegularLibrary)
        for (family in listOf("music", "mixed_video")) {
            val library = folder(family)
            val choices = directory.copy(libraries = listOf(clips, library))
            assertEquals(library, choices.firstRegularLibrary)
            assertNull(choices.copy(busy = true).firstRegularLibrary)
            assertNull(choices.copy(libraries = listOf(library.copy(enabled = false))).firstRegularLibrary)
            for (video in listOf("movies", "tvshows")) {
                assertNull(choices.copy(libraries = listOf(library, folder(video))).firstRegularLibrary)
            }
            val open = CatalogVisit(2uL, CatalogRoute.Titles(family))
            assertNull(choices.copy(visit = open).firstRegularLibrary)
        }
    }
}
