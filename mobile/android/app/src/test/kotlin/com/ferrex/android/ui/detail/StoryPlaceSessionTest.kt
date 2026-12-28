package com.ferrex.android.ui.detail

import android.app.Application
import android.graphics.Bitmap
import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.detail.PlaceCursor
import com.ferrex.android.core.detail.PlaceTitle
import com.ferrex.android.core.detail.StoryPlacePlan
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.StoryConnection
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.player.StoryReturnAction
import com.ferrex.android.ui.player.StoryReturnButton
import com.ferrex.android.ui.player.StoryReturnTicket
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.ByteArrayOutputStream
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okio.Buffer
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowDialog

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w360dp-h780dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class StoryPlaceSessionTest {
    private val server = MockWebServer()
    private val client = OkHttpClient()
    private val file = "10000000-0000-4000-8000-000000000001"
    private val target = PlaybackRouteContract(file, "movie", BrowseMediaType.Movie, 0.0, true, "movie-detail")
    private val plan = StoryPlacePlan(listOf(PlaceTitle(target, null)), target, returning = false)
    @Volatile private var authorized = true
    private var sameVisit = true
    private var dismissed = 0
    private val opened = mutableListOf<PlaybackRouteContract>()
    private var prior: com.ferrex.android.core.detail.StoryReturnPoint? = null

    @Before fun open() { server.start() }
    @After fun close() = server.shutdown()

    private fun CoroutineScope.visit(choices: StoryPlacePlan = plan) = StoryPlaceSession(choices, StoryPlaceHost(
        identity = "visit",
        progress = null,
        connection = { route ->
            StoryConnection(server.url("/").toString().trimEnd('/'), route.targetMediaId, { authorized }) { client }
        },
        current = { authorized },
        play = { route, old -> opened.add(route); prior = old },
    ), this, { sameVisit }, { dismissed++ })

    private suspend fun until(done: () -> Boolean) = withTimeout(8_000) {
        while (!done()) delay(10)
    }

    private fun response(data: String) = MockResponse().setBody("""{"status":"success","data":$data}""")
    private fun request() = requireNotNull(server.takeRequest(1, TimeUnit.SECONDS))
    private fun recovery(at: Long) = """{"file_id":"$file","file_revision":"cut","position_ms":$at}"""

    private fun places() {
        server.enqueue(response("""{"file_id":"$file","file_revision":"cut","duration_ms":40000,"marks":[
            {"start_ms":0,"still_ms":500,"kind":"chapter"},
            {"start_ms":10000,"still_ms":10500,"kind":"dialogue"},
            {"start_ms":20000,"still_ms":20500,"kind":"interval"},
            {"start_ms":30000,"still_ms":30500,"kind":"interval"}]}"""))
    }

    private fun still(width: Int = 80, delayMs: Long = 0) {
        val output = ByteArrayOutputStream()
        val image = Bitmap.createBitmap(width, 45, Bitmap.Config.ARGB_8888)
        image.eraseColor(0xFF41758E.toInt())
        check(image.compress(Bitmap.CompressFormat.JPEG, 85, output))
        image.recycle()
        server.enqueue(MockResponse().setBody(Buffer().write(output.toByteArray()))
            .setHeader("Content-Type", "image/jpeg").setBodyDelay(delayMs, TimeUnit.MILLISECONDS))
    }

    private suspend fun StoryPlaceSession.start() {
        assertEquals(0, server.requestCount)
        places()
        still()
        begin()
        until { !loading }
        assertNull(notice)
        assertEquals(PlaceCursor(0), showing?.cursor)
        assertEquals("/api/v1/story/places", request().path)
        val photo = request()
        assertEquals("/api/v1/story/still", photo.path)
        assertEquals(recovery(500), photo.body.readUtf8())
    }

    private suspend fun StoryPlaceSession.step() {
        still()
        move(requireNotNull(next))
        until { !loading }
        assertNull(notice)
        assertEquals("/api/v1/story/still", request().path)
    }

    @Test fun aReturningViewerStartsAtTheLastCompatiblePictureAndCannotAdvancePastResume() = runBlocking {
        val resume = target.copy(startOver = false, startPositionSeconds = 35.0)
        val session = visit(StoryPlacePlan(plan.titles, resume, returning = true))
        try {
            server.enqueue(response("""{"anchor":${recovery(20_800)}}"""))
            places()
            still()
            session.begin()
            until { !session.loading }
            assertNull(session.notice)
            assertEquals(PlaceCursor(0, 2), session.showing?.cursor)
            assertEquals("/api/v1/story/anchor/$file", request().path)
            val scan = request()
            assertEquals("/api/v1/story/places", scan.path)
            assertTrue(scan.body.readUtf8().contains("\"limit_ms\":35000"))
            assertEquals(recovery(20_500), request().body.readUtf8())
            session.step()
            assertNull(session.next)
            assertNull(session.nextEpisode)
            session.close()
            assertEquals(4, server.requestCount)
            assertTrue(opened.isEmpty())
        } finally { session.dispose() }
    }

    @Test fun aConfirmedChoiceCarriesAnExplicitReturnToTheOldResumeWithoutWritingIt() = runBlocking {
        val resume = target.copy(startOver = false, startPositionSeconds = 35.0)
        val session = visit(StoryPlacePlan(plan.titles, resume, returning = true))
        try {
            server.enqueue(response("""{"anchor":null}"""))
            places()
            still()
            session.begin()
            until { !session.loading }
            assertNull(prior)
            session.stopAtNew()
            assertNull(prior)
            server.enqueue(response(recovery(0)))
            session.play()
            until { dismissed == 1 }
            assertTrue(opened.single().startOver)
            val old = requireNotNull(prior)
            assertEquals(resume, old.route)
            assertEquals(35_000L, old.at)
            assertNull(old.episode)
            val ticket = StoryReturnTicket(1, opened.single(), old)
            ticket.ready()
            val action = StoryReturnAction(ticket) { assertTrue(ticket.request()) }
            RenderedScreen(360, 780, television = false) { FerrexTheme { StoryReturnButton(action, false) } }.use { screen ->
                assertEquals("Return to 0:35", screen.says("place:return"))
                screen.tap("place:return")
                assertEquals("Returning to 0:35…", screen.says("place:return"))
                assertTrue(ticket.pending)
            }
            assertEquals(4, server.requestCount)
        } finally { session.dispose() }
    }

    @Test fun phoneStepsBackFromTheFirstUnfamiliarPictureAndCommitsOnlyOnExplicitPlay() = runBlocking {
        val session = visit()
        try {
            session.start()
            RenderedScreen(360, 780, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                assertEquals("Next moment", screen.says("place:primary"))
                assertTrue(screen.visible("This is new"))
                for (at in listOf(10_500L, 20_500L)) {
                    still()
                    screen.tap("place:primary")
                    until { !session.loading }
                    screen.settle()
                    assertEquals(recovery(at), request().body.readUtf8())
                }
                screen.tap("place:lost")
                assertEquals(PlaceCursor(0, 1, confirm = true, backedUp = true), session.showing?.cursor)
                assertEquals("Play from here", screen.says("place:primary"))
                assertTrue(screen.visible("One moment earlier"))
                assertEquals(4, server.requestCount)
                assertTrue(opened.isEmpty())
                server.enqueue(response(recovery(10_000)))
                screen.tap("place:primary")
                session.play()
                until { dismissed == 1 }
                val commit = request()
                assertEquals("/api/v1/story/recover", commit.path)
                assertEquals(recovery(10_000), commit.body.readUtf8())
                assertEquals(5, server.requestCount)
                assertEquals(target.copy(startPositionSeconds = 10.0, startOver = false), opened.single())
                assertNull(prior)
                assertNull(session.showing)
            }
        } finally { session.dispose() }
    }

    // Focus, pointer gestures and key repeats belong to the dialog's own
    // window. The window behind it must not be able to advance the scan.
    private fun dialogScreen(session: StoryPlaceSession, tv: Boolean) =
        RenderedScreen(if (tv) 960 else 360, if (tv) 540 else 780, television = tv) {
            FerrexTheme {
                Dialog(onDismissRequest = session::close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
                    PlaceScreen(session, tv)
                }
            }
        }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun remoteStepsOncePerPressAndRequiresASeparateConfirmation() = runBlocking {
        val session = visit()
        try {
            session.start()
            dialogScreen(session, tv = true).use { screen ->
                assertEquals("Next moment", screen.focused())
                still()
                screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
                until { !session.loading }
                screen.settle()
                assertEquals(PlaceCursor(0, 1), session.showing?.cursor)
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertEquals("This is new", screen.focused())
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals("Play from here", screen.focused())
                assertTrue(screen.visible("One moment earlier"))
                screen.tap("place:cancel")
                assertNull(session.showing)
                assertEquals(1, dismissed)
                assertTrue(opened.isEmpty())
                assertEquals(3, server.requestCount)
            }
        } finally { session.dispose() }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun heldRightStopsOnReleaseEvenAfterTheScanMovesFocusToTheStopButton() = runBlocking {
        val session = visit()
        try {
            session.start()
            session.step()
            still()
            still(delayMs = 500)
            dialogScreen(session, tv = true).use { screen ->
                val dialog = requireNotNull(ShadowDialog.getLatestDialog())
                dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT))
                screen.settle()
                assertTrue(session.scanning)
                until { session.showing?.cursor?.mark == 2 }
                screen.settle()
                assertEquals("This is new", screen.focused())
                dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_RIGHT))
                screen.settle()
                assertFalse(session.scanning)
                assertEquals(PlaceCursor(0, 1, confirm = true, backedUp = true), session.showing?.cursor)
                assertEquals("Play from here", screen.focused())
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test fun releasingThePictureDuringAWaitIsAStopAndNeverATapToAdvance() = runBlocking {
        val session = visit()
        try {
            session.start()
            session.step()
            still(delayMs = 500)
            dialogScreen(session, tv = false).use { screen ->
                val dialog = requireNotNull(ShadowDialog.getLatestDialog())
                val center = screen.nodes().single {
                    it.config.getOrNull(SemanticsProperties.TestTag) == "place:still"
                }.boundsInRoot.center
                val down = SystemClock.uptimeMillis()
                fun touch(action: Int) {
                    val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, center.x, center.y, 0)
                    event.source = InputDevice.SOURCE_TOUCHSCREEN
                    try {
                        dialog.dispatchTouchEvent(event)
                    } finally {
                        event.recycle()
                    }
                }
                touch(MotionEvent.ACTION_DOWN)
                screen.advanceFrames(50)
                assertTrue(session.scanning)
                assertTrue(session.loading)
                touch(MotionEvent.ACTION_UP)
                screen.settle()
                assertFalse(session.scanning)
                assertFalse(session.loading)
                assertEquals(PlaceCursor(0, confirm = true, backedUp = true), session.showing?.cursor)
                assertEquals("Play from here", screen.says("place:primary"))
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test fun releasingWhileTheNextPictureIsSlowUsesTheLastPictureActuallyShown() = runBlocking {
        val session = visit()
        try {
            session.start()
            session.step()
            session.step()
            still(delayMs = 500)
            session.toggleScan()
            session.advance()
            until { server.requestCount == 5 }
            assertTrue(session.loading)
            session.stopAtNew()
            assertFalse(session.scanning)
            assertFalse(session.loading)
            delay(600)
            assertEquals(PlaceCursor(0, 1, confirm = true, backedUp = true), session.showing?.cursor)
            assertTrue(opened.isEmpty())
            assertEquals(5, server.requestCount)
        } finally { session.dispose() }
    }

    @Test fun aBadStillCanBeRetriedAndAnEditionChangeNeverFallsThroughToOrdinaryResume() = runBlocking {
        val session = visit()
        try {
            places()
            still(width = 961)
            session.begin()
            until { !session.loading }
            assertNull(session.showing)
            assertNotNull(session.notice)
            assertTrue(session.canRetry)
            places()
            still()
            session.retry()
            until { !session.loading }
            assertNull(session.notice)
            session.stopAtNew()
            server.enqueue(response(recovery(0).replace("cut", "replacement")))
            session.play()
            until { !session.loading }
            assertFalse(session.canRetry)
            assertTrue(session.notice.orEmpty().contains("verify"))
            session.play()
            assertEquals(5, server.requestCount)
            assertTrue(opened.isEmpty())
        } finally { session.dispose() }
    }

    @Test fun changingAccountsDuringAConfirmedLaunchDiscardsTheReplyAndThePictures() = runBlocking {
        val session = visit()
        try {
            session.start()
            session.stopAtNew()
            server.enqueue(response(recovery(0)).setBodyDelay(400, TimeUnit.MILLISECONDS))
            session.play()
            until { server.requestCount == 3 }
            authorized = false
            until { dismissed == 1 }
            assertNull(session.showing)
            assertTrue(opened.isEmpty())
        } finally { session.dispose() }
    }

    @Test fun leavingTheTitleRetiresALatePhotoWithoutOpeningPlayback() = runBlocking {
        val session = visit()
        try {
            session.start()
            still(delayMs = 400)
            session.move(requireNotNull(session.next))
            until { server.requestCount == 3 }
            sameVisit = false
            until { dismissed == 1 }
            session.play()
            assertNull(session.showing)
            assertTrue(opened.isEmpty())
        } finally { session.dispose() }
    }
}
