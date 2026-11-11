package com.ferrex.android.qa

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.browse.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.nio.file.Files

class CollectionSaveQaFixtureTest {
    @Test fun allSeventeenGroundedWorksDecodeThroughProductionDetailCache() = runTest {
        val rows = Json.parseToJsonElement(File("src/debug/assets/collection-save-001/catalog.json").readText()).jsonObject.getValue("media").jsonArray.map { it.jsonObject }
        val libraries = listOf(LibraryInfo("636f6c6c-6c69-7000-8000-000000000001", "Movies", LibraryKind.Movies), LibraryInfo("636f6c6c-6c69-7000-8000-000000000002", "Series", LibraryKind.Series))
        val directory = Files.createTempDirectory("collection-detail-fixture").toFile()
        try {
            val repository = LibraryRepository(CollectionSaveQaLibrary(rows, libraries), LibraryDiskCache(directory))
            val scope = collectionSaveQaScope("https://fixture.invalid", "fixture-user", libraries)
            assertTrue(ContentAccessAuthority.isCurrent(scope))
            repository.refreshLibraries(scope)
            repository.syncMovieLibrary(scope, libraries.first(), libraries)
            repository.syncSeriesLibrary(scope, libraries.last(), libraries)
            assertEquals(17, rows.size)
            rows.forEach { row ->
                val media = CollectionSaveQaLibrary.mediaId(row)
                val movie = media.kind == "movie"
                val route = MediaRouteArgs(if (movie) BrowseMediaType.Movie else BrowseMediaType.Series, media.id, (if (movie) libraries.first() else libraries.last()).id, BrowseSourceSurface.LibraryGrid)
                val detail = DetailCache.resolve(repository.state.value, route)
                when (detail) {
                    is DetailLoadResult.Movie -> assertEquals(row.getValue("title").jsonPrimitive.content, detail.detail.title)
                    is DetailLoadResult.Series -> assertEquals(row.getValue("title").jsonPrimitive.content, detail.detail.series.title)
                    else -> fail("Grounded fixture failed production detail: $media $detail")
                }
            }
        } finally { ContentAccessAuthority.lapse(); directory.deleteRecursively() }
    }
}
