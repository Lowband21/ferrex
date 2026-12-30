package com.ferrex.android.core.library

import com.google.flatbuffers.FlatBufferBuilder
import ferrex.files.MediaFile
import ferrex.files.MediaFileMetadata
import ferrex.library.MediaBatchData
import ferrex.library.SeriesBundleData
import ferrex.media.EpisodeReference
import ferrex.media.Media
import ferrex.media.MediaVariant
import ferrex.media.MovieReference
import ferrex.media.SeasonReference
import ferrex.media.SeriesReference
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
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

    @Test
    fun seasonByIdIsExactFirstMatchInCanonicalOrder() {
        val series = id(1)
        val duplicate = id(2)
        val other = id(3)
        // Bundle order lists season 2 first; canonical (series, season) order puts season 1 first.
        val accessor = accessor(
            series = series,
            titles = listOf("Series"),
            seasons = listOf(duplicate to 2, other to 3, duplicate to 1),
        )

        assertEquals(1, accessor.seasonById(duplicate.toString())?.seasonNumber?.toInt())
        assertEquals(3, accessor.seasonById(other.toString())?.seasonNumber?.toInt())
        assertNull(accessor.seasonById(duplicate.toString().uppercase()))
        assertNull(accessor.seasonById(" $duplicate"))
        assertNull(accessor.seasonById(id(99).toString()))
        assertNull(accessor.seasonById(series.toString()))
        // Normalizing lookups keep their own contract.
        assertEquals(1, accessor.findSeason(" ${duplicate.toString().uppercase()} ")?.seasonNumber)
    }

    @Test
    fun canonicalSeasonAndEpisodeOrderMatchesTheFormerComparatorIncludingTies() {
        val first = id(5)
        val second = id(1)
        // Shuffled numbers with duplicate (series, season) and (series, season, episode) ties.
        val seasonsA = listOf(id(20) to 2, id(21) to 1, id(22) to 2, id(23) to 0, id(24) to 1)
        val seasonsB = listOf(id(30) to 1, id(31) to 1, id(32) to 0)
        val episodesA = listOf(
            Episode(id(40), id(20), 2, 3), Episode(id(41), id(21), 1, 2), Episode(id(42), id(20), 2, 1),
            Episode(id(43), id(21), 1, 2), Episode(id(44), id(22), 2, 1), Episode(id(45), id(23), 0, 1),
        )
        val episodesB = listOf(Episode(id(50), id(30), 1, 1), Episode(id(51), id(31), 1, 1), Episode(id(52), id(32), 0, 4))
        val bundles = parsed(first, titles = listOf("A"), seasons = seasonsA, episodes = episodesA) +
            parsed(second, titles = listOf("B"), seasons = seasonsB, episodes = episodesB)
        val accessor = SeriesLibraryAccessor(bundles)

        data class Row(val id: UUID, val series: UUID, val season: Int, val episode: Int)
        val seasonRows = seasonsA.map { Row(it.first, first, it.second, 0) } + seasonsB.map { Row(it.first, second, it.second, 0) }
        val episodeRows = episodesA.map { Row(it.id, first, it.seasonNumber, it.episodeNumber) } +
            episodesB.map { Row(it.id, second, it.seasonNumber, it.episodeNumber) }
        val former = compareBy<Row> { it.series.toString() }.thenBy { it.season }.thenBy { it.episode }

        assertEquals(seasonRows.sortedWith(former).map { it.id.toString() },
            (0 until accessor.seasonCount).map { accessor.seasonAt(it)!!.id.toUuidString() })
        assertEquals(episodeRows.sortedWith(former).map { it.id.toString() },
            (0 until accessor.episodeCount).map { accessor.episodeAt(it)!!.id.toUuidString() })
    }

    @Test
    fun bundleForSeriesKeepsBundleItemOrderPerKindAndFirstDuplicateBundle() {
        val series = id(1)
        val episodes = listOf(Episode(id(40), id(20), 2, 3), Episode(id(41), id(21), 1, 2), Episode(id(42), id(20), 2, 1))
        val bundles = parsed(series, titles = listOf("First"), seasons = listOf(id(20) to 2, id(21) to 1), episodes = episodes) +
            parsed(series, titles = listOf("Second"), episodes = listOf(Episode(id(43), id(21), 1, 1)))
        val bundle = SeriesLibraryAccessor(bundles).bundleForSeries(series.toString())!!

        assertEquals(listOf("First"), bundle.seriesReferences.map { it.title })
        assertEquals(listOf(id(20), id(21)).map(UUID::toString), bundle.seasons.map { it.id.toUuidString() })
        assertEquals(episodes.map { it.id.toString() }, bundle.episodes.map { it.id.toUuidString() })
        assertEquals(listOf(id(41).toString()), bundle.episodesForSeason(1).map { it.id.toUuidString() })
        assertNull(SeriesLibraryAccessor(bundles).bundleForSeries(series.toString().uppercase()))
    }

    @Test
    fun movieIdentityIndexIsBuiltWithTheSnapshot() {
        val accessor = movieAccessor(listOf(id(1) to "One", id(2) to "Two"))
        // Structural guard: the identity index is a plain field filled by the constructor, not a lazy
        // delegate (a `movieIdentities$delegate` field) whose first read would walk the library on
        // the caller's (Main) thread.
        val fields = MovieLibraryAccessor::class.java.declaredFields
        assertTrue(fields.none { it.name.endsWith("\$delegate") })
        val field = fields.single { it.name.startsWith("movieIdentities") }
        field.isAccessible = true
        assertEquals("movieIdentities", field.name)
        val index = field.get(accessor)
        val size = index.javaClass.getDeclaredMethod("getSize").apply { isAccessible = true }
        assertEquals(2, size.invoke(index))
    }

    @Test
    fun movieLookupsKeepFirstMatchNormalizedFindAndLastWinsExactIndex() {
        val duplicate = id(1)
        val accessor = movieAccessor(listOf(duplicate to "First", id(2) to "Other", duplicate to "Last"))

        assertEquals("First", accessor.findMovie(duplicate.toString())?.title)
        assertEquals("First", accessor.findMovie("  ${duplicate.toString().uppercase()} ")?.title)
        assertEquals("Last", accessor.movieById(duplicate.toString())?.title)
        assertNull(accessor.movieById(duplicate.toString().uppercase()))
        assertNull(accessor.findMovie(id(99).toString()))
        assertNull(accessor.findMovie("not-a-uuid"))
        // The former string keys only matched canonical text; lenient UUID.fromString forms must not.
        val short = id(2).toString().replace(Regex("(^|-)0+(?=[0-9a-f])"), "$1")
        assertFalse(short == id(2).toString())
        assertNull(accessor.movieById(short))
        assertNull(accessor.findMovie(short))
        assertNull(accessor.movieById(" ${duplicate} "))
        assertEquals("Other", accessor.movieById(id(2).toString())?.title)
        assertEquals(3, accessor.movieCount)
        assertEquals(2, accessor.distinctMovieIdentityCount)
        assertEquals(listOf("First", "Other", "Last"), (0 until accessor.movieCount).map { accessor.movieAt(it)?.title })
    }

    /** Evidence only: `FERREX_DETAIL_BENCH=1` prints construction vs first-lookup cost for 10k movies. */
    @Test
    fun benchmarkTenThousandMovieAccessorFirstLookup() {
        assumeTrue(System.getenv("FERREX_DETAIL_BENCH") == "1")
        val movies = (1..10_000).map { id(it) to "Movie $it" }
        val batches = movieBatches(movies)
        repeat(3) { MovieLibraryAccessor(batches).movieById(movies.last().first.toString()) }
        val runs = 9
        val construct = LongArray(runs)
        val firstLookup = LongArray(runs)
        val findMovie = LongArray(runs)
        repeat(runs) { run ->
            var started = System.nanoTime()
            val accessor = MovieLibraryAccessor(batches)
            construct[run] = System.nanoTime() - started
            started = System.nanoTime()
            assertFalse(accessor.movieById(movies[5_000].first.toString()) == null)
            firstLookup[run] = System.nanoTime() - started
            started = System.nanoTime()
            repeat(100) { accessor.findMovie(movies[(it * 97) % movies.size].first.toString()) }
            findMovie[run] = System.nanoTime() - started
        }
        fun median(values: LongArray) = values.sorted()[values.size / 2] / 1_000
        println("FERREX_BENCH movies=10000 construct_us=${median(construct)} first_movieById_us=${median(firstLookup)} findMovie_x100_us=${median(findMovie)}")
    }

    private fun movieAccessor(movies: List<Pair<UUID, String>>) = MovieLibraryAccessor(movieBatches(movies))

    private fun movieBatches(movies: List<Pair<UUID, String>>): List<ParsedMovieBatch> {
        val builder = FlatBufferBuilder(1024 + movies.size * 96)
        val media = movies.map { (id, title) ->
            val text = builder.createString(title)
            MovieReference.startMovieReference(builder)
            MovieReference.addBatchId(builder, 1u)
            MovieReference.addTitle(builder, text)
            MovieReference.addLibraryId(builder, id(10).toFlatBufferUuid(builder))
            MovieReference.addId(builder, id.toFlatBufferUuid(builder))
            Media.createMedia(builder, MediaVariant.MovieReference, MovieReference.endMovieReference(builder))
        }.toIntArray()
        val items = MediaBatchData.createItemsVector(builder, media)
        builder.finish(MediaBatchData.createMediaBatchData(builder, 1u, 1UL, items))
        return LibraryFlatBuffers.parseMoviePayload(ByteBuffer.wrap(builder.sizedByteArray()).order(ByteOrder.LITTLE_ENDIAN), 1).getOrThrow()
    }

    @Test
    fun seriesVideoUsesIndependentMaximaAndOnlyCompleteTotalsForTheOwner() {
        val show = id(1)
        val first = Episode(id(3), id(2), 1, 1, video = SeriesVideo(720, 14_000_000, 1_000))
        val next = Episode(id(4), id(2), 1, 2, video = SeriesVideo(2160, 10_000_000, 2_000))
        val other = Episode(id(5), id(2), 1, 3, library = id(11), video = SeriesVideo(4320, 60_000_000, 3_000))
        fun snapshot(vararg episodes: Episode) =
            accessor(show, titles = listOf("Show"), episodes = episodes.toList()).seriesVideo(show.toString())
        assertEquals(SeriesVideo(2160, 14_000_000, 3_000), snapshot(first, next, other))
        assertEquals(SeriesVideo(2160, 10_000_000, null), snapshot(first.copy(video = null), next))
        assertEquals(SeriesVideo(null, null, null), snapshot(other))
    }

    private data class Episode(
        val id: UUID,
        val season: UUID,
        val seasonNumber: Int,
        val episodeNumber: Int,
        val library: UUID? = null,
        val video: SeriesVideo? = null,
    )

    private fun accessor(
        series: UUID,
        library: UUID = id(10),
        version: Long = 1,
        titles: List<String>,
        seasons: List<Pair<UUID, Int>> = emptyList(),
        episodes: List<Episode> = emptyList(),
    ): SeriesLibraryAccessor = SeriesLibraryAccessor(parsed(series, library, version, titles, seasons, episodes))

    private fun parsed(
        series: UUID,
        library: UUID = id(10),
        version: Long = 1,
        titles: List<String>,
        seasons: List<Pair<UUID, Int>> = emptyList(),
        episodes: List<Episode> = emptyList(),
    ): List<ParsedSeriesBundle> {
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
                val file = episode.video?.let { video ->
                    MediaFileMetadata.startMediaFileMetadata(builder)
                    MediaFileMetadata.addHeight(builder, video.resolution!!.toUInt())
                    MediaFileMetadata.addBitrate(builder, video.bitrate!!.toULong())
                    val metadata = MediaFileMetadata.endMediaFileMetadata(builder)
                    val name = builder.createString("Episode.mkv")
                    MediaFile.startMediaFile(builder)
                    MediaFile.addFilename(builder, name)
                    MediaFile.addSize(builder, video.fileSize!!.toULong())
                    MediaFile.addMetadata(builder, metadata)
                    MediaFile.addId(builder, episode.id.toFlatBufferUuid(builder))
                    MediaFile.endMediaFile(builder)
                }
                EpisodeReference.startEpisodeReference(builder)
                file?.let { EpisodeReference.addFile(builder, it) }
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
        return LibraryFlatBuffers.parseSeriesPayload(bytes, series.toString()).getOrThrow()
    }

    private fun id(seed: Int) = UUID(0x018f5f8d00007000L + seed, 0x8000000000000000UL.toLong() + seed)
}
