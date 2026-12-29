package com.ferrex.android.core.appearance

import android.app.Application
import android.graphics.Bitmap
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.ColorToken
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.LookColors
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.SampleLook
import java.io.ByteArrayOutputStream
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class SelectedBackgroundHostTest {
    @After
    fun usualLook() {
        Look.colors = LookColors.Shipped
        Look.picture = null
    }

    /** 300 by 200 pixels. Their red says how far right they are, and their green how far down. */
    private fun places(): ImageBitmap {
        val pixels = IntArray(300 * 200) { at -> Color(red = at % 300 / 2, green = at / 300, blue = 0).toArgb() }
        return Bitmap.createBitmap(pixels, 300, 200, Bitmap.Config.ARGB_8888).asImageBitmap()
    }

    /** Which pixel of [places] is on the screen there. */
    private fun RenderedScreen.place(x: Int, y: Int) = pixel(x, y).let { (it shr 16 and 0xFF) * 2 to (it shr 8 and 0xFF) }

    private fun near(expected: Pair<Int, Int>, actual: Pair<Int, Int>) = assertTrue("$actual instead of $expected",
        actual.first - expected.first in -3..3 && actual.second - expected.second in -2..2)

    private fun assertFills(screen: RenderedScreen, corner: Pair<Int, Int>, end: Pair<Int, Int>) {
        near(corner, screen.place(0, 0))
        near(150 to 100, screen.place(screen.width / 2, screen.height / 2))
        near(end, screen.place(screen.width - 1, screen.height - 1))
    }

    @Test
    fun thePictureFillsATelevisionAndIsCutAtTheTopAndBottom() {
        Look.picture = places()
        RenderedScreen { SelectedBackgroundHost(enabled = true) {} }.use { assertFills(it, 0 to 16, 299 to 184) }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun thePictureFillsAPhoneAndIsCutAtTheSides() {
        Look.picture = places()
        RenderedScreen(1080, 2280, television = false) { SelectedBackgroundHost(enabled = true) {} }
            .use { assertFills(it, 103 to 0, 197 to 199) }
    }

    /** The server's picture has a faint grain. Without it the soft lights would show steps. */
    @Test
    fun aScreenOfItsSizeShowsEveryPixelOfThePicture() {
        val sent = IntArray(1536 * 1024) { at -> Color(red = 40 + at % 2, green = 30 + at % 3, blue = 50 + at % 5).toArgb() }
        val bytes = ByteArrayOutputStream().also {
            Bitmap.createBitmap(sent, 1536, 1024, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, it)
        }.toByteArray()
        Look.picture = decodeLookPicture(bytes, LookScreen(1536, 1024, turns = false), software = true)
        RenderedScreen(1536, 1024) { SelectedBackgroundHost(enabled = true) {} }.use { screen ->
            assertArrayEquals(sent, IntArray(sent.size).also { screen.shot().getPixels(it, 0, 1536, 0, 0, 1536, 1024) })
        }
    }

    @Test
    fun thePictureStaysWhereItIsWhileThePageMovesAndShrinks() {
        Look.picture = places()
        var above by mutableStateOf(0)
        var below by mutableStateOf(0)
        RenderedScreen {
            Box(Modifier.fillMaxSize().background(Color.Blue).padding(top = above.dp, bottom = below.dp)) {
                SelectedBackgroundHost(enabled = true) {}
            }
        }.use { screen ->
            fun seen() = (300..700 step 50).flatMap { y -> (0 until screen.width step 192).map { x -> screen.pixel(x, y) } }
            val still = seen()
            above = 100
            screen.settle()
            assertEquals("the page begins further down", Color.Blue.toArgb(), screen.pixel(10, 150))
            assertEquals(still, seen())
            above = 0
            below = 150
            screen.settle()
            assertEquals("a keyboard is there", Color.Blue.toArgb(), screen.pixel(10, 1000))
            assertEquals(still, seen())
        }
    }

    /** Until there is a picture the page is on the canvas of its look. Both follow without a restart. */
    @Test
    fun theCanvasIsThereUntilThePictureIs() {
        RenderedScreen { SelectedBackgroundHost(enabled = true) {} }.use { screen ->
            fun assertPlain(color: Color) = assertEquals(listOf(color.toArgb()),
                listOf(0 to 0, 960 to 540, 1919 to 1079).map { (x, y) -> screen.pixel(x, y) }.distinct())
            assertPlain(LookColors.Shipped[ColorToken.BrowseCanvas])
            Look.colors = SampleLook.Warm.colors
            screen.settle()
            assertPlain(ModernBrowseTheme.Canvas)
            Look.picture = places()
            screen.settle()
            near(150 to 100, screen.place(960, 540))
        }
    }

    @Test
    fun aWholePageHasTheBackgroundOfTheThemeUntilThePictureIsThere() {
        var words = Color.Unspecified
        RenderedScreen {
            MaterialTheme(lightColorScheme(background = Color.Blue, onBackground = Color.Yellow)) {
                SelectedBackgroundPage { words = LocalContentColor.current }
            }
        }.use { screen ->
            assertEquals(Color.Blue.toArgb(), screen.pixel(960, 540))
            assertEquals(Color.Yellow, words)
            Look.picture = places()
            screen.settle()
            near(150 to 100, screen.place(960, 540))
            assertEquals(Color.Yellow, words)
        }
    }

    /** Titles and the player bring their own picture. A page on the canvas paints it itself. */
    @Test
    fun aPageWithoutThePicturePaintsItsOwnGround() {
        Look.picture = places()
        RenderedScreen {
            Box(Modifier.fillMaxSize().background(Color.Blue)) {
                SelectedBackgroundHost(enabled = false, Modifier.padding(end = 480.dp)) { Box(Modifier.fillMaxSize().background(pageGround())) }
                SelectedBackgroundHost(enabled = true, Modifier.padding(start = 480.dp)) { Box(Modifier.fillMaxSize().background(pageGround())) }
            }
        }.use { screen ->
            assertEquals(ModernBrowseTheme.Canvas.toArgb(), screen.pixel(480, 540))
            near(225 to 100, screen.place(1440, 540))
        }
    }
}
