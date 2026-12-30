package com.ferrex.android.core.playback.cut

import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.QueueSeriesReturn

/** Where an episode stands in its series. That much can be said of one that nobody here has seen yet. */
internal data class EpisodePlace(val season: Int, val episode: Int) {
    /** Outside the seasons. The order of a viewer's own can still have a place for it. */
    val special get() = season == 0
}

/** What comes after a title, as far as its queue knows. */
internal sealed interface Following {
    /** There is no series here. */
    data object Nothing : Following

    /** The queue has no answer, or none that is up to date. Nothing on the screen may sound as if it had one. */
    data object Unknown : Following

    /**
     * The list ends here. [certain]: and nothing is missing from it, so whoever has seen this has seen all there is.
     * [finale]: and all there will be.
     */
    data class Last(val finale: Boolean = false, val certain: Boolean = true) : Following

    /**
     * [waits]: the order of the series does not run on by itself here. [gap]: the numbers in between that are not here.
     * [shared]: those that were in the file that has just ended.
     */
    data class Episode(val route: PlaybackRouteContract, val place: EpisodePlace, val waits: Boolean = false,
        val gap: IntRange? = null, val shared: IntRange? = null) : Following
}

/** A title at its end, as its own queue describes it. */
internal data class EndedTitle(
    /** Empty where nothing here knows it. */
    val title: String,
    val series: String? = null,
    val place: EpisodePlace? = null,
    val following: Following = Following.Nothing,
    /** Where the queue would have taken the viewer by itself. */
    val returnTarget: QueueSeriesReturn? = null,
)

/** The episodes that are missing between two that follow each other. An order can also have one of [here] in another place. */
internal fun gapBetween(before: EpisodePlace?, next: EpisodePlace, here: Collection<EpisodePlace> = emptyList()): IntRange? {
    if (before == null || before.season != next.season || next.special) return null
    val between = before.episode + 1 until next.episode
    return between.takeIf { !it.isEmpty() && here.none { place -> place.season == next.season && place.episode in between } }
}
