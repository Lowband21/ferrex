package com.ferrex.android.core.playback

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.Player
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlin.math.abs

private const val HEARTBEAT_MS = 400L
private const val STALE_MS = 5_000L
private const val LOAD_TIMEOUT_MS = 40_000L
private const val PREPARATION_MS = 200_000L

/** A new socket gets a new mapping even if the server has not restarted. */
internal class StoryClock(val id: String, val nowUs: () -> Long?)

/** The member IDs remain local. Only the hub can authorize the roster. */
internal data class StoryRoom(
    val room: String, val revision: Long, val file: String, val occurrence: String,
    val position: Long, val members: Set<String>, val clock: StoryClock,
) {
    fun matches(expectedFile: String, at: Long): Boolean =
        validStoryId(room) && revision >= 0 && file == expectedFile && validStoryId(occurrence) &&
            members.size in 2..10 && members.all(::validStoryId) && validStoryId(clock.id) &&
            at >= 0 && position >= 0 && abs(position - at) <= 2_000

    override fun toString() = "StoryRoom"
}

@Serializable
internal class StoryJoin(
    val room: String, val revision: Long,
    @SerialName("file_id") val file: String,
    @SerialName("source_revision") val source: String,
    @SerialName("position_ms") val position: Long,
    val selection: String,
    val action: String = "join",
)

@Serializable internal class StoryVote(val action: String, val id: String)
@Serializable internal class StoryShared(
    val id: String, @SerialName("clock_id") val clock: String, val phase: String,
    val reel: StoryReel? = null, @SerialName("start_us") val start: Long? = null,
)

/** A poll cannot renegotiate a clock, lease, start instant or edit. */
internal class StorySchedule(private val clockId: String) {
    var phase by mutableStateOf("joining")
        private set
    var id: String? = null
        private set
    var reel: StoryReel? = null
        private set
    var startUs: Long? = null
        private set
    private var loadedAt = 0L
    private var updatedAt = 0L
    private var started = false
    private var correctedAt: Long? = null

    fun update(reply: StoryShared, now: Long) {
        require(phase != "ended" && phase != "no_match" && (id == null || now - updatedAt in 0..STALE_MS))
        require(validStoryId(reply.id) && (id == null || id == reply.id) && reply.clock == clockId)
        val incoming = reply.reel
        val previous = reel
        when (reply.phase) {
            "waiting", "preparing", "no_match" -> require(previous == null && incoming == null &&
                reply.start == null && (reply.phase != "waiting" || phase == "waiting" || phase == "joining"))
            "loading", "playing" -> {
                require(incoming != null && incoming.valid(0) && incoming.id == reply.id &&
                    incoming.next == null && incoming.moments.isEmpty())
                if (previous == null) {
                    require(reply.phase == "loading")
                    loadedAt = now
                } else require(incoming.id == previous.id && incoming.bytes == previous.bytes &&
                    incoming.duration == previous.duration && incoming.clips == previous.clips)
                if (reply.phase == "playing") {
                    require(reply.start != null && reply.start > 0 && (startUs == null || startUs == reply.start))
                } else require(reply.start == null && startUs == null)
                reel = incoming
                startUs = reply.start
            }
            "ended" -> require(incoming == null && reply.start == null)
            else -> error("Unknown shared replay state")
        }
        phase = reply.phase
        id = reply.id
        updatedAt = now
    }

    fun ready(paused: Boolean, prepared: Boolean, at: Long) =
        phase == "loading" && paused && prepared && at in 0..150

    /** Null retires the replay. Keep the decoder parked until the instant
     * announced after all screens reported readiness. Never seek the film. */
    fun advance(now: Long, serverUs: Long, requested: Boolean, actual: Long): Step? {
        if (phase == "ended") return null
        require(now - updatedAt in 0..STALE_MS && serverUs >= 0 && actual >= 0)
        val duration = requireNotNull(reel).duration
        val start = startUs
        if (start == null || serverUs < start) {
            require(!started && !requested && now - loadedAt < LOAD_TIMEOUT_MS)
            return Step()
        }
        val expected = (serverUs - start) / 1_000
        if (expected >= duration) return null
        require(started == requested)
        val correction = expected.takeIf {
            abs(expected - actual) > 350 && correctedAt?.let { prior -> now - prior >= 2_000 } != false
        }
        if (correction != null) correctedAt = now
        val play = !started
        started = true
        return Step(play, correction)
    }

    data class Step(val play: Boolean = false, val seek: Long? = null)
}

/** Lives on the player looper. Polling and decoding run concurrently so a
 * slow request cannot delay the announced start or extend a stale lease. */
internal class StoryTogether(
    private val connection: StoryConnection,
    private val room: StoryRoom,
    private val clock: () -> Long,
) {
    private val schedule = StorySchedule(room.clock.id)
    val phase get() = schedule.phase
    private var closed = false

    suspend fun load(source: StorySource, at: Long, mode: StoryMode, current: () -> Boolean): StoryReel? {
        val began = clock()
        var reply = connection.join(room, source, at, mode)
        while (true) {
            schedule.update(reply, clock())
            require(!closed && current() && clock() - began < PREPARATION_MS)
            when (schedule.phase) {
                "loading" -> return requireNotNull(schedule.reel)
                "no_match" -> return null
                "waiting", "preparing" -> delay(HEARTBEAT_MS)
                else -> error("Shared replay ended")
            }
            require(!closed && current())
            reply = connection.vote(requireNotNull(schedule.id), false)
        }
    }

    suspend fun follow(player: Player, current: () -> Boolean) = coroutineScope {
        val id = requireNotNull(schedule.id)
        val pulses = launch {
            fun parked() = schedule.ready(!player.playWhenReady,
                player.playbackState == Player.STATE_READY, player.currentPosition)
            while (isActive && !closed && current()) {
                // Ready is a live vote on every loading pulse. A buffering
                // decoder sends Poll, withdrawing any previous vote.
                val ready = parked()
                val result = connection.vote(id, ready)
                require(!closed && current())
                if (result.phase == "playing" && schedule.phase != "playing") require(ready && parked())
                schedule.update(result, clock())
                if (schedule.phase == "ended") break
                delay(HEARTBEAT_MS)
            }
        }
        try {
            while (isActive) {
                require(!closed && current())
                val step = schedule.advance(clock(), requireNotNull(room.clock.nowUs()),
                    player.playWhenReady, player.currentPosition) ?: break
                step.seek?.let { player.seekTo(it) }
                if (step.play) player.play()
                delay(30)
            }
        } finally {
            pulses.cancel()
        }
    }

    fun close() {
        if (closed) return
        closed = true
        schedule.id?.let(connection::leave)
    }
}
