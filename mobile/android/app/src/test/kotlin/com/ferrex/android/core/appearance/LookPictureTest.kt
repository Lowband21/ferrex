package com.ferrex.android.core.appearance

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Color
import androidx.compose.ui.graphics.asAndroidBitmap
import java.io.ByteArrayOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LookPictureTest {
    private fun png(width: Int, height: Int): ByteArray = ByteArrayOutputStream().also { out ->
        Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).apply { eraseColor(Color.rgb(40, 90, 160)) }
            .compress(Bitmap.CompressFormat.PNG, 100, out)
    }.toByteArray()

    private fun size(picture: ByteArray, screen: LookScreen) =
        requireNotNull(decodeLookPicture(picture, screen, software = true)).run { width to height }

    /** The server's picture has 1536 by 1024 pixels. */
    @Test
    fun aSmallScreenDoesNotHoldTheWholePicture() {
        val picture = png(1536, 1024)
        assertEquals(1536 to 1024, size(picture, LookScreen(1920, 1080, turns = false)))
        assertEquals(1536 to 1024, size(picture, LookScreen(1080, 2280, turns = true)))
        assertEquals(960 to 640, size(picture, LookScreen(960, 540, turns = false)))
    }

    /** Lying down it is cut at the top and bottom, held upright at the sides. It has to be large enough for both. */
    @Test
    fun aScreenThatTurnsGetsThePictureForBothWays() {
        assertEquals(800 / 1024f, lookPictureScale(1536, 1024, LookScreen(480, 800, turns = true)), 1e-6f)
        assertEquals(800 / 1024f, lookPictureScale(1536, 1024, LookScreen(800, 480, turns = true)), 1e-6f)
        assertEquals(800 / 1536f, lookPictureScale(1536, 1024, LookScreen(800, 480, turns = false)), 1e-6f)
        assertEquals(1f, lookPictureScale(1536, 1024, LookScreen(3840, 2160, turns = false)), 0f)
    }

    @Test
    fun theColorsArriveAsTheyAre() {
        val shown = requireNotNull(decodeLookPicture(png(1536, 1024), LookScreen(960, 540, turns = false), software = true)).asAndroidBitmap()
        for ((x, y) in listOf(0 to 0, 480 to 320, 959 to 639)) {
            assertEquals("%08X".format(Color.rgb(40, 90, 160)), "%08X".format(shown.getPixel(x, y)))
        }
        assertEquals(Bitmap.Config.ARGB_8888, shown.config)
    }

    @Test
    fun whatIsNoPictureIsNone() {
        val screen = LookScreen(1920, 1080, turns = false)
        for (bytes in listOf(ByteArray(0), "no picture".encodeToByteArray(), png(1536, 1024).copyOf(40), png(4097, 8))) {
            assertNull(decodeLookPicture(bytes, screen, software = true))
        }
    }
}
