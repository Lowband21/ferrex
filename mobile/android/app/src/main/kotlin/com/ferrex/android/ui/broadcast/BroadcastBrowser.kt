package com.ferrex.android.ui.broadcast

import androidx.compose.runtime.*
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.core.broadcast.Recording
import java.time.Instant
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

internal typealias PlayRecorded = suspend (RecordedItem, () -> Boolean) -> Boolean

internal enum class BroadcastTab(val title: String) {
    Guide("Live TV"),
    Library("Recordings"),
    Rules("Rules"),
}

internal enum class ListFilter(val title: String) {
    All("All"),
    Saved("Watch"),
    Upcoming("Schedule"),
    Attention("Needs attention"),
    Trash("Trash");

    fun includes(s: String) =
        when (this) {
            All -> s != "deleted"
            Saved -> s in listOf("completed", "partial")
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
    var query by mutableStateOf(GuideQuery())
    private var lineup = GuideQuery()
    var term by mutableStateOf("")
    var guide by mutableStateOf<BroadcastGuide?>(null)
    var schedule by mutableStateOf<BroadcastSchedule?>(null)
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
    var filter by mutableStateOf(ListFilter.All)
    var category by mutableStateOf<String?>(null)
    var station by mutableStateOf<String?>(null)
    var guideSelection by mutableStateOf<Pair<String, String?>?>(null)

    fun details(channel: Station, programme: Airing? = null) {
        guideSelection = channel.id to programme?.id
        station = channel.id
        airing = programme?.id
    }

    var airing by mutableStateOf<String?>(null)
    var recording by mutableStateOf<String?>(null)
    var draft by mutableStateOf<RecordingDraft?>(null)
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
    val showLoading get() = loading && !refreshing
    private var read: Job? = null
    var attached = true
    private var tuneGeneration = 0L

    fun stop(expected: Playing? = playing, problem: String? = null) {
        if (expected !== playing) return
        tuneGeneration++
        playing = null
        error = problem
    }

    private fun clear() {
        tuneGeneration++
        station = null
        airing = null
        recording = null
        draft = null
        confirmation = null
        error = null
        notice = null
    }

    fun select(page: BroadcastTab) {
        clear()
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
        tuneGeneration++
        error = null
        when {
            playing != null -> stop()
            confirmation != null -> confirmation = null
            draft != null -> draft = null
            recording != null -> recording = null
            airing != null -> {
                // When a programme was opened straight from the grid,
                // return to its cell. The station listing has its own Back.
                if (guideSelection?.second == airing) station = null
                airing = null
            }
            station != null -> station = null
            else -> leave()
        }
    }

    fun refresh(q: GuideQuery = query, automatic: Boolean = false) {
        if (busy) return
        read?.cancel()
        if (!automatic) readError = null
        query = q
        refreshing = automatic
        loading = true
        read = scope.launch {
            try {
                val response = session.guide(q)
                if (!isActive || !attached) return@launch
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
                if (!automatic || (e as? BroadcastFailure)?.status in setOf(401, 403, 404))
                    readError = e.liveReason()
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
        confirmation = null
        act {
            schedule = session.command(body)
            draft = null
            when (body["op"]?.jsonPrimitive?.content) {
                "schedule" -> {
                    select(BroadcastTab.Library)
                    filter = ListFilter.All
                    notice = "Schedule saved. Check the list for conflicts."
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
                else -> notice = "Updated"
            }
        }
    }

    fun open(target: Tune, title: String) {
        if (busy) return
        val attempt = ++tuneGeneration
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

    fun watch(item: RecordedItem, play: PlayRecorded) = act {
        if (!play(item) { attached && session.current() && recording == item.item })
            error = "This edition is unavailable. Refresh the library and try again."
    }

    fun switch(n: Int) {
        if (busy) return
        val current = guide ?: return
        val selected = current.channels.indexOfFirst { it.id == playing?.target?.channel }
        val (page, index) = lineup.adjacent(selected, n, current.total) ?: return
        val attempt = ++tuneGeneration
        act {
            val next = if (page == lineup) current else session.guide(page)
            val ch = next.channels.getOrNull(index)
            if (ch == null) {
                if (attached && attempt == tuneGeneration)
                    error = "The guide changed. Refresh and try again."
                return@act
            }
            if (install(Tune(channel = ch.id), ch.name, attempt)) {
                guide = next
                lineup = page
                query = page
                station = null
                airing = null
                guideSelection = ch.id to null
            }
        }
    }

    fun plan(ch: Station, p: Airing?, kind: String) {
        val now = guide?.now ?: Instant.now().epochSecond
        val start = maxOf(query.start ?: 0L, now)
        val chosen =
            if (kind == "now") ch.programmes.firstOrNull { it.start <= now && it.end > now } else p
        draft =
            RecordingDraft(
                ch.source,
                ch.id,
                chosen?.title ?: ch.name,
                kind,
                kind == "series" || chosen?.series == true,
                p?.id,
                start = (start + 59) / 60 * 60,
            )
    }

    fun edit(r: Rule) {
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
    }
}
