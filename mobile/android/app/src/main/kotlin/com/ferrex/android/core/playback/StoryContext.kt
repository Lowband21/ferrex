package com.ferrex.android.core.playback

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

// Control characters and bidi overrides can visually change neighboring labels.
internal fun String.safeStoryText() = isNotBlank() && none {
    it.isISOControl() || it in '\u2028'..'\u202e' || it in '\u2066'..'\u2069'
}

private const val SEARCH_EARLIER = "No usable text subtitles here. Type a name to search earlier scenes."
private val missingText = setOf("no_track", "unsupported", "restricted", "disabled")
// Let the serialization plugin generate a visible StoryContext companion.
private val knownDialogue = missingText + setOf("no_coverage", "available", "no_lines")
private val storyWord = Regex("""[\p{L}\p{N}]+""")
private fun String.storyWords() = storyWord.findAll(this).joinToString(" ", " ", " ") { it.value.lowercase() }

private fun numbers(season: Int?, episode: Int?) = season == null && episode == null ||
    season != null && episode != null && season in 0..32_767 && episode in 0..32_767

// No generated toString. Quotes and suggested phrases stay out of diagnostics.
@Serializable
internal class StoryQuote(
    @SerialName("source_ms") val source: Long,
    val text: String,
    val season: Int? = null,
    val episode: Int? = null,
) {
    fun valid() = source in 0..604_800_000 && numbers(season, episode) &&
        text.encodeToByteArray().size <= 384 && text.codePointCount(0, text.length) <= 120 && text.safeStoryText()
}

@Serializable
internal class StoryContext(
    private val season: Int? = null,
    private val episode: Int? = null,
    private val dialogue: String,
    val line: StoryQuote? = null,
    val earlier: StoryQuote? = null,
    val authored: Boolean,
    private val callback: String? = null,
    private val recap: String? = null,
    private val thread: String? = null,
    @SerialName("can_search") private val canSearch: Boolean,
    val suggestions: ThreadList? = null,
    val threads: ThreadList,
    @SerialName("recent_ms") val recent: Long,
    @SerialName("can_include_earlier") val canIncludeEarlier: Boolean,
    @SerialName("can_recap_movie") val canRecapMovie: Boolean = false,
    @SerialName("includes_earlier") val includesEarlier: Boolean,
    @SerialName("earlier_unavailable") val earlierUnavailable: Boolean = false,
    @SerialName("pause_thread") private val pauseThread: Int? = null,
) {
    fun valid(position: Long, requested: Boolean, full: Boolean): Boolean {
        fun current(quote: StoryQuote) = quote.season == season && quote.episode == episode &&
            quote.source < position
        fun prior(quote: StoryQuote) = season != null && episode != null && quote.season != null &&
            quote.episode != null && (quote.season < season || quote.season == season && quote.episode < episode)
        return numbers(season, episode) &&
            (recent == 0L || recent in 1_000..12_000 && recent <= position) &&
            (!canIncludeEarlier || full && (season ?: 0) > 0 && (episode ?: 0) > 0) &&
            (!canRecapMovie || full && season == null && position >= 1_000) &&
            (!includesEarlier || requested && canIncludeEarlier) &&
            (line == null || line.valid() && current(line)) &&
            (earlier == null || callback == null && earlier.valid() && (current(earlier) || prior(earlier))) &&
            (!authored || callback == null) && threads.checked(0..6) != null &&
            (suggestions == null || callback == "no_match" && suggestions.checked(1..3) != null)
    }

    // Without an explicit server hint the results belong in the manual
    // menu. The hint must still name a phrase inside both quoted lines.
    val pausePhrase: String? get() {
        val shared = threads.phrases.getOrNull(pauseThread ?: return null) ?: return null
        if (!canSearch || authored || includesEarlier || earlierUnavailable || !connection ||
            dialogue != "available" || suggestions != null || line == null || earlier == null ||
            earlier.episode == null || line.episode == null ||
            earlier.season == line.season && earlier.episode == line.episode) return null
        val words = shared.storyWords()
        return shared.takeIf {
            ' ' in words.trim() && words in earlier.text.storyWords() && words in line.text.storyWords()
        }
    }

    fun pauseAction(canManage: Boolean, expanded: Boolean): StoryShortcut? = when {
        authored -> StoryShortcut.Callback
        expanded || includesEarlier || retry -> null
        pausePhrase != null -> StoryShortcut.Callback
        !canManage || recent != 0L || recap != "no_coverage" -> null
        canIncludeEarlier -> StoryShortcut.Earlier
        canRecapMovie -> StoryShortcut.Movie
        else -> null
    }

    val retry get() = dialogue == "unavailable" || earlierUnavailable
    val hasRecap get() = recap == null
    val connection get() = callback == null
    // With no current cue, a separate "In scenes you’ve seen" heading can
    // introduce a genuine repeated phrase without implying a connection.
    val recurring: String? get() = if (line == null && earlier == null && !authored &&
        suggestions == null && callback != null && canSearch) threads.phrases.firstOrNull() else null

    // Where a line is displayed, require an explicit alternative or whole
    // adjacent words from one quoted line. The complete list is in Browse.
    val phrase: String? get() {
        if (!canSearch) return null
        suggestions?.phrases?.firstOrNull()?.let { return it }
        recurring?.let { return it }
        pausePhrase?.let { return it }
        if (threads.phrases.isEmpty()) return null
        val quotes = listOfNotNull(line, earlier).map { it.text.storyWords() }
        return threads.phrases.firstOrNull { phrase ->
            val words = phrase.storyWords()
            words.isNotBlank() && quotes.any { words in it }
        }
    }
    val replayLabel: String get() {
        val seconds = (recent + 500) / 1_000
        return when (seconds) {
            0L -> "Replay last few seconds"
            1L -> "Replay last second"
            else -> "Replay last $seconds seconds"
        }
    }

    private val needHistory get() = when {
        canIncludeEarlier && !includesEarlier -> "Include earlier episodes you’ve seen, or watch a few seconds with Story on."
        canRecapMovie -> "Seen the start? Confirm it for a one-time recap or watch a few seconds here."
        else -> "Watch a few seconds with Story on. Skipping ahead doesn’t count."
    }

    private val earlierSearch get() = line == null && canSearch && dialogue in missingText

    private val needDialogue get() = when (dialogue) {
        "no_coverage" -> needHistory
        "no_track" -> "No embedded subtitles. Separate subtitle files need to be indexed on the server."
        "unsupported" -> "Story needs timed text. Try a version with text subtitles."
        "disabled" -> "Ask your server admin to enable subtitle reading for Story."
        "restricted" -> "Story can’t read this track. Try a different subtitle language."
        "no_lines" -> "No lines here yet. Try after a line of dialogue."
        else -> "Pause within 15 seconds of a line, after it finishes."
    }

    private fun miss(reason: String?, mode: StoryMode) = when (reason) {
        "no_coverage" -> needHistory
        "no_dialogue" -> if (earlierSearch) SEARCH_EARLIER else needDialogue
        "no_recent_line" -> when {
            earlierSearch -> SEARCH_EARLIER
            dialogue in missingText || dialogue == "no_coverage" || dialogue == "no_lines" -> needDialogue
            else -> "Pause within 15 seconds of a line, after it finishes."
        }
        "no_match" -> when {
            mode == StoryMode.Recap -> "Play more of this video with Story on to build a recap."
            earlierUnavailable -> null
            mode == StoryMode.Thread -> "No earlier match for this line. Type a name or phrase to search."
            else -> "No earlier match for this line. Try after a familiar name or phrase."
        }
        else -> null
    }

    val searchReason get() = if (!canSearch && dialogue in knownDialogue && !retry) needDialogue else null
    val browseReason get() = when {
        retry || dialogue !in knownDialogue -> null
        searchReason != null -> searchReason
        threads.phrases.isNotEmpty() -> null
        else -> "Listen for a phrase that recurs in separate scenes, or type one below."
    }

    // Failed or unfamiliar replies are not proof that an action cannot work.
    fun reason(mode: StoryMode, query: String = ""): String? = when {
        mode == StoryMode.Recent && recent == 0L -> "Play a few seconds without seeking, then pause."
        mode == StoryMode.Recap -> miss(recap, mode)
        dialogue !in knownDialogue -> null
        mode == StoryMode.Callback && suggestions == null -> miss(callback, mode)
        mode == StoryMode.Thread && earlierUnavailable && (query.isNotBlank() || thread == "no_match") -> null
        mode == StoryMode.Thread && !canSearch -> needDialogue
        mode == StoryMode.Thread && query.isBlank() -> miss(thread, mode)
        else -> null
    }

    fun guidance(includingEarlier: Boolean): String = when {
        earlierUnavailable -> "Some earlier scenes couldn’t be checked. Type a name or check again."
        retry -> "Couldn’t check the dialogue. You can still try an action."
        includesEarlier && earlierSearch -> "No text subtitles here. Type a name from an earlier episode, included for this visit only."
        includesEarlier -> "Earlier episodes included for this visit only. Your history is unchanged."
        includingEarlier -> "No extra scenes were available. Using what you watched here."
        authored || earlier != null -> "An earlier scene connects to this moment. Choose Show me why."
        recap == "no_coverage" -> needHistory
        suggestions != null -> "Choose a clue to explore what was said before."
        dialogue == "no_coverage" && hasRecap -> if (canSearch) "Catch up from earlier episodes or type a name to search them."
            else "Catch up from earlier episodes. Watch a few seconds here to replay this one."
        earlierSearch -> SEARCH_EARLIER
        line == null && dialogue == "no_track" -> "No embedded subtitles here. Replays and recaps still work."
        line == null && dialogue == "available" && canSearch -> "Type a name or pause just after a spoken line."
        line == null && dialogue in knownDialogue -> needDialogue
        callback != null && canSearch -> "No earlier match for this line. Try a name or phrase."
        else -> "Revisit a scene, then return to this moment."
    }
}
