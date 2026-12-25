package com.ferrex.android.core.detail

import android.graphics.BitmapFactory
import android.graphics.drawable.BitmapDrawable
import coil.ImageLoader
import coil.decode.DataSource
import coil.request.SuccessResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.watch.WatchEpisodeKey
import com.ferrex.android.core.watch.WatchEpisodeState
import com.ferrex.android.core.watch.WatchEpisodeStatus
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchNextEpisode
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchSeasonStatus
import com.ferrex.android.core.watch.WatchSeriesStatus
import java.io.File
import kotlinx.coroutines.Dispatchers
import org.robolectric.RuntimeEnvironment

/**
 * A movie part way through, and a series on its second season with the third episode under way, drawn with
 * the design system's own artwork.
 */
internal class SampleDetails {
    val scope = verifiedTestScope("https://tv.invalid", "11111111-1111-4111-8111-111111111111", listOf(LIBRARY))
    val loader = ImageLoader.Builder(RuntimeEnvironment.getApplication())
        .dispatcher(Dispatchers.Unconfined).interceptorDispatcher(Dispatchers.Unconfined)
        .components { add(coil.intercept.Interceptor { chain ->
            val file = File(ART, (chain.request.data as String).substringAfter("art/"))
            SuccessResult(BitmapDrawable(chain.request.context.resources, BitmapFactory.decodeFile(file.path)),
                chain.request, DataSource.MEMORY)
        }) }.build()

    val poster = key("poster", BrowseImageCategory.Poster)
    val backdrop = key("backdrop", BrowseImageCategory.Backdrop)
    val still = key("still", BrowseImageCategory.Episode)
    val art = mapOf(poster to "poster.jpg", backdrop to "backdrop.jpg", still to "backdrop.jpg").mapValues { (key, file) ->
        ImageResolution.Ready(key, "https://tv.invalid/art/$file", "art") }

    fun series(): DetailLoadResult {
        val seasons = listOf(1 to 8, 2 to 8, 3 to 8, 0 to 2).map { (number, count) ->
            SeasonDetail(season(number), number, if (number == 0) "Specials" else "Season $number", null, "${2022 + number}-09-21",
                count, 48, DetailImageSet(poster = poster)) }
        val episodes = seasons.associate { season -> season.seasonNumber to (1..season.episodeCount!!).map { number ->
            episode(season.seasonNumber, number) } }
        return DetailLoadResult.Series(route(BrowseMediaType.Series, SERIES),
            SeriesBundleDetail(show(), seasons, episodes, EpisodesAvailability.Available(26)))
    }

    fun episodePage() = DetailLoadResult.Episode(route(BrowseMediaType.Episode, episodeId(2, 3)), episode(2, 3), show(),
        (1..8).map { episode(2, it) })

    fun show() = SeriesDetail(id = SERIES, libraryId = LIBRARY, title = "Signal Grove",
        overview = "An anthology about musicians decoding a century-old broadcast from the woods. Each season follows a new " +
            "ensemble as the set lists they recover turn into a map of hidden transmitters, and the people who built them.",
        firstAirDate = "2023-09-21", lastAirDate = "2025-11-09", availableSeasons = 3, availableEpisodes = 24, numberOfSeasons = 3,
        numberOfEpisodes = 24, voteAverage = 8.1f, voteCount = 840, contentRating = "TV-14", genres = listOf("Mystery", "Drama"),
        tagline = "Every chorus hides a coordinate.", status = "Returning Series", inProduction = true, tmdbId = SHOW,
        images = DetailImageSet(poster = poster, backdrop = backdrop), cast = cast())

    fun movie() = DetailLoadResult.Movie(route(BrowseMediaType.Movie, MOVIE), MovieDetail(id = MOVIE, libraryId = LIBRARY,
        title = "Aurora Transit", overview = "A maintenance pilot crosses a neon shipping lane to bring a stranded crew home. " +
            "With the lane closing behind her, every signal she answers costs the fuel she needs for the way back.",
        releaseDate = "2024-02-14", runtimeMinutes = 121, voteAverage = 8.4f, voteCount = 1200, contentRating = "PG-13",
        genres = listOf("Science Fiction"), tagline = "The lane is closing.", status = "Released", tmdbId = 7, fileId = "file",
        fileName = "aurora.mkv", images = DetailImageSet(poster = poster, backdrop = backdrop), cast = cast()))

    fun episode(season: Int, number: Int) = EpisodeDetail(id = episodeId(season, number), libraryId = LIBRARY, seriesId = SERIES,
        seasonNumber = season, episodeNumber = number, title = "The Broadcast Cipher, Part $number",
        overview = "The ensemble follows clue $number through archival audio, rehearsal notes and a moonlit transmitter room.",
        airDate = "2024-09-${10 + number}", runtimeMinutes = 48, tmdbSeriesId = SHOW, fileId = "file-$season-$number",
        fileName = "e.mkv", images = DetailImageSet(still = still), seasonId = season(season))

    fun cast() = listOf("Mara Vale" to "Transit pilot", "Jonas Reed" to "Harbor engineer", "Ilya Stone" to "Cartographer",
        "Ren Park" to "Archivist", "Sofia Hale" to "Medic", "Tomas Venn" to "Station keeper", "Nadia Cross" to "Analyst",
        "Eli North" to "Courier").mapIndexed { index, (name, role) -> DetailCastCredit(null, "person-$index", null, null, name, null,
        role, index, null, "Acting") }

    fun watching(): WatchRepositoryState {
        fun season(number: Int, watched: Int, inProgress: Int, total: Int) = number to WatchSeasonStatus(number, total, watched,
            inProgress, watched == total, (1..total).associateWith { episode -> when {
                episode <= watched -> WatchEpisodeStatus(WatchEpisodeState.Completed)
                episode <= watched + inProgress -> WatchEpisodeStatus(WatchEpisodeState.InProgress, .38f)
                else -> WatchEpisodeStatus(WatchEpisodeState.Unwatched) } })
        val next = WatchNextEpisode(WatchEpisodeKey(SHOW, 2, 3), episodeId(2, 3), "resume_in_progress")
        return WatchRepositoryState(
            media = mapOf(
                episodeId(2, 3) to WatchMediaProgress(episodeId(2, 3), positionSeconds = 1104.0, durationSeconds = 2880.0),
                MOVIE to WatchMediaProgress(MOVIE, positionSeconds = 2520.0, durationSeconds = 7260.0)),
            series = mapOf(SHOW to WatchSeriesStatus(SHOW, 26, 10, 1,
                mapOf(season(1, 8, 0, 8), season(2, 2, 1, 8), season(3, 0, 0, 8), season(0, 0, 0, 2)), next)))
    }

    fun route(type: BrowseMediaType, id: String) = MediaRouteArgs(mediaType = type, mediaId = id, libraryId = LIBRARY,
        sourceSurface = BrowseSourceSurface.LibraryGrid)
    fun key(id: String, category: BrowseImageCategory) = ImageRequestKey(id, category)
    fun season(number: Int) = "33333333-3333-4333-8333-00000000000$number"
    fun episodeId(season: Int, number: Int) = "44444444-4444-4444-8444-0000000000$season$number"

    companion object {
        const val LIBRARY = "22222222-2222-4222-8222-222222222222"
        const val SERIES = "55555555-5555-4555-8555-555555555555"
        const val MOVIE = "66666666-6666-4666-8666-666666666666"
        const val SHOW = 91_000L
        private val ART = File("../../../design/assets/curated-cinema-001/stalker")
    }
}
