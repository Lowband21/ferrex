package com.ferrex.android.core.playback

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
internal data class StoryInterval(
    @SerialName("start_ms") val start: Long,
    @SerialName("end_ms") val end: Long,
)

/** Actual, uninterrupted presentation samples only. No watch-state prefix,
 * seek padding, guessed end time, or extrapolation while the app is hidden. */
internal class StoryIntervals {
    private class Point(val position: Long, val wall: Long, val speed: Float)
    private var prior: Point? = null
    private var open: StoryInterval? = null
    private val pending = ArrayDeque<StoryInterval>()

    fun observe(position: Long, wall: Long, speed: Float) {
        if (position < 0 || wall < 0 || speed !in 0.1f..4f) return interrupt()
        val before = prior
        prior = Point(position, wall, speed)
        if (before == null) return
        val elapsed = wall - before.wall
        val advance = position - before.position
        if (before.speed != speed || elapsed !in 1..2_000 || advance <= 0 ||
            advance > elapsed * speed + 125
        ) {
            finish()
            return
        }
        if (position - (open?.start ?: before.position) > 120_000) finish()
        open = StoryInterval(open?.start ?: before.position, position)
    }

    fun interrupt() {
        prior = null
        finish()
    }

    private fun finish() {
        val span = open ?: return
        open = null
        if (span.end - span.start < 100) return
        if (pending.size == 32) pending.removeFirst()
        pending.addLast(span)
    }

    val interrupted get() = pending.isNotEmpty()

    fun take(): List<StoryInterval> {
        finish()
        return pending.toList().also { pending.clear() }
    }

    fun clear() {
        prior = null
        open = null
        pending.clear()
    }
}
