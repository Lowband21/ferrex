@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.cut

import android.graphics.Bitmap
import android.os.Build
import android.os.SystemClock
import androidx.media3.common.ColorInfo
import com.ferrex.android.core.playback.PlaybackDiagnosticLog
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Copies what the video surface shows: the film's own picture, without the subtitles and controls over it. */
internal fun interface FrameSource {
    /** Not for the main thread, the system draws before it returns. False when there is nothing to copy. */
    suspend fun copy(into: Bitmap): Boolean
}

/** Before Android 13 a copy of an HDR picture keeps its raw tones: gray and dull, and not what anybody saw. */
internal fun copiesTruly(color: ColorInfo?, sdk: Int = Build.VERSION.SDK_INT): Boolean = sdk >= 33 || !ColorInfo.isTransferHdr(color)

/** One title from its start to its end on this screen. Its pictures never leave the memory of the app. */
internal class Sitting(val launch: Long) {
    var runs = WatchedRuns()
        private set
    var reel = ShotReel<Bitmap>()
        private set
    private var file: String? = null

    /** Somebody looks at its pictures now. None of them is drawn over any more. */
    var over = false

    /** It goes on in this [file] of the title. Another one can be another cut, where the same time is another scene. */
    fun goesOnIn(file: String?) {
        if (this.file != null && this.file != file) {
            runs = WatchedRuns()
            reel = ShotReel()
        }
        this.file = file
    }
}

/** What the sampler has to know of a film that runs. */
internal class RunningFilm(
    val positionMs: Long,
    val durationMs: Long,
    val speed: Float,
    /** The width of the picture for each part of its height. */
    val aspect: Float,
    /** Whether somebody can see it large enough for a picture of it, and whether a copy looks the same. */
    val copies: Boolean,
    /** Which file of the title it is. */
    val file: String?,
)

/**
 * Collects the shots of a [Sitting] while it runs. It asks for a frame every few seconds at most, and less often on a device
 * that takes long to hand one over: the film comes first.
 */
internal class MomentSampler(
    private val sitting: Sitting,
    private val frames: FrameSource,
    /** Null while nothing runs that anybody sees. */
    private val film: () -> RunningFilm?,
    private val creditsAtMs: () -> Long? = { null },
    private val clock: () -> Long = SystemClock::elapsedRealtime,
    private val reader: CoroutineDispatcher = Dispatchers.Default,
) {
    private var triedAt = -1L
    private var patience = 1
    private var failures = 0
    private var spare: Bitmap? = null
    private var probe: Bitmap? = null

    /** Until the screen that shows the film is gone. */
    suspend fun run(): Unit = coroutineScope {
        launch {
            while (true) {
                watch()
                delay(WATCH_MS)
            }
        }
        while (true) {
            delay(WATCH_MS)
            sitting.reel.creditsAtMs = creditsAtMs()
            film()?.takeIf(::due)?.let { take(it) }
        }
    }

    private fun watch(): RunningFilm? = film().also {
        if (it == null) return@also sitting.runs.interrupt()
        sitting.goesOnIn(it.file)
        sitting.runs.observe(it.positionMs, clock(), it.speed)
    }

    /** Near the end every few seconds: the last clear shot can be long before the last frame. Elsewhere far less often. */
    private fun due(film: RunningFilm): Boolean {
        val left = film.durationMs - film.positionMs
        if (sitting.over || !film.copies || film.durationMs <= 0 || left < SHORTEST_EXCERPT_MS) return false
        val credits = creditsAtMs()
        // The credits belong to the end, but nobody comes back for them.
        if (credits != null && film.positionMs >= credits && sitting.reel.size > 0) return false
        val last = left <= minOf(film.durationMs * 15 / 100, TAIL_MS) || credits != null && credits - film.positionMs <= TAIL_MS / 3
        val apart = if (failures >= FAILURES) 60_000L else (if (last) 4_000L else maxOf(8_000L, film.durationMs / 140)) * patience
        return triedAt < 0 || film.positionMs - triedAt !in 0 until apart
    }

    /** The same shot has to be there shortly before and after: no fade, and no cut in the middle of it. */
    private suspend fun take(film: RunningFilm) {
        triedAt = film.positionMs
        val before = look(film.aspect) ?: return failed()
        delay(STEADY_MS)
        val now = film() ?: return
        val picture = room(now.aspect)
        val shot = copy(picture, now.aspect)
        if (shot == null) {
            spare = picture
            return failed()
        }
        delay(STEADY_MS)
        val after = look(now.aspect)
        val then = watch()
        if (sitting.over) return
        val still = then != null && now.positionMs >= film.positionMs && sitting.runs.covers(film.positionMs, then.positionMs)
        failures = 0
        spare = if (still && after != null && shot.clear && before.difference(shot) < STEADY && shot.difference(after) < STEADY)
            sitting.reel.add(Shot(now.positionMs, shot, picture)) else picture
    }

    private fun failed() {
        failures++
        if (failures == FAILURES) PlaybackDiagnosticLog.info(TAG, "This surface hands out no pictures")
    }

    private fun room(aspect: Float): Bitmap {
        val height = (PICTURE_WIDTH / aspect).roundToInt().coerceIn(PICTURE_WIDTH / 4, PICTURE_WIDTH * 2)
        val old = spare?.takeIf { it.width == PICTURE_WIDTH && it.height == height }
        spare = null
        return old ?: Bitmap.createBitmap(PICTURE_WIDTH, height, Bitmap.Config.ARGB_8888)
    }

    /** Only to compare. */
    private suspend fun look(aspect: Float): FrameLook? {
        val height = lookHeight(aspect)
        val into = probe?.takeIf { it.height == height } ?: Bitmap.createBitmap(FrameLook.COLUMNS, height, Bitmap.Config.ARGB_8888)
        probe = into
        return copy(into, aspect)
    }

    private suspend fun copy(into: Bitmap, aspect: Float): FrameLook? = withContext(reader) {
        val began = clock()
        if (!frames.copy(into)) return@withContext null
        val took = clock() - began
        patience = if (took > SLOW_MS) minOf(patience * 2, 8) else maxOf(patience / 2, 1)
        lookOf(into, aspect)
    }

    companion object {
        private const val TAG = "CutMoments"
        private const val WATCH_MS = 500L
        private const val STEADY_MS = 600L
        private const val STEADY = 24f
        private const val SLOW_MS = 80L
        private const val TAIL_MS = 360_000L
        private const val FAILURES = 6

        /** Half a television. Two pictures share the screen. */
        const val PICTURE_WIDTH = 960

        private fun lookHeight(aspect: Float) = (FrameLook.COLUMNS / aspect).roundToInt().coerceIn(24, 192)

        /** What a picture of any size looks like, each spot from a few of its pixels. */
        fun lookOf(picture: Bitmap, aspect: Float = picture.width.toFloat() / picture.height): FrameLook {
            val columns = FrameLook.COLUMNS
            val rows = lookHeight(aspect)
            val pixels = IntArray(columns * rows)
            if (picture.width == columns && picture.height == rows) {
                picture.getPixels(pixels, 0, columns, 0, 0, columns, rows)
                return FrameLook.of(pixels, columns, rows)
            }
            val line = IntArray(picture.width)
            for (y in 0 until rows) {
                val red = IntArray(columns)
                val green = IntArray(columns)
                val blue = IntArray(columns)
                for (part in 0 until PARTS) {
                    picture.getPixels(line, 0, line.size, 0, ((y * PARTS + part) * picture.height + picture.height / 2) / (rows * PARTS), line.size, 1)
                    for (x in 0 until columns) for (side in 0 until PARTS) {
                        val pixel = line[((x * PARTS + side) * line.size + line.size / 2) / (columns * PARTS)]
                        red[x] += pixel shr 16 and 0xff
                        green[x] += pixel shr 8 and 0xff
                        blue[x] += pixel and 0xff
                    }
                }
                val all = PARTS * PARTS
                for (x in 0 until columns) pixels[y * columns + x] =
                    0xff shl 24 or (red[x] / all shl 16) or (green[x] / all shl 8) or blue[x] / all
            }
            return FrameLook.of(pixels, columns, rows)
        }

        private const val PARTS = 2

        /** Whether the frame on the screen is too dark to be told from nothing. Null when the system does not say. */
        suspend fun dark(frames: FrameSource, reader: CoroutineDispatcher = Dispatchers.Default): Boolean? = withContext(reader) {
            val small = Bitmap.createBitmap(FrameLook.COLUMNS, FrameLook.COLUMNS * 9 / 16, Bitmap.Config.ARGB_8888)
            if (frames.copy(small)) lookOf(small, 16f / 9).dark else null
        }
    }
}
