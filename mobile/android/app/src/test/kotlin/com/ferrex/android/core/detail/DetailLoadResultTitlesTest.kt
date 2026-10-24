package com.ferrex.android.core.detail

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import org.junit.Assert.assertEquals
import org.junit.Test

class DetailLoadResultTitlesTest {
    @Test fun loadedTitlesMatchTheirMappedDetailPages() {
        val series = SeriesDetail("series", "library", "Signal Series", null, null, null, 1, 2, 1, 2, null, null, null,
            emptyList(), "Tagline", null, false, 1234, DetailImageSet())
        val season = SeasonDetail("season", 1, "Season One", null, null, 2, null, DetailImageSet())
        val episode = EpisodeDetail("episode", "library", "series", 1, 2, "The Second Hour", null, null, 42, 1234,
            "file", "file.mkv", DetailImageSet())
        val results = listOf(
            DetailLoadResult.Movie(route(BrowseMediaType.Movie, "movie"), MovieDetail("movie", "library", "Cache Movie", null,
                null, 95, null, null, null, emptyList(), "A cached story", null, 100, "file", "movie.mkv", DetailImageSet())),
            DetailLoadResult.Series(route(BrowseMediaType.Series, "series"),
                SeriesBundleDetail(series, listOf(season), mapOf(1 to listOf(episode)), EpisodesAvailability.Available(1))),
            DetailLoadResult.Season(route(BrowseMediaType.Season, "season"), series, season, listOf(episode)),
            DetailLoadResult.Season(route(BrowseMediaType.Season, "season"), null, season, emptyList()),
            DetailLoadResult.Episode(route(BrowseMediaType.Episode, "episode"), episode, series, listOf(episode)),
            DetailLoadResult.Episode(route(BrowseMediaType.Episode, "episode"), episode, null),
        )

        results.forEach { result -> assertEquals(result.toString(), DetailPageMapper.toPage(result).title, result.displayTitle) }
        assertEquals(listOf("Cache Movie", "Signal Series", "Season One", "Season One", "The Second Hour", "The Second Hour"),
            results.map { it.displayTitle })
    }

    @Test fun missingDetailReadsAsGenericDetailsCaller() {
        val missing = DetailLoadResult.Missing(route(BrowseMediaType.Movie, "movie"), "Details unavailable", "Couldn't load.", "library")

        assertEquals("Details", missing.displayTitle)
    }

    private fun route(type: BrowseMediaType, id: String) = MediaRouteArgs(type, id, "library", BrowseSourceSurface.LibraryGrid)
}
