package com.ferrex.android.core.channels

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.lapse
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.detail.DetailCache
import com.ferrex.android.core.library.*
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.details.CastCredit
import ferrex.details.CrewCredit
import ferrex.details.EnhancedMovieDetails
import ferrex.details.EnhancedSeriesDetails
import ferrex.details.EpisodeDetails
import ferrex.library.MediaBatchData
import ferrex.library.SeriesBundleData
import ferrex.media.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@OptIn(ExperimentalUnsignedTypes::class)
class ChannelCachedMediaIdentityTest {
    private val movie = CollectionMediaId("movie", CH_MEDIA)
    private val episode = CollectionMediaId("episode", CH_OCCURRENCE)
    private val series = CollectionMediaId("series", CH_TURN)
    private val canonical = CanonicalSeriesKey("tmdb", 999)
    private val movies = LibraryInfo(CH_CHANNEL, "Movies", LibraryKind.Movies)
    private val shows = LibraryInfo(CH_SOURCE, "Series", LibraryKind.Series)

    private fun state(): Pair<ChannelBinding, LibraryRepositoryState> {
        val original = channelBinding()
        val scope = verifiedTestScope(original.origin, original.route.identity.accountId, listOf(movies.id, shows.id))
        val binding = original.copy(route = original.route.copy(grantKey = scope.authorizationKey!!,
            epoch = scope.authorizationEpoch, permittedLibraries = setOf(movies.id, shows.id)))
        return binding to LibraryRepositoryState(scope = scope, libraries = listOf(movies, shows),
            movieLibraries = listOf(CachedMovieLibrary(movies, movieCache())),
            seriesLibraries = listOf(CachedSeriesLibrary(shows, seriesCache())))
    }

    @Test fun indexedFlatBuffersSupplyMovieSeriesAndCanonicalEpisodeFacts() {
        val (binding, state) = state()
        assertEquals(ChannelMediaIdentity(null, null, null, CH_OPERATION), channelMediaIdentity(binding, movie, null, null) { state })
        assertEquals(ChannelMediaIdentity("Distant City", null, null, CH_VIEWING), channelMediaIdentity(binding, series, null, null) { state })
        val expected = ChannelMediaIdentity("Distant City", 2, 4, CH_VIEWING)
        assertEquals(expected, channelMediaIdentity(binding, episode, canonical, null) { state })
        assertEquals(expected, channelMediaIdentity(binding, episode, null, null) { state })
        assertNull(channelMediaIdentity(binding, episode, canonical.copy(series_id = 998), null) { state })
        assertNull(channelMediaIdentity(binding, episode, canonical.copy(provider = "other"), null) { state })
        assertNull(channelMediaIdentity(binding, movie, canonical, null) { state })
        assertNull(channelMediaIdentity(binding, series, canonical, null) { state })
    }

    @Test fun programmeFactsSkipTheCacheSupplierAndRetainCanonicalRejection() {
        val (binding, state) = state()
        val detail = DetailCache.resolve(state, MediaRouteArgs(BrowseMediaType.Episode, episode.id, shows.id, BrowseSourceSurface.LibraryGrid))
        assertEquals(ChannelMediaIdentity("Distant City", 2, 4, CH_VIEWING),
            channelMediaIdentity(binding, episode, canonical, detail) { error("Programme hit must not consult cache") })
        assertNull(channelMediaIdentity(binding, episode, canonical.copy(series_id = 998), detail) { error("Rejected programme must not fall back") })
    }

    @Test fun identityDoesNotReadParentCreditsEpisodeCreditsOrSiblingDetails() {
        val (binding, initial) = state()
        for (trap in listOf("parent", "episode", "sibling")) {
            val state = initial.copy(seriesLibraries = listOf(CachedSeriesLibrary(shows, seriesCache(trap = trap))))
            assertEquals(trap, ChannelMediaIdentity("Distant City", 2, 4, CH_VIEWING),
                channelMediaIdentity(binding, episode, canonical, null) { state })
            // Each fixture has an unreadable optional credit entry. Full detail hydration trips
            // it, making this a guard against reinstating DetailCache.resolve, not a timing test.
            assertTrue("Full detail hydration must encounter the $trap sentinel", runCatching {
                DetailCache.resolve(state, MediaRouteArgs(BrowseMediaType.Episode, episode.id, shows.id, BrowseSourceSurface.LibraryGrid))
            }.isFailure)
        }
    }

    @Test fun replacementSnapshotsAndAuthorityChangesCannotReuseOldFacts() {
        val (binding, initial) = state()
        var snapshot = initial
        fun read() = channelMediaIdentity(binding, episode, canonical, null) { snapshot }
        assertEquals("Distant City", read()?.seriesTitle)
        snapshot = initial.copy(seriesLibraries = listOf(CachedSeriesLibrary(shows, seriesCache(title = "Replacement", poster = CH_OPERATION))))
        assertEquals(ChannelMediaIdentity("Replacement", 2, 4, CH_OPERATION), read())
        snapshot = snapshot.copy(seriesLibraries = emptyList())
        assertNull(read())
        snapshot = initial
        val stale = binding.copy(route = binding.route.copy(epoch = binding.route.epoch + 1))
        assertNull(channelMediaIdentity(stale, episode, canonical, null) { snapshot })
        val wrongGrant = binding.copy(route = binding.route.copy(grantKey = "another-grant"))
        assertNull(channelMediaIdentity(wrongGrant, episode, canonical, null) { snapshot })
        ContentAccessAuthority.lapse()
        assertNull(read())
    }

    @Test fun inaccessibleLibrariesAndMismatchedPayloadOwnersCannotLeakIdentityOrParentArt() {
        val (binding, state) = state()
        val restricted = binding.copy(route = binding.route.copy(permittedLibraries = setOf(movies.id)))
        assertNull(channelMediaIdentity(restricted, episode, canonical, null) { state })
        assertNull(channelMediaIdentity(restricted, series, null, null) { state })
        val mismatched = state.copy(seriesLibraries = listOf(CachedSeriesLibrary(shows, seriesCache(episodeOwner = movies.id))))
        assertNull(channelMediaIdentity(binding, episode, canonical, null) { mismatched })
        val parentFromOtherLibrary = state.copy(seriesLibraries = listOf(CachedSeriesLibrary(shows, seriesCache(parentOwner = movies.id))))
        assertEquals(ChannelMediaIdentity(null, 2, 4, null), channelMediaIdentity(binding, episode, canonical, null) { parentFromOtherLibrary })
        val movieFromOtherLibrary = state.copy(movieLibraries = listOf(CachedMovieLibrary(movies, movieCache(owner = shows.id))))
        assertNull(channelMediaIdentity(binding, movie, null, null) { movieFromOtherLibrary })
    }

    private fun movieCache(owner: String = movies.id): MovieLibraryAccessor {
        val b = FlatBufferBuilder(256)
        EnhancedMovieDetails.startEnhancedMovieDetails(b)
        EnhancedMovieDetails.addPrimaryPosterIid(b, UUID.fromString(CH_OPERATION).toFlatBufferUuid(b))
        val details = EnhancedMovieDetails.endEnhancedMovieDetails(b)
        val title = b.createString("A Movie")
        MovieReference.startMovieReference(b); MovieReference.addTitle(b, title); MovieReference.addDetails(b, details)
        MovieReference.addLibraryId(b, UUID.fromString(owner).toFlatBufferUuid(b)); MovieReference.addId(b, UUID.fromString(movie.id).toFlatBufferUuid(b))
        val row = Media.createMedia(b, MediaVariant.MovieReference, MovieReference.endMovieReference(b))
        val rows = MediaBatchData.createItemsVector(b, intArrayOf(row))
        b.finish(MediaBatchData.createMediaBatchData(b, 0u, 1uL, rows))
        return MovieLibraryAccessor(LibraryFlatBuffers.parseMoviePayload(ByteBuffer.wrap(b.sizedByteArray()), 0).getOrThrow())
    }

    private fun seriesCache(title: String = "Distant City", poster: String = CH_VIEWING, trap: String? = null,
        episodeOwner: String = shows.id, parentOwner: String = shows.id): SeriesLibraryAccessor {
        val b = FlatBufferBuilder(1024)
        val poisonedVectors = mutableListOf<Int>()
        val castName = b.createString("Actor")
        CastCredit.startCastCredit(b); CastCredit.addName(b, castName)
        val cast = EnhancedSeriesDetails.createCastVector(b, intArrayOf(CastCredit.endCastCredit(b)))
        if (trap == "parent") poisonedVectors += cast
        EnhancedSeriesDetails.startEnhancedSeriesDetails(b); EnhancedSeriesDetails.addCast(b, cast)
        EnhancedSeriesDetails.addPrimaryPosterIid(b, UUID.fromString(poster).toFlatBufferUuid(b))
        val details = EnhancedSeriesDetails.endEnhancedSeriesDetails(b)
        val text = b.createString(title)
        SeriesReference.startSeriesReference(b); SeriesReference.addTitle(b, text); SeriesReference.addDetails(b, details)
        SeriesReference.addLibraryId(b, UUID.fromString(parentOwner).toFlatBufferUuid(b)); SeriesReference.addId(b, UUID.fromString(series.id).toFlatBufferUuid(b))
        val parent = Media.createMedia(b, MediaVariant.SeriesReference, SeriesReference.endSeriesReference(b))
        fun episodeRow(id: String, number: Int, poisoned: Boolean): Int {
            val name = b.createString("Writer")
            CrewCredit.startCrewCredit(b); CrewCredit.addName(b, name)
            val crew = EpisodeDetails.createCrewVector(b, intArrayOf(CrewCredit.endCrewCredit(b)))
            if (poisoned) poisonedVectors += crew
            EpisodeDetails.startEpisodeDetails(b); EpisodeDetails.addCrew(b, crew)
            val episodeDetails = EpisodeDetails.endEpisodeDetails(b)
            EpisodeReference.startEpisodeReference(b); EpisodeReference.addDetails(b, episodeDetails)
            EpisodeReference.addLibraryId(b, UUID.fromString(episodeOwner).toFlatBufferUuid(b)); EpisodeReference.addId(b, UUID.fromString(id).toFlatBufferUuid(b))
            EpisodeReference.addSeriesId(b, UUID.fromString(series.id).toFlatBufferUuid(b)); EpisodeReference.addSeasonId(b, UUID.fromString(CH_SESSION).toFlatBufferUuid(b))
            EpisodeReference.addTmdbSeriesId(b, 999uL); EpisodeReference.addSeasonNumber(b, 2.toUShort()); EpisodeReference.addEpisodeNumber(b, number.toUShort())
            return Media.createMedia(b, MediaVariant.EpisodeReference, EpisodeReference.endEpisodeReference(b))
        }
        val current = episodeRow(episode.id, 4, trap == "episode")
        val sibling = episodeRow(CH_DEVICE, 5, trap == "sibling")
        val rows = SeriesBundleData.createItemsVector(b, intArrayOf(parent, current, sibling))
        SeriesBundleData.startSeriesBundleData(b); SeriesBundleData.addVersion(b, 1uL); SeriesBundleData.addItems(b, rows)
        SeriesBundleData.addSeriesId(b, UUID.fromString(series.id).toFlatBufferUuid(b)); b.finish(SeriesBundleData.endSeriesBundleData(b))
        val bytes = b.sizedByteArray()
        // Keep all identity fields valid while making dereferencing this unrelated credit fail.
        val buffer = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        poisonedVectors.forEach { vector -> buffer.putInt(bytes.size - vector + 4, Int.MAX_VALUE) }
        return SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(buffer, series.id).getOrThrow())
    }
}
