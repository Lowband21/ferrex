package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.library.CachedSeriesLibrary
import com.ferrex.android.core.library.LibraryFlatBuffers
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.SeriesLibraryAccessor
import com.ferrex.android.core.library.toFlatBufferUuid
import com.ferrex.android.core.playback.cut.EndedTitle
import com.ferrex.android.core.playback.cut.EpisodePlace
import com.ferrex.android.core.playback.cut.Following
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.presentation.core.QueueSource
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.details.EnhancedSeriesDetails
import ferrex.details.EpisodeDetails
import ferrex.files.MediaFile
import ferrex.library.SeriesBundleData
import ferrex.media.EpisodeReference
import ferrex.media.Media
import ferrex.media.MediaVariant
import ferrex.media.SeasonReference
import ferrex.media.SeriesReference
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID
import org.junit.Assert.assertEquals
import org.junit.Test

/** What follows an episode, read from a library as the server sends it. */
@OptIn(ExperimentalUnsignedTypes::class)
class SeriesPlaybackQueueTest {
    private fun id(n: Int) = UUID(0x1234000000004000L, Long.MIN_VALUE + n)
    private val home = id(1)
    private val series = id(2)
    private fun season(number: Int) = id(10 + number)
    private fun episode(season: Int, number: Int) = id(100 * (season + 1) + number)
    private fun key(season: Int, number: Int) = episode(season, number).toString()
    private fun file(season: Int, number: Int) = id(1_000 + 100 * season + number)

    /** One file that holds the first two episodes. */
    private fun together(season: Int, number: Int) = file(season, if (season == 1 && number == 2) 1 else number)

    private val fresh = LibraryFreshness.Fresh(itemCount = 1, syncedAtMillis = System.currentTimeMillis())

    /** [places] in no particular order, how many of them the server counts, and the library that the app last looked at. */
    private fun library(vararg places: Pair<Int, Int>, counted: Int = places.size, freshness: LibraryFreshness = fresh, looked: UUID = home,
        file: (Int, Int) -> UUID = ::file): LibraryRepositoryState {
        val b = FlatBufferBuilder(4096)
        val name = b.createString("Signal Grove")
        EnhancedSeriesDetails.startEnhancedSeriesDetails(b)
        EnhancedSeriesDetails.addName(b, name)
        EnhancedSeriesDetails.addAvailableEpisodes(b, counted.toUShort())
        val details = EnhancedSeriesDetails.endEnhancedSeriesDetails(b)
        SeriesReference.startSeriesReference(b)
        SeriesReference.addTitle(b, name)
        SeriesReference.addDetails(b, details)
        SeriesReference.addLibraryId(b, home.toFlatBufferUuid(b))
        SeriesReference.addId(b, series.toFlatBufferUuid(b))
        val items = mutableListOf(Media.createMedia(b, MediaVariant.SeriesReference, SeriesReference.endSeriesReference(b)))
        for (number in places.map { it.first }.distinct()) {
            SeasonReference.startSeasonReference(b)
            SeasonReference.addSeasonNumber(b, number.toUShort())
            SeasonReference.addLibraryId(b, home.toFlatBufferUuid(b))
            SeasonReference.addSeriesId(b, series.toFlatBufferUuid(b))
            SeasonReference.addId(b, season(number).toFlatBufferUuid(b))
            items += Media.createMedia(b, MediaVariant.SeasonReference, SeasonReference.endSeasonReference(b))
        }
        for ((inSeason, number) in places) {
            val title = b.createString("Title $inSeason.$number")
            EpisodeDetails.startEpisodeDetails(b)
            EpisodeDetails.addName(b, title)
            val episodeDetails = EpisodeDetails.endEpisodeDetails(b)
            val fileName = b.createString("$inSeason-$number.mkv")
            MediaFile.startMediaFile(b)
            MediaFile.addFilename(b, fileName)
            MediaFile.addId(b, file(inSeason, number).toFlatBufferUuid(b))
            val media = MediaFile.endMediaFile(b)
            EpisodeReference.startEpisodeReference(b)
            EpisodeReference.addDetails(b, episodeDetails)
            EpisodeReference.addFile(b, media)
            EpisodeReference.addSeasonNumber(b, inSeason.toUShort())
            EpisodeReference.addEpisodeNumber(b, number.toUShort())
            EpisodeReference.addLibraryId(b, home.toFlatBufferUuid(b))
            EpisodeReference.addSeriesId(b, series.toFlatBufferUuid(b))
            EpisodeReference.addSeasonId(b, season(inSeason).toFlatBufferUuid(b))
            EpisodeReference.addId(b, episode(inSeason, number).toFlatBufferUuid(b))
            items += Media.createMedia(b, MediaVariant.EpisodeReference, EpisodeReference.endEpisodeReference(b))
        }
        val all = SeriesBundleData.createItemsVector(b, items.toIntArray())
        SeriesBundleData.startSeriesBundleData(b)
        SeriesBundleData.addVersion(b, 1uL)
        SeriesBundleData.addItems(b, all)
        SeriesBundleData.addSeriesId(b, series.toFlatBufferUuid(b))
        b.finish(SeriesBundleData.endSeriesBundleData(b))
        val bundle = LibraryFlatBuffers.parseSeriesPayload(ByteBuffer.wrap(b.sizedByteArray()).order(ByteOrder.LITTLE_ENDIAN), series.toString()).getOrThrow()
        return LibraryRepositoryState(freshness = freshness, selectedLibraryId = looked.toString(),
            seriesLibraries = listOf(CachedSeriesLibrary(LibraryInfo(home.toString(), "Series", LibraryKind.Series), SeriesLibraryAccessor(bundle))))
    }

    private fun route(season: Int, number: Int) = PlaybackRouteContract(file(season, number).toString(), key(season, number), BrowseMediaType.Episode, null, true,
        MediaRouteArgs(BrowseMediaType.Series, series.toString(), home.toString(), BrowseSourceSurface.LibraryGrid).toRouteString())

    private fun end(at: Pair<Int, Int>, library: LibraryRepositoryState, order: EpisodeSequence? = null): EndedTitle? {
        val route = route(at.first, at.second)
        return seriesPlaybackQueue(route, library, WatchRepositoryState(), order)?.endOf(route, order)
    }

    @Test fun aSeriesRunsThroughItsSeasonsToItsLastEpisode() {
        val library = library(2 to 1, 1 to 2, 0 to 1, 1 to 1)
        val first = requireNotNull(end(1 to 1, library))
        assertEquals("Title 1.1", first.title)
        assertEquals("Signal Grove", first.series)
        assertEquals(EpisodePlace(1, 1), first.place)
        assertEquals(EpisodePlace(1, 2), (first.following as Following.Episode).place)
        assertEquals(season(1).toString(), first.returnTarget?.seasonId)
        assertEquals(Following.Episode(route(2, 1), EpisodePlace(2, 1)), end(1 to 2, library)?.following)
        assertEquals(Following.Last(), end(2 to 1, library)?.following)
        // The special is not part of that run, neither before nor after it.
        val special = requireNotNull(end(0 to 1, library))
        assertEquals(Following.Last(certain = false), special.following)
        assertEquals(EndedTitle("Title 0.1", "Signal Grove", EpisodePlace(0, 1), special.following), special)
    }

    @Test fun theEndOfAnOldOrShortListProvesNothing() {
        assertEquals(Following.Last(certain = false), end(1 to 2, library(1 to 1, 1 to 2, counted = 3))?.following)
        val offline = LibraryFreshness.StaleOffline("No connection", itemCount = 1, lastSyncedAtMillis = 0)
        assertEquals(Following.Unknown, end(1 to 2, library(1 to 1, 1 to 2, freshness = offline))?.following)
        // The films are up to date. These episodes are from last week for all anybody knows.
        assertEquals(Following.Unknown, end(1 to 2, library(1 to 1, 1 to 2, looked = id(77)))?.following)
        // What follows on it does.
        assertEquals(Following.Episode(route(1, 2), EpisodePlace(1, 2)), end(1 to 1, library(1 to 1, 1 to 2, freshness = offline))?.following)
    }

    @Test fun anOrderOfOnesOwnPlacesSpecialsAndPauses() {
        val library = library(1 to 1, 1 to 2, 1 to 4, 0 to 1)
        val order = EpisodeSequence(listOf(key(1, 1), key(0, 1), key(1, 2), key(1, 4)), stopAfter = listOf(key(0, 1), key(1, 2)))
        assertEquals(Following.Episode(route(0, 1), EpisodePlace(0, 1)), end(1 to 1, library, order)?.following)
        assertEquals(Following.Episode(route(1, 2), EpisodePlace(1, 2), waits = true), end(0 to 1, library, order)?.following)
        assertEquals(Following.Episode(route(1, 4), EpisodePlace(1, 4), waits = true, gap = 3..3), end(1 to 2, library, order)?.following)
        assertEquals(Following.Last(), end(1 to 4, library, order)?.following)
        // Without one the usual order waits there too. A new season is no gap.
        assertEquals(Following.Episode(route(1, 4), EpisodePlace(1, 4), waits = true, gap = 3..3), end(1 to 2, library)?.following)
        assertEquals(Following.Episode(route(2, 3), EpisodePlace(2, 3)), end(1 to 2, library(1 to 1, 1 to 2, 2 to 3))?.following)
    }

    /** The server sends an empty one for a title that stands alone, and leaves out what the viewer has left out. */
    @Test fun anOrderWithoutThisEpisodeEndsWithIt() {
        val library = library(1 to 1, 1 to 2, 1 to 3)
        for (order in listOf(EpisodeSequence(emptyList()), EpisodeSequence(listOf(key(1, 1), key(1, 3))))) {
            val end = requireNotNull(end(1 to 2, library, order))
            assertEquals(Following.Last(certain = false), end.following)
            assertEquals("Title 1.2", end.title)
            assertEquals(EpisodePlace(1, 2), end.place)
        }
        assertEquals(Following.Episode(route(1, 3), EpisodePlace(1, 3)), end(1 to 1, library, EpisodeSequence(listOf(key(1, 1), key(1, 3))))?.following)
    }

    @Test fun aFileWithTwoEpisodesIsNotItsOwnSequel() {
        val library = library(1 to 1, 1 to 2, 1 to 3, file = ::together)
        assertEquals(Following.Episode(route(1, 3), EpisodePlace(1, 3), shared = 2..2), end(1 to 1, library)?.following)
        // Begun with the second one it is the same file, and there is nothing to skip.
        val second = PlaybackRouteContract(together(1, 2).toString(), key(1, 2), BrowseMediaType.Episode, null, true, route(1, 2).sourceDetailRoute)
        val queue = requireNotNull(seriesPlaybackQueue(second, library, WatchRepositoryState()))
        assertEquals(Following.Episode(route(1, 3), EpisodePlace(1, 3)), queue.endOf(second, order = null)?.following)
        // The server's stops hold at both.
        val all = listOf(key(1, 1), key(1, 2), key(1, 3))
        for (stops in listOf(listOf(key(1, 1)), listOf(key(1, 2)), emptyList()))
            assertEquals(stops.isNotEmpty(), (end(1 to 1, library, EpisodeSequence(all, stops))?.following as Following.Episode).waits)
        // What is missing after the second one is missing.
        assertEquals(Following.Episode(route(1, 4), EpisodePlace(1, 4), waits = true, gap = 3..3, shared = 2..2),
            end(1 to 1, library(1 to 1, 1 to 2, 1 to 4, file = ::together))?.following)
        // And where the file holds the rest of the series, its end is the end.
        assertEquals(Following.Last(), end(1 to 1, library(1 to 1, 1 to 2, file = ::together))?.following)
    }

    /** The order goes on with an episode that is not here yet. Nobody may skip it, and nobody may call this the end. */
    @Test fun anOrderWithAHoleHasNoAnswerButKnowsWhatEnded() {
        val order = EpisodeSequence(listOf(key(1, 1), key(1, 2), key(1, 3)))
        val snapshot = requireNotNull(seriesPlaybackQueue(route(1, 1), library(1 to 1, 1 to 3), WatchRepositoryState(), order))
        assertEquals(QueueSource.ONE_OFF, snapshot.facts.source)
        assertEquals(EndedTitle("Title 1.1", "Signal Grove", EpisodePlace(1, 1), Following.Unknown), snapshot.endOf(route(1, 1), order))
        // The next reading has it.
        assertEquals(Following.Episode(route(1, 2), EpisodePlace(1, 2)), end(1 to 1, library(1 to 1, 1 to 2, 1 to 3), order)?.following)
    }

    @Test fun anEpisodeThatIsNowhereHasNoNameOfItsOwn() {
        assertEquals(EndedTitle("", following = Following.Unknown), end(5 to 5, library(1 to 1)))
    }
}
