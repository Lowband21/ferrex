package com.ferrex.android.ui.player.cut

import com.ferrex.android.core.playback.cut.CutEnding
import com.ferrex.android.core.playback.cut.CutMoment
import com.ferrex.android.core.playback.cut.EpisodePlace
import com.ferrex.android.core.playback.cut.Following
import com.ferrex.android.ui.player.storyTime

/**
 * What a cut says. Of an episode that nobody here has seen it says the number and nothing else: no name, no plot and no
 * picture gets through before Play.
 */
internal class CutWords(private val ending: CutEnding) {
    private val about = ending.about
    private val next = ending.next
    private val seasonChanges = next != null && about.place?.season != next.place.season

    /** In a sentence. */
    private fun inWords(place: EpisodePlace) = when {
        place.special -> "special ${place.episode}"
        seasonChanges -> "S${place.season} E${place.episode}"
        else -> "episode ${place.episode}"
    }

    private fun name(place: EpisodePlace, inSeason: String) = if (place.special) "Special ${place.episode}" else inSeason

    /** Stands in for the picture that is not there. */
    val card = next?.place?.let { name(it, if (seasonChanges) "Season ${it.season} · Episode ${it.episode}" else "Episode ${it.episode}") }.orEmpty()
    val play = "Play next episode"
    /** Where no card says which one. */
    val playNumber = next?.let { "Play ${inWords(it.place)}" }.orEmpty()
    val resume = next?.let { "Resume ${inWords(it.place)}" }.orEmpty()
    fun held(atMs: Long) = "Paused at ${storyTime(atMs)}"
    val opening = next?.let { "Opening ${inWords(it.place)}…" } ?: "Opening ${about.title}".trim() + "…"

    /** Why nobody goes on by themselves here, or what is missing in between. */
    val beforePlaying: String = when {
        next == null -> ""
        next.gap != null -> next.gap.let {
            if (it.first == it.last) "Episode ${it.first} isn’t here" else "Episodes ${it.first}–${it.last} aren’t here"
        }
        next.shared != null -> next.shared.let { if (it.first == it.last) "Episode ${it.first} was in the same file" else "Episodes ${it.first}–${it.last} were in the same file" }
        next.waits -> "This order pauses here"
        about.place != null && !about.place.special && next.place.season > about.place.season -> "Next season"
        else -> about.series.orEmpty()
    }

    val back = about.place?.let { "Back to ${inWords(it)}’s ending" } ?: "Back to the ending"
    val pause = next?.let { "Pause ${inWords(it.place)} here" }.orEmpty()

    /** Above the title, where nothing follows. Only what is certain. */
    val context: String = listOfNotNull(about.series, about.place?.let { name(it, "S${it.season} E${it.episode}") },
        (about.following as? Following.Last)?.let { if (it.finale) "Series finale" else if (it.certain) "Caught up" else null }).joinToString(" · ")
    val title = about.title

    /** Where nobody could say what follows. Empty elsewhere. */
    fun lookup(running: Boolean) = if (!ending.lost) "" else if (running) "Checking for the next episode…" else "Couldn’t load the next episode"

    fun replay(moment: CutMoment) = if (moment === ending.moments.lastOrNull()) "Replay ending" else "Replay moment"
    fun seconds(moment: CutMoment) = "${moment.lengthMs / 1_000} s"

    /** Below the picture. A narrow screen has no room for [withTitle]. */
    fun origin(moment: CutMoment, withTitle: Boolean) = listOfNotNull(about.place?.let { name(it, "E${it.episode}") },
        about.title.takeIf { it.isNotEmpty() && (withTitle || about.place == null) }, storyTime(moment.atMs)).joinToString(" · ")

    /** For whoever hears the screen. */
    fun describe(moment: CutMoment) = listOf("Replay ${moment.lengthMs / 1_000} seconds from ${storyTime(moment.atMs)}.",
        listOfNotNull(about.place?.let { name(it, "Episode ${it.episode}") }, about.title.takeIf { it.isNotEmpty() }).joinToString(", ")).joinToString(" ").trim()
    val finished = if (about.title.isEmpty()) "Finished." else "${about.title} finished."
}
