package com.ferrex.android.core.library

import com.google.flatbuffers.FlatBufferBuilder
import ferrex.library.SeriesBundleData
import ferrex.media.EpisodeReference
import ferrex.media.Media
import ferrex.media.MediaVariant
import ferrex.media.SeasonReference
import ferrex.media.SeriesReference
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@OptIn(ExperimentalUnsignedTypes::class)
class SeriesLibraryLookupTest {
    @Test
    fun indexedLookupsKeepNormalizationTypedMissesAndExistingDuplicateSelection() {
        val series = id(1)
        val season = id(2)
        val episode = id(3)
        val accessor = accessor(
            series = series,
            titles = listOf("First series", "Last series"),
            seasons = listOf(season to 2, season to 1),
            episodes = listOf(Episode(episode, season, 2, 9), Episode(episode, season, 1, 4)),
        )
        fun query(id: UUID) = "  ${id.toString().uppercase()}  "

        assertEquals("First series", accessor.findSeries(query(series))?.title)
        assertEquals("Last series", accessor.seriesById(series.toString())?.title)
        assertEquals(1, accessor.distinctSeriesIdentityCount)
        assertEquals(1, accessor.findSeason(query(season))?.seasonNumber)
        val found = accessor.findEpisode(query(episode))
        assertEquals(1, found?.seasonNumber)
        assertEquals(4, found?.episodeNumber)
        assertEquals("Last series", found?.seriesTitle)
        assertEquals(4, accessor.episodeById(episode.toString())?.episodeNumber?.toInt())
        assertNull(accessor.seriesById(query(series)))
        assertNull(accessor.episodeById(query(episode)))
        assertNull(accessor.findEpisode(series.toString()))
        assertNull(accessor.findSeries(episode.toString()))
        assertNull(accessor.findSeason(episode.toString()))
        assertNull(accessor.findEpisode(id(99).toString()))
        assertNull(accessor.findEpisode("not-a-uuid"))
    }

    @Test
    fun replacingAccessorSnapshotReplacesMetadataOwnerAndNegativeLookups() {
        val series = id(1)
        val season = id(2)
        val episode = id(3)
        val removed = id(4)
        val old = accessor(
            series = series,
            library = id(10),
            titles = listOf("Old series"),
            episodes = listOf(Episode(episode, season, 1, 1), Episode(removed, season, 1, 2)),
        )
        assertEquals("Old series", old.findEpisode(episode.toString())?.seriesTitle)
        assertNull(old.findEpisode(id(5).toString()))
        val replacement = accessor(
            series = series,
            library = id(11),
            version = 2,
            titles = listOf("New series"),
            episodes = listOf(Episode(episode, season, 1, 3), Episode(id(5), season, 1, 4)),
        )

        val current = replacement.findEpisode(episode.toString())
        assertEquals("New series", current?.seriesTitle)
        assertEquals(id(11).toString(), current?.libraryId)
        assertEquals(3, current?.episodeNumber)
        assertNull(replacement.findEpisode(removed.toString()))
        assertEquals(4, replacement.findEpisode(id(5).toString())?.episodeNumber)
        assertEquals("Old series", old.findEpisode(episode.toString())?.seriesTitle)
        assertEquals(id(10).toString(), old.findEpisode(episode.toString())?.libraryId)
        assertEquals(2, old.findEpisode(removed.toString())?.episodeNumber)
    }

    @Test
    fun indexedEpisodeStillRejectsSeriesCaptionFromAnotherLibrary() {
        val accessor = accessor(
            series = id(1),
            library = id(10),
            titles = listOf("Other library's series"),
            episodes = listOf(Episode(id(3), id(2), 1, 1, library = id(11))),
        )
        val found = accessor.findEpisode(id(3).toString())

        assertEquals(id(11).toString(), found?.libraryId)
        assertNull(found?.seriesTitle)
    }

    private data class Episode(
        val id: UUID,
        val season: UUID,
        val seasonNumber: Int,
        val episodeNumber: Int,
        val library: UUID? = null,
    )

    private fun accessor(
        series: UUID,
        library: UUID = id(10),
        version: Long = 1,
        titles: List<String>,
        seasons: List<Pair<UUID, Int>> = emptyList(),
        episodes: List<Episode> = emptyList(),
    ): SeriesLibraryAccessor {
        val builder = FlatBufferBuilder(2048)
        val references = buildList {
            titles.forEach { title ->
                val text = builder.createString(title)
                SeriesReference.startSeriesReference(builder)
                SeriesReference.addTitle(builder, text)
                SeriesReference.addLibraryId(builder, library.toFlatBufferUuid(builder))
                SeriesReference.addId(builder, series.toFlatBufferUuid(builder))
                add(Media.createMedia(builder, MediaVariant.SeriesReference, SeriesReference.endSeriesReference(builder)))
            }
            seasons.forEach { (id, number) ->
                SeasonReference.startSeasonReference(builder)
                SeasonReference.addSeasonNumber(builder, number.toUShort())
                SeasonReference.addLibraryId(builder, library.toFlatBufferUuid(builder))
                SeasonReference.addSeriesId(builder, series.toFlatBufferUuid(builder))
                SeasonReference.addId(builder, id.toFlatBufferUuid(builder))
                add(Media.createMedia(builder, MediaVariant.SeasonReference, SeasonReference.endSeasonReference(builder)))
            }
            episodes.forEach { episode ->
                EpisodeReference.startEpisodeReference(builder)
                EpisodeReference.addSeasonNumber(builder, episode.seasonNumber.toUShort())
                EpisodeReference.addEpisodeNumber(builder, episode.episodeNumber.toUShort())
                EpisodeReference.addLibraryId(builder, (episode.library ?: library).toFlatBufferUuid(builder))
                EpisodeReference.addSeriesId(builder, series.toFlatBufferUuid(builder))
                EpisodeReference.addSeasonId(builder, episode.season.toFlatBufferUuid(builder))
                EpisodeReference.addId(builder, episode.id.toFlatBufferUuid(builder))
                add(Media.createMedia(builder, MediaVariant.EpisodeReference, EpisodeReference.endEpisodeReference(builder)))
            }
        }.toIntArray()
        val items = SeriesBundleData.createItemsVector(builder, references)
        SeriesBundleData.startSeriesBundleData(builder)
        SeriesBundleData.addVersion(builder, version.toULong())
        SeriesBundleData.addItems(builder, items)
        SeriesBundleData.addSeriesId(builder, series.toFlatBufferUuid(builder))
        builder.finish(SeriesBundleData.endSeriesBundleData(builder))
        val bytes = ByteBuffer.wrap(builder.sizedByteArray()).order(ByteOrder.LITTLE_ENDIAN)
        return SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(bytes, series.toString()).getOrThrow())
    }

    private fun id(seed: Int) = UUID(0x018f5f8d00007000L + seed, 0x8000000000000000UL.toLong() + seed)
}
