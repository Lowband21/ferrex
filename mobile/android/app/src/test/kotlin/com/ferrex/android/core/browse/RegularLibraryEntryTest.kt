package com.ferrex.android.core.browse

import com.ferrex.connectivity.CatalogFolder
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.presentation.core.CatalogVisit
import org.junit.Assert.*
import org.junit.Test

class RegularLibraryEntryTest {
    private fun folder(kind: String) =
        CatalogFolder(kind, kind, kind, kind == "personal_videos", true)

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
