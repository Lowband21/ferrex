package com.ferrex.android.core.playback.cut

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Rect
import android.os.Looper
import android.os.SystemClock
import androidx.media3.common.C
import androidx.media3.common.ColorInfo
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class MomentSamplerTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val sitting = Sitting(1)
    private var startedAt = 0L
    private var playing = true
    private var truly = true
    private var duration = 1_440_000L
    private var credits: Long? = null
    private var file = "own"
    private var copies = 0
    private var refuses = false

    /** What is on the screen at each second of the film. */
    private var scene: (Long) -> Bitmap? = { CutEvening.picture((it / 40_000).toInt(), 320, 180) }

    @After fun stop() = scope.cancel()

    private fun position() = SystemClock.elapsedRealtime() - startedAt

    private fun run(from: Long = 0) {
        startedAt = SystemClock.elapsedRealtime() - from
        scope.launch {
            MomentSampler(sitting, { into ->
                copies++
                val shown = scene(position())
                if (refuses || shown == null) false else {
                    Canvas(into).drawBitmap(shown, null, Rect(0, 0, into.width, into.height), null)
                    true
                }
            }, film = { if (playing) RunningFilm(position(), duration, 1f, 16f / 9, truly, file) else null },
                creditsAtMs = { credits }, clock = SystemClock::elapsedRealtime, reader = Dispatchers.Main.immediate).run()
        }
    }

    private fun pass(ms: Long) {
        // In the steps of a screen, so the clock of the film never jumps.
        repeat((ms / 100).toInt()) { Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100)) }
    }

    @Test fun aSittingCollectsWhatWasSeenAndOnlyThat() {
        run(from = 600_000)
        pass(120_000)
        assertTrue(sitting.runs.covers(600_500, 719_000))
        val moments = sitting.reel.moments(sitting.runs, duration)
        assertTrue("${moments.map { it.atMs }}", moments.size >= 2)
        assertTrue(moments.all { it.atMs in 600_000..720_000 })
        assertEquals(MomentSampler.PICTURE_WIDTH, moments.first().picture.width)
        assertEquals(540, moments.first().picture.height)
        // A few frames a minute, not a few a second.
        assertTrue("$copies", copies in 6..60)
    }

    @Test fun whatWasSeenInAnotherFileOfTheTitleIsForgotten() {
        run(from = 600_000)
        pass(60_000)
        assertTrue(sitting.reel.size > 0 && sitting.runs.covers(601_000, 650_000))
        file = "longer"
        pass(1_000)
        assertEquals(0, sitting.reel.size)
        assertFalse(sitting.runs.covers(601_000, 650_000))
        pass(60_000)
        val moments = sitting.reel.moments(sitting.runs, duration)
        assertTrue("${moments.map { it.atMs }}", moments.isNotEmpty() && moments.all { it.atMs >= 660_000 })
    }

    @Test fun nothingIsTakenWhileNobodyLooksOrWhereACopyWouldLie() {
        playing = false
        run()
        pass(60_000)
        assertEquals(0, copies)
        assertTrue(sitting.runs.all().isEmpty())
        playing = true
        truly = false
        pass(60_000)
        assertEquals(0, copies)
        assertTrue(sitting.runs.covers(61_000, 118_000)) // It ran here all the same.
    }

    @Test fun titlesOnBlackAndCutsInTheMiddleAreLeftOut() {
        val black = Bitmap.createBitmap(320, 180, Bitmap.Config.ARGB_8888).apply { eraseColor(android.graphics.Color.BLACK) }
        scene = { black }
        run()
        pass(60_000)
        assertTrue(copies > 0)
        assertEquals(0, sitting.reel.size)
        // Another shot every half a second: never the same one before and after.
        scene = { CutEvening.picture(if (it / 500 % 2 == 0L) 1 else 4, 320, 180) }
        pass(60_000)
        assertEquals(0, sitting.reel.size)
        scene = { CutEvening.picture(3, 320, 180) }
        pass(30_000)
        assertTrue(sitting.reel.size > 0)
    }

    @Test fun theLastMinutesAreWatchedMoreClosely() {
        run(from = 300_000)
        pass(60_000)
        val before = copies
        startedAt -= 900_000 // On to the last four minutes.
        pass(60_000)
        assertTrue("$before, then ${copies - before}", copies - before > before * 2)
    }

    @Test fun aDeviceWithoutCopiesIsLeftAlone() {
        refuses = true
        run()
        pass(120_000)
        val asked = copies
        assertTrue("$asked", asked <= 12)
        pass(50_000)
        assertTrue("$asked, then $copies", copies - asked <= 1)
        assertEquals(0, sitting.reel.size)
    }

    @Test fun aSittingThatIsOverKeepsItsPicturesAsTheyAre() {
        run()
        pass(30_000)
        val kept = sitting.reel.moments(sitting.runs, duration).map { it.picture.getPixel(100, 100) }
        sitting.over = true
        val asked = copies
        scene = { CutEvening.picture(6, 320, 180) }
        pass(60_000)
        assertEquals(asked, copies)
        assertEquals(kept, sitting.reel.moments(sitting.runs, duration).take(kept.size).map { it.picture.getPixel(100, 100) })
    }

    @Test fun anHdrFrameIsOnlyCopiedWhereItsTonesAreMapped() {
        val hdr = ColorInfo.Builder().setColorSpace(C.COLOR_SPACE_BT2020).setColorRange(C.COLOR_RANGE_LIMITED).setColorTransfer(C.COLOR_TRANSFER_ST2084).build()
        assertFalse(copiesTruly(hdr, sdk = 30))
        assertTrue(copiesTruly(hdr, sdk = 33))
        assertTrue(copiesTruly(null, sdk = 28))
        assertTrue(copiesTruly(ColorInfo.SDR_BT709_LIMITED, sdk = 28))
    }

    @Test fun aLargePictureIsReadLikeASmallOne() {
        val large = CutEvening.picture(2, 960, 540)
        val small = Bitmap.createScaledBitmap(large, 96, 54, true)
        assertNotNull(large)
        assertTrue(MomentSampler.lookOf(large).difference(MomentSampler.lookOf(small)) < 6f)
        assertFalse(MomentSampler.lookOf(large).dark)
    }
}
