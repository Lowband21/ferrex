package com.ferrex.android.core.appearance

import android.app.Activity
import android.app.Application
import android.graphics.Bitmap
import android.graphics.drawable.ColorDrawable
import android.view.View
import android.view.Window
import androidx.activity.ComponentActivity
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.ColorToken
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.LookColors
import com.ferrex.android.ui.theme.SampleLook
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowSystemClock

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class LookWindowTest {
    @get:Rule val folder = TemporaryFolder()
    private val picture = Bitmap.createBitmap(3, 2, Bitmap.Config.ARGB_8888).asImageBitmap()
    private val main = StandardTestDispatcher()

    @After
    fun usualLook() {
        Look.colors = LookColors.Shipped
        Look.picture = null
    }

    /** The app at its start, with a look that it has kept. */
    private fun starting(): Pair<LookKeeper, View> {
        val account = "a".repeat(64)
        val files = LookFiles(File(folder.root, "look")).apply {
            keep(account, AccountLook(SampleLook.Violet.named, "1".repeat(32)), byteArrayOf(1))
            use(account)
        }
        val keeper = LookKeeper(files, { picture }, CoroutineScope(main), main)
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        keeper.start()
        activity.awaitLook(keeper)
        return keeper to activity.findViewById<View>(android.R.id.content)
    }

    @Test
    fun theFirstFrameHasThePicture() {
        val (keeper, content) = starting()
        assertTrue("nothing is drawn yet", content.viewTreeObserver.dispatchOnPreDraw())
        main.scheduler.runCurrent()
        assertTrue(keeper.ready)
        assertEquals(picture, Look.picture)
        assertFalse(content.viewTreeObserver.dispatchOnPreDraw())
    }

    @Test
    fun theFirstFrameDoesNotWaitForLong() {
        val (keeper, content) = starting()
        ShadowSystemClock.advanceBy(Duration.ofMillis(499))
        assertTrue(content.viewTreeObserver.dispatchOnPreDraw())
        ShadowSystemClock.advanceBy(Duration.ofMillis(1))
        assertFalse(content.viewTreeObserver.dispatchOnPreDraw())
        assertFalse(keeper.ready)
    }

    @Test
    fun theWindowBehindThePagesFollows() {
        lateinit var window: Window
        RenderedScreen {
            window = (LocalContext.current as Activity).window
            WindowInLook(window)
        }.use { screen ->
            fun ground() = (window.decorView.background as ColorDrawable).color
            assertEquals(LookColors.Shipped[ColorToken.Background].toArgb(), ground())
            Look.colors = SampleLook.Violet.colors
            screen.settle()
            assertEquals(SampleLook.Violet.colors[ColorToken.Background].toArgb(), ground())
        }
    }
}
