package com.ferrex.android.core.playback.cut

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/** How long a replay runs, unless the film ends first. */
internal const val EXCERPT_MS = 6_000L

/** Less than this is no replay. */
internal const val SHORTEST_EXCERPT_MS = 2_000L

/** So many moments of one sitting can be looked back at. */
internal const val MOMENTS = 6

/** What ran on this screen without a break, in milliseconds of the film. */
internal data class WatchedRun(val start: Long, val end: Long)

/**
 * What ran in this sitting. Each position is held against the wall clock: a jump, a stall or a hidden screen ends a run,
 * and nothing in between is ever filled in.
 */
internal class WatchedRuns {
    private var position = -1L
    private var wall = 0L
    private var speed = 1f
    private var from = -1L
    private val closed = ArrayList<WatchedRun>()

    fun observe(positionMs: Long, wallMs: Long, speed: Float) {
        if (positionMs < 0 || speed <= 0f || !speed.isFinite()) return interrupt()
        val elapsed = wallMs - wall
        val advance = positionMs - position
        val goesOn = from >= 0 && this.speed == speed && elapsed in 1..LONGEST_GAP_MS &&
            advance >= 0 && advance <= elapsed * speed + SLACK_MS
        if (!goesOn) {
            interrupt()
            from = positionMs
        }
        position = positionMs
        wall = wallMs
        this.speed = speed
    }

    /** What follows is not known to go on from here. */
    fun interrupt() {
        if (from in 0 until position) add(WatchedRun(from, position))
        from = -1
        position = -1
    }

    /** Where this sitting began in the film. Null when nothing has run. */
    val joinedAt: Long? get() = all().firstOrNull()?.start

    fun covers(startMs: Long, endMs: Long): Boolean = all().any { it.start <= startMs && endMs <= it.end }

    fun all(): List<WatchedRun> =
        if (from in 0 until position) merged(closed + WatchedRun(from, position)) else closed

    private fun add(run: WatchedRun) {
        val next = merged(closed + run)
        closed.clear()
        // Whoever jumps about that much keeps the longest stretches.
        closed += if (next.size <= MOST_RUNS) next
            else next.sortedByDescending { it.end - it.start }.take(MOST_RUNS).sortedBy { it.start }
    }

    private fun merged(runs: List<WatchedRun>): List<WatchedRun> {
        val result = ArrayList<WatchedRun>(runs.size)
        for (run in runs.sortedBy { it.start }) {
            val last = result.lastOrNull()
            if (last != null && run.start <= last.end) result[result.lastIndex] = last.copy(end = max(last.end, run.end))
            else result += run
        }
        return result
    }

    private companion object {
        const val LONGEST_GAP_MS = 2_000L
        const val SLACK_MS = 125L
        const val MOST_RUNS = 128
    }
}

/**
 * What a frame looks like, from a small copy of it. The rule is the one that found its way through a whole silent episode
 * in the design study: it leaves out cards that are almost black, and tells two shots apart by their colors.
 */
internal class FrameLook private constructor(
    private val grid: FloatArray,
    /** How much there is to see. */
    val detail: Float,
    /** The share of the frame that is not black, and of it what lies near the edges. */
    private val lit: Float,
    private val edge: Float,
    /** The share where a patch of three by three spots is neither black nor white. Letters and lines are thinner. */
    private val solid: Float,
    /** The share that somebody can make out in a dark room. */
    private val readable: Float,
) {
    /** A picture, and not a title on black, also where that has a frame around it. A face in the dark is one. */
    val clear: Boolean get() = detail > 3f && lit > .14f && (solid > 1f / 25 || lit > 1f / 3 && edge > .06f)

    /** Too dark to tell from a player that shows nothing. */
    val dark: Boolean get() = readable < .02f

    fun difference(other: FrameLook): Float {
        var sum = 0f
        for (index in grid.indices) sum += abs(grid[index] - other.grid[index])
        return sum / grid.size
    }

    companion object {
        const val COLUMNS = 96
        private const val ACROSS = 8
        private const val DOWN = 6

        /** [pixels] are ARGB, row by row. */
        fun of(pixels: IntArray, width: Int, height: Int): FrameLook {
            require(width >= ACROSS && height >= DOWN && pixels.size >= width * height)
            val grid = FloatArray(ACROSS * DOWN * 3)
            val counts = IntArray(ACROSS * DOWN)
            val side = width / 5
            val brim = height * 14 / 72
            var lit = 0
            var edge = 0
            var solid = 0
            var readable = 0
            var detail = 0L
            /** How far a picture goes up from here, and to the left with that. */
            val up = IntArray(width)
            var across = 0
            fun apart(one: Int, other: Int) = maxOf(abs((one shr 16 and 0xff) - (other shr 16 and 0xff)),
                abs((one shr 8 and 0xff) - (other shr 8 and 0xff)), abs((one and 0xff) - (other and 0xff)))
            for (y in 0 until height) for (x in 0 until width) {
                val pixel = pixels[y * width + x]
                val red = pixel shr 16 and 0xff
                val green = pixel shr 8 and 0xff
                val blue = pixel and 0xff
                val cell = y * DOWN / height * ACROSS + x * ACROSS / width
                counts[cell]++
                grid[cell * 3] += red.toFloat()
                grid[cell * 3 + 1] += green.toFloat()
                grid[cell * 3 + 2] += blue.toFloat()
                val value = (red + 2 * green + blue) / 4
                if (value > 26) {
                    lit++
                    if (x < side || x >= width - side || y < brim || y >= height - brim) edge++
                }
                if (value >= 42) readable++
                up[x] = if (value in 42..224) up[x] + 1 else 0
                across = if (up[x] < 3) 0 else if (x == 0) 1 else across + 1
                if (across >= 3) solid++
                if (x > 0 && y > 0) detail += apart(pixel, pixels[y * width + x - 1]) + apart(pixel, pixels[(y - 1) * width + x])
            }
            for (cell in counts.indices) for (color in 0 until 3) grid[cell * 3 + color] /= counts[cell].coerceAtLeast(1).toFloat()
            val all = (width * height).toFloat()
            return FrameLook(grid, detail / (2 * all), lit / all, edge / all, solid / all, readable / all)
        }
    }
}

/** A shot that held still for a moment while it was on this screen, with its picture. */
internal class Shot<out P>(val atMs: Long, val look: FrameLook, val picture: P)

/**
 * The shots worth keeping of one sitting. Pictures are large, so there are never more than a few: a new one pushes out the
 * one that says least beside its neighbors, but never the first or the latest.
 */
internal class ShotReel<P>(private val room: Int = 12) {
    private val shots = ArrayList<Shot<P>>()

    /** From here on the credits run. The last shot before them stays as well. */
    var creditsAtMs: Long? = null

    val size get() = shots.size

    /** The picture that has to go for [shot], if any. It can be used again. */
    fun add(shot: Shot<P>): P? {
        // Somebody who watches a scene again has one shot of it, the clearer one.
        val again = shots.firstOrNull { abs(it.atMs - shot.atMs) < 1_000 }
        if (again != null) {
            if (again.look.detail >= shot.look.detail) return shot.picture
            shots[shots.indexOf(again)] = shot
            shots.sortBy { it.atMs }
            return again.picture
        }
        shots += shot
        shots.sortBy { it.atMs }
        if (shots.size <= room) return null
        val span = (shots.last().atMs - shots.first().atMs).coerceAtLeast(1)
        val beforeCredits = creditsAtMs?.let { end -> shots.lastOrNull { it.atMs < end } }
        val least = shots.filter { it !== shots.first() && it !== shots.last() && it !== shot && it !== beforeCredits }
            .minByOrNull { one -> shots.minOf { other -> if (other === one) Float.MAX_VALUE else one.apart(other, span) } }
            ?: return null
        shots -= least
        return least.picture
    }

    private fun Shot<P>.apart(other: Shot<P>, span: Long): Float =
        min(1f, look.difference(other.look) / 54f) * .56f + min(1f, abs(atMs - other.atMs) / (span * .2f)) * .44f

    /**
     * The moments to look back at, in the order of the film: the first and the last clear shot, and between them those that
     * differ most. Each can be replayed for as long as it ran here without a break.
     */
    fun moments(runs: WatchedRuns, durationMs: Long, most: Int = MOMENTS): List<Shot<P>> {
        val playable = shots.filter { shot ->
            val length = excerptMs(shot.atMs, durationMs)
            length >= SHORTEST_EXCERPT_MS && runs.covers(shot.atMs, shot.atMs + length)
        }
        val last = creditsAtMs?.let { end -> playable.lastOrNull { it.atMs < end } } ?: playable.lastOrNull() ?: return emptyList()
        val eligible = playable.filter { it.atMs <= last.atMs }
        val span = last.atMs - eligible.first().atMs
        val chosen = arrayListOf(last)
        if (span >= EXCERPT_MS) chosen += eligible.first()
        while (chosen.size < most) {
            chosen += eligible.mapNotNull { one ->
                val gap = chosen.minOf { abs(it.atMs - one.atMs) }
                val difference = chosen.minOf { it.look.difference(one.look) }
                if (gap < max(EXCERPT_MS, (span * .053f).toLong()) || difference < 8f) null
                else one to min(1f, difference / 54f) * .48f + min(1f, gap / (span * .2f)) * .38f + min(1f, one.look.detail / 14f) * .14f
            }.maxByOrNull { it.second }?.first ?: break
        }
        return chosen.sortedBy { it.atMs }
    }
}

internal fun excerptMs(atMs: Long, durationMs: Long): Long = min(EXCERPT_MS, durationMs - atMs)
