package com.ferrex.android.ui.broadcast

import androidx.compose.runtime.*
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.broadcast.Recording
import java.time.Instant
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

internal typealias PlayRecorded =
    suspend (item: RecordedItem, fromStart: Boolean, current: () -> Boolean) -> Boolean

// The current station is stable across pages. A time also identifies a
// gap or a group of short programmes which has no single airing ID.
internal data class GuideSelection(
    val channel: String,
    val airing: String? = null,
    val time: Long? = null,
)

internal enum class BroadcastTab(val title: String) {
    Guide("Live TV"),
    Library("Recordings"),
    Rules("Rules"),
}

internal val BroadcastAccess.tabs: List<BroadcastTab>
    get() =
        when (this) {
            BroadcastAccess.Hidden -> emptyList()
            BroadcastAccess.Recordings -> listOf(BroadcastTab.Library, BroadcastTab.Rules)
            BroadcastAccess.Live -> BroadcastTab.entries
        }

internal enum class ListFilter(val title: String) {
    Saved("Watch"),
    Upcoming("Schedule"),
    Attention("Needs attention"),
    Trash("Trash"),
    All("All activity");

    fun includes(s: String) =
        when (this) {
            All -> s != "deleted"
            Saved -> s in listOf("completed", "partial", "recording", "finalizing")
            Upcoming -> s in listOf("recording", "finalizing", "upcoming", "conflict")
            Attention -> s in listOf("partial", "failed", "conflict")
            Trash -> s == "deleted"
        }
}

internal class Playing(val target: Tune, val title: String, val ticket: ScreenTicket)

internal class Browser(
    val session: BroadcastTransport.Session,
    private val scope: CoroutineScope,
    tab: BroadcastTab,
) {
    var tab by mutableStateOf(tab)
    var access by mutableStateOf<BroadcastAccess?>(null)
        private set

    var query by mutableStateOf(GuideQuery())
    private var lineup = GuideQuery()
    var term by mutableStateOf("")
    var guide by mutableStateOf<BroadcastGuide?>(null)
    var schedule by mutableStateOf<BroadcastSchedule?>(null)
    val readOnly: Boolean
        get() = guide?.read_only == true || schedule?.read_only == true

    val planned by derivedStateOf {
        buildMap<String, Recording> {
            for (job in schedule?.recordings.orEmpty()) {
                val id = job.programme.id
                if (
                    job.status == "recording" ||
                        job.status == "finalizing" ||
                        ((job.status == "upcoming" || job.status == "conflict") && !containsKey(id))
                )
                    put(id, job)
            }
        }
    }
    var filter by mutableStateOf(ListFilter.Saved)
    var category by mutableStateOf<String?>(null)
    var station by mutableStateOf<String?>(null)
    var guideSelection by mutableStateOf<GuideSelection?>(null)

    fun details(channel: Station, programme: Airing? = null) {
        guideSelection = GuideSelection(channel.id, programme?.id)
        returnAction = null
        notice = null
        review = null
        error = null
        station = channel.id
        airing = programme?.id
    }

    var airing by mutableStateOf<String?>(null)
    var recording by mutableStateOf<String?>(null)
    var draft by mutableStateOf<RecordingDraft?>(null)
    private var original: RecordingDraft? = null
    var discarding by mutableStateOf(false)
    var expanded by mutableStateOf(false)
    var review by mutableStateOf<String?>(null)
    var shelfSelection by mutableStateOf<String?>(null)
    var returnAction by mutableStateOf<String?>(null)

    fun dismissDraft() {
        draft = null
        original = null
        discarding = false
        expanded = false
        error = null
    }

    private fun started(action: String, advanced: Boolean = false) {
        notice = null
        review = null
        error = null
        returnAction = action
        original = draft
        expanded = advanced
    }

    fun inspect(job: Recording) {
        returnAction = null
        error = null
        if (recording == null) shelfSelection = job.id
        recording = job.id
        notice = null
        review = null
    }

    var confirmation by mutableStateOf<Pair<String, JsonObject>?>(null)
    var error by mutableStateOf<String?>(null)
    var notice by mutableStateOf<String?>(null)
    // A guide poll cannot confirm a recording change. Keep its outcome
    // separate from the action so neither a failure nor recovery replaces it.
    var readError by mutableStateOf<String?>(null)
        private set

    var refreshFailed by mutableStateOf(false)
        private set

    var playing by mutableStateOf<Playing?>(null)
    var busy by mutableStateOf(false)
    var loading by mutableStateOf(false)
    private var refreshing by mutableStateOf(false)
    val showLoading
        get() = loading && !refreshing

    private var read: Job? = null
    var attached = true
    private var tuneGeneration = 0L

    fun stop(expected: Playing? = playing, problem: String? = null) {
        if (expected !== playing) return
        tuneGeneration++
        pending = null
        playing = null
        error = problem
    }

    private fun clear() {
        pending = null
        tuneGeneration++
        station = null
        airing = null
        recording = null
        dismissDraft()
        returnAction = null
        review = null
        shelfSelection = null
        confirmation = null
        error = null
        notice = null
    }

    fun select(page: BroadcastTab) {
        clear()
        guideSelection = null
        tab = page
    }

    fun showings(title: String) {
        if (busy) return
        val week = query.showings(title)
        select(BroadcastTab.Guide)
        term = week.query
        guide = null
        refresh(week)
    }

    fun back(leave: () -> Unit) {
        if (busy && draft != null) return
        tuneGeneration++
        error = null
        when {
            playing != null -> stop()
            confirmation != null -> confirmation = null
            discarding -> discarding = false
            draft != null -> {
                if (draft != original) discarding = true else dismissDraft()
            }
            recording != null -> {
                recording = null
                notice = null
                review = null
            }
            airing != null -> {
                notice = null
                review = null
                returnAction = null
                // When a programme was opened straight from the grid,
                // return to its cell. The station listing has its own Back.
                if (guideSelection?.airing == airing) station = null
                airing = null
            }
            station != null -> {
                station = null
                notice = null
                review = null
                returnAction = null
            }
            else -> leave()
        }
    }

    fun refresh(q: GuideQuery = query, automatic: Boolean = false, follow: GuideSelection? = null) {
        if (busy || (follow != null && loading && !refreshing)) return
        read?.cancel()
        if (!automatic) readError = null
        // Keep the rightmost tile active until a new page is available.
        if (q != query && follow == null) {
            guideSelection = null
            guide = null
            query = q
        }
        refreshing = automatic
        loading = true
        read = scope.launch {
            try {
                val response = session.guide(q)
                if (!isActive || !attached) return@launch
                access = response.access
                if (follow != null) {
                    if (
                        tab != BroadcastTab.Guide ||
                            station != null ||
                            draft != null ||
                            playing != null
                    )
                        return@launch
                    if (response.channels.none { it.id == follow.channel }) {
                        readError = "The channel lineup changed. Refresh the guide and try again."
                        return@launch
                    }
                    guideSelection = follow
                    query = q
                }
                lineup = q
                guide = response
                val updated = if (response.hasRecorder) session.schedule() else null
                if (!isActive || !attached) return@launch
                schedule = updated
                refreshFailed = false
                readError = null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (!isActive || !attached) return@launch
                refreshFailed = true
                val denied = (e as? BroadcastFailure)?.status in setOf(401, 403, 404)
                if (denied) access = BroadcastAccess.Hidden
                if (!automatic || denied) readError = e.liveReason()
            } finally {
                if (isActive) loading = false
            }
        }
    }

    private fun act(action: suspend () -> Unit) {
        if (busy) return
        read?.cancel()
        loading = false
        error = null
        notice = null
        review = null
        busy = true
        scope.launch {
            try {
                action()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.liveReason()
            } finally {
                busy = false
            }
        }
    }

    fun send(body: JsonObject) {
        if (readOnly) return
        confirmation = null
        act {
            val answer = session.command(body)
            if (!attached || !session.current()) return@act
            schedule = answer
            dismissDraft()
            review = null
            when (body["op"]?.jsonPrimitive?.content) {
                "schedule",
                "revise" -> {
                    val rule = answer.saved_rule
                    val jobs =
                        answer.recordings.filter {
                            it.rule == rule &&
                                it.status in
                                    setOf("upcoming", "recording", "conflict", "finalizing")
                        }
                    val attention = jobs.find { it.status == "conflict" || it.problem != null }
                    val issue = answer.rules.find { it.id == rule }?.problem
                    review = attention?.id
                    val next = jobs.firstOrNull()
                    notice =
                        when {
                            attention != null ->
                                "Check " +
                                    attention.programme.title +
                                    " · " +
                                    (attention.problem ?: "Tuner conflict")
                            issue != null -> issue
                            next != null ->
                                (if (next.status == "recording") "Recording now" else "Scheduled") +
                                    " · " +
                                    next.programme.title +
                                    " · " +
                                    clock(next.start) +
                                    if (jobs.size > 1) " · " + (jobs.size - 1) + " more" else ""
                            answer.rules.any { it.id == rule && it.kind == "series" } ->
                                "Series saved. Waiting for a matching episode."
                            else -> "Recording settings saved."
                        }
                }
                "preference" -> {
                    select(BroadcastTab.Guide)
                    guide = session.guide(query)
                    lineup = query
                }
                "delete" -> {
                    select(BroadcastTab.Library)
                    notice = "Moved to trash. Restore it there before expiry."
                }
                "restore" -> {
                    select(BroadcastTab.Library)
                    filter = ListFilter.Saved
                }
                "cancel_rule" -> select(BroadcastTab.Rules)
                "record_instead" -> notice = "Scheduled. Only the other airing was skipped."
                "retain" -> notice = "Added to library. Watch history is unchanged."
                "protect" ->
                    notice =
                        if (body["protected"]?.jsonPrimitive?.booleanOrNull == true)
                            "Protected from automatic cleanup."
                        else "Automatic retention applies again."
                else -> notice = "Recording updated."
            }
        }
    }

    fun open(target: Tune, title: String) {
        if (busy) return
        val attempt = ++tuneGeneration
        notice = null
        review = null
        act { install(target, title, attempt) }
    }

    private suspend fun install(target: Tune, title: String, attempt: Long): Boolean {
        if (!attached || attempt != tuneGeneration || !session.current()) return false
        val screen = session.open(target)
        if (attached && attempt == tuneGeneration && session.current()) {
            playing = Playing(target, title, screen)
            return true
        }
        session.close(screen)
        return false
    }

    fun watch(item: RecordedItem, play: PlayRecorded, fromStart: Boolean = false) {
        val origin = recording
        val attempt = ++tuneGeneration
        act {
            if (
                !play(item, fromStart) {
                    attached &&
                        session.current() &&
                        attempt == tuneGeneration &&
                        recording == origin
                } && attempt == tuneGeneration
            ) {
                error = "This edition is unavailable. Refresh the library and try again."
            }
        }
    }

    private class Choice(val page: GuideQuery, val index: Int)

    private var pending by mutableStateOf<Choice?>(null)
    val tuning: String?
        get() {
            val choice = pending ?: return null
            val row = if (choice.page == lineup) guide?.channels?.getOrNull(choice.index) else null
            return row?.label
                ?: "Channel " + (choice.page.offset + choice.index + 1) + " in this list"
        }

    fun switch(n: Int) {
        val selected = pending
        if (busy && selected == null) return
        val current = guide ?: return
        val row =
            selected?.index ?: current.channels.indexOfFirst { it.id == playing?.target?.channel }
        val (page, index) = (selected?.page ?: lineup).adjacent(row, n, current.total) ?: return
        val choice = Choice(page, index)
        pending = choice
        if (!busy) settle(choice)
    }

    // Repeated remote presses change the displayed choice immediately, but
    // only the last choice opens a receiver. Keep server requests serialized.
    private fun settle(choice: Choice) {
        scope.launch {
            delay(280)
            if (pending !== choice || !attached || playing == null) return@launch
            val current = guide ?: return@launch
            val attempt = ++tuneGeneration
            act {
                try {
                    val next = if (choice.page == lineup) current else session.guide(choice.page)
                    if (pending !== choice || attempt != tuneGeneration || !attached) return@act
                    val ch = next.channels.getOrNull(choice.index)
                    if (ch == null) {
                        error = "The guide changed. Refresh and try again."
                        return@act
                    }
                    if (ch.id == playing?.target?.channel) return@act
                    if (install(Tune(channel = ch.id), ch.name, attempt)) {
                        notice = null
                        review = null
                        guide = next
                        lineup = choice.page
                        query = choice.page
                        station = null
                        airing = null
                        guideSelection = GuideSelection(ch.id)
                    }
                } finally {
                    if (pending === choice) pending = null else pending?.let(::settle)
                }
            }
        }
    }

    fun timerAt(ch: Station, at: Long) {
        if (readOnly) return
        guideSelection = GuideSelection(ch.id, time = at)
        plan(ch, null, "timer", at)
    }

    fun plan(ch: Station, p: Airing?, kind: String, at: Long? = null) {
        if (readOnly) return
        val now = guide?.now ?: Instant.now().epochSecond
        val start = (maxOf(at ?: query.start ?: 0L, now) + 59) / 60 * 60
        val chosen = if (kind == "now") ch.nowAt(now) else p
        draft =
            RecordingDraft(
                ch.source,
                ch.id,
                chosen?.title ?: ch.name,
                kind,
                kind == "series" || chosen?.series == true,
                chosen?.id,
                expectedAiring =
                    if (kind != "timer" && guide?.checks_airing == true) chosen?.airTime()
                    else null,
                start = start,
                minutes = if (at != null) ch.gapMinutes(start) else 60,
            )
        started(kind)
    }

    fun edit(r: Rule) {
        if (readOnly) return
        draft =
            RecordingDraft(
                r.source,
                r.channel,
                r.title,
                r.kind,
                r.kind == "series" ||
                    r.weekly ||
                    schedule?.recordings?.any { it.rule == r.id && it.programme.series } == true,
                rule = r.id,
                options = r.options,
                newOnly = r.newOnly,
            )
        started(r.id, true)
    }
}
