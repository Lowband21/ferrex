package com.ferrex.android.ui.detail

import android.app.Application
import android.graphics.Bitmap
import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.Density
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

    private fun places(count: Int = 4, id: String = file) {
        val marks = (0 until count).joinToString { index ->
            val kind = when (index) { 0 -> "chapter"; 1 -> "dialogue"; else -> "interval" }
            val start = index * 10_000
            """{"start_ms":$start,"still_ms":${start + 500},"kind":"$kind"}"""
        }
        server.enqueue(response("""{"file_id":"$id","file_revision":"cut","duration_ms":${maxOf(count * 10_000, 40_000)},"marks":[$marks]}"""))
    }

    private fun still(width: Int = 320, delayMs: Long = 0) {
        val output = ByteArrayOutputStream()
        // Use the same synthetic landscape as the desktop layout fixtures.
        val colors = IntArray(width * 180) { i ->
            val x = i % width
            val y = i / width
            when {
                y > 130 -> 0xFF204156.toInt()
                x in 123..131 && y > 49 -> 0xFFBD7D45.toInt()
                y > 95 + x / 8 -> 0xFF305560.toInt()
                else -> 0xFF688997.toInt()
            }
        }
        val image = Bitmap.createBitmap(colors, width, 180, Bitmap.Config.ARGB_8888)
        check(image.compress(Bitmap.CompressFormat.JPEG, 85, output))
        image.recycle()
        server.enqueue(MockResponse().setBody(Buffer().write(output.toByteArray()))
            .setHeader("Content-Type", "image/jpeg").setBodyDelay(delayMs, TimeUnit.MILLISECONDS))
    }

    private suspend fun StoryPlaceSession.start(count: Int = 4) {
        assertEquals(0, server.requestCount)
        places(count)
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
            assertTrue(requireNotNull(session.showing).nearInput)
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

    @Test fun autoplayLookbackExplainsTheEarlierEpisodeAndOffersADirectBoundedJump() = runBlocking {
        val entries = (1..3).map { n ->
            val route = target.copy(targetMediaId = file.dropLast(1) + n, logicalMediaId = "episode$n",
                mediaType = BrowseMediaType.Episode, sourceDetailRoute = "series-detail")
            PlaceTitle(route, "S1 E$n", 1)
        }
        val resume = entries.last().route.copy(startOver = false, startPositionSeconds = 35.0)
        val session = visit(StoryPlacePlan(entries, resume, returning = true))
        try {
            server.enqueue(response("""{"anchor":null}"""))
            for (title in entries.drop(1)) {
                places(2, title.route.targetMediaId)
                still()
                still()
            }
            session.begin()
            until { session.ready(PlaceCursor(1, mark = 1)) }
            assertEquals("S1 E3", session.resumeEpisode)
            RenderedScreen(320, 568, television = false) {
                FerrexTheme {
                    CompositionLocalProvider(LocalDensity provides Density(1f, 1.6f)) {
                        PlaceScreen(session, false)
                    }
                }
            }.use { screen ->
                screen.picture("story-large-lookback")
                assertTrue(screen.visible("Find my place"))
                assertTrue(screen.visible("Cancel"))
                assertTrue(screen.nodes().any {
                    it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains("Change starting point") == true
                })
            }
            RenderedScreen(360, 780, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                assertTrue(screen.visible("Resume is in S1 E3. We started earlier in case autoplay kept going."))
                screen.picture("story-lookback")
                screen.tap("place:jump")
                val line = screen.popupNodes().single { it.config.getOrNull(SemanticsProperties.Text)?.any { text ->
                    text.text == "Start of S1 E3 · Resume episode"
                } == true }
                assertTrue(requireNotNull(line.config[SemanticsActions.OnClick].action).invoke())
                until { session.ready(PlaceCursor(2, mark = 1)) }
                screen.settle()
                assertEquals(PlaceCursor(2), session.showing?.cursor)
                assertNull(session.resumeEpisode)
                assertEquals(35_000L, session.limit)
                repeat(4) { request() }
                assertTrue(request().body.readUtf8().contains("\"limit_ms\":35000"))
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test fun aConfirmedChoiceCarriesAnExplicitReturnToTheOldResumeWithoutWritingIt() = runBlocking {
        val resume = target.copy(startOver = false, startPositionSeconds = 35.0)
        val session = visit(StoryPlacePlan(plan.titles, resume, returning = true))
        try {
            server.enqueue(response("""{"anchor":null}"""))
            places(1)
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

    @Test fun openingShowsInstructionsAndQuietlyPreparesTheNextThreeStepsForManualBrowsing() = runBlocking {
        val session = visit()
        try {
            session.start()
            still(delayMs = 330)
            still(delayMs = 330)
            still(delayMs = 330)
            var shown = false
            RenderedScreen(360, 780, television = false) {
                FerrexTheme { PlaceWelcome(session, false) { shown = true } }
            }.use { screen ->
                assertEquals("Show previews", screen.says("place:primary"))
                assertNull(screen.says("place:still"))
                assertTrue(screen.visible("You may see something new. Only “Play from here” changes your saved place."))
                screen.picture("story-welcome")
                until { server.requestCount == 5 }
                // All three slow responses must be decoded before opening the viewer.
                until { session.ready(PlaceCursor(0, 3)) }
                assertFalse(shown)
                assertEquals(PlaceCursor(0), session.showing?.cursor)
                screen.tap("place:primary")
                assertTrue(shown)
            }
            RenderedScreen(360, 780, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                assertEquals("Next moment", screen.says("place:primary"))
                assertTrue(screen.visible("Scan ahead"))
                assertTrue(screen.visible("Earlier"))
                screen.picture("story-browse")
                for (index in 1..3) {
                    screen.tap("place:primary")
                    assertFalse(session.loading)
                    assertEquals(PlaceCursor(0, index), session.showing?.cursor)
                    assertEquals(recovery(index * 10_000L + 500), request().body.readUtf8())
                }
                assertTrue(opened.isEmpty())
                repeat(2) { screen.tap("place:earlier") }
                assertEquals(PlaceCursor(0, 1), session.showing?.cursor)
                screen.tap("place:choose")
                assertEquals(PlaceCursor(0, 1, confirm = true), session.showing?.cursor)
                assertEquals("Play from here", screen.says("place:primary"))
                assertTrue(screen.visible("Start at 0:10?"))
                screen.picture("story-confirm")
                assertEquals(5, server.requestCount)
                assertTrue(opened.isEmpty())
                server.enqueue(response(recovery(10_000)))
                screen.tap("place:primary")
                session.play()
                until { dismissed == 1 }
                val commit = request()
                assertEquals("/api/v1/story/recover", commit.path)
                assertEquals(recovery(10_000), commit.body.readUtf8())
                assertEquals(6, server.requestCount)
                assertEquals(target.copy(startPositionSeconds = 10.0, startOver = false), opened.single())
                assertNull(prior)
                assertNull(session.showing)
            }
        } finally { session.dispose() }
    }

    @Test fun openingAnEpisodeReusesItsPictureAndOnlyLoadsTheFollowingMoments() = runBlocking {
        val entries = (1..4).map { n ->
            val route = target.copy(targetMediaId = file.dropLast(1) + n, logicalMediaId = "episode$n",
                mediaType = BrowseMediaType.Episode, sourceDetailRoute = "series-detail")
            PlaceTitle(route, "S1 E$n", 1)
        }
        val session = visit(StoryPlacePlan(entries, entries.first().route, returning = false))
        try {
            for (title in entries) {
                places(3, title.route.targetMediaId)
                still()
            }
            session.begin()
            until { session.ready(PlaceCursor(3, episodes = true)) }
            assertEquals(8, server.requestCount)
            RenderedScreen(360, 780, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                screen.picture("story-episodes")
                screen.tap("place:primary")
                screen.tap("place:primary")
                screen.tap("place:earlier")
                val second = requireNotNull(session.showing)
                assertEquals(PlaceCursor(1, episodes = true), second.cursor)
                assertTrue(screen.visible("Look inside S1 E2"))
                still()
                still()
                screen.tap("place:choose")
                assertSame(second.image, session.showing?.image)
                assertEquals(PlaceCursor(1), session.showing?.cursor)
                assertFalse(session.loading)
                until { session.ready(PlaceCursor(1, mark = 2)) }
                screen.settle()
                assertEquals(10, server.requestCount)
                screen.tap("place:jump")
                val menu = screen.popupNodes()
                val browse = menu.single { it.config.getOrNull(SemanticsProperties.Text)?.any { text ->
                    text.text == "Browse episodes"
                } == true }
                assertTrue(requireNotNull(browse.config[SemanticsActions.OnClick].action).invoke())
                screen.settle()
                assertEquals(PlaceCursor(1, episodes = true), session.showing?.cursor)
                screen.tap("place:scan")
                session.advance()
                screen.settle()
                screen.tap("place:primary")
                assertEquals(PlaceCursor(1), session.showing?.cursor)
                assertSame(second.image, session.showing?.image)
                assertEquals(10, server.requestCount)
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test fun draggingTheSliderRequestsOnlyTheFinalPreviewAndKeepsTheLastOneUntilItArrives() = runBlocking {
        val session = visit()
        try {
            session.start(9)
            repeat(3) { still() }
            until { session.ready(PlaceCursor(0, 3)) }
            repeat(3) { request() }
            RenderedScreen(360, 780, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                val bounds = screen.nodes().single {
                    it.config.getOrNull(SemanticsProperties.TestTag) == "place:seek"
                }.boundsInRoot
                val y = bounds.center.y
                screen.touch(MotionEvent.ACTION_DOWN, bounds.left + 2f, y)
                for (n in 1..4) {
                    screen.touch(MotionEvent.ACTION_MOVE, bounds.left + (bounds.width - 1f) * n / 4, y)
                    screen.advanceFrames(2)
                    assertEquals(PlaceCursor(0), session.showing?.cursor)
                    assertEquals(5, server.requestCount)
                }
                // End on the slider's very last position. A point inset
                // by a thumb's width is legitimately a different mark.
                assertTrue(screen.visible("Jump to 1:20"))
                screen.touch(MotionEvent.ACTION_UP, bounds.right - 1f, y)
                screen.settle()
                until { server.requestCount == 6 }
                assertEquals(recovery(80_500), request().body.readUtf8())
                assertEquals(PlaceCursor(0), session.showing?.cursor)
                assertTrue(session.loading)
                still()
                until { session.showing?.cursor == PlaceCursor(0, 8) }
                // Only after the chosen picture arrives, warm Earlier.
                still()
                until { session.ready(PlaceCursor(0, 7)) }
                assertEquals(recovery(70_500), request().body.readUtf8())
                screen.settle()
                screen.tap("place:earlier")
                assertFalse(session.loading)
                assertEquals(PlaceCursor(0, 7), session.showing?.cursor)
                still()
                until { session.ready(PlaceCursor(0, 6)) }
                assertEquals(8, server.requestCount)
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test fun anExpiredPreviewDiscardsEvenAlreadyDecodedPictures() = runBlocking {
        val session = visit()
        try {
            session.start(3)
            still()
            server.enqueue(MockResponse().setResponseCode(409))
            until { session.notice != null }
            assertFalse(session.ready(PlaceCursor(0, 1)))
            assertNull(session.showing)
            assertFalse(session.canRetry)
            assertTrue(session.notice.orEmpty().contains("no longer available"))
            assertTrue(opened.isEmpty())
        } finally { session.dispose() }
    }

    @Test
    @Config(qualifiers = "w320dp-h568dp-mdpi")
    fun smallPhoneCanStopTheScanAndReviewInPlace() = runBlocking {
        val session = visit()
        try {
            session.start(3)
            still()
            still()
            until { session.ready(PlaceCursor(0, 2)) }
            RenderedScreen(320, 568, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                screen.picture("story-narrow")
                assertTrue(screen.visible("Choose this moment"))
                screen.tap("place:scan")
                session.advance()
                screen.settle()
                assertTrue(screen.visible("This is new"))
                screen.picture("story-scan")
                fun primary() = screen.nodes().single {
                    it.config.getOrNull(SemanticsProperties.TestTag) == "place:primary"
                }.boundsInRoot
                val stop = primary()
                screen.tap("place:primary")
                assertEquals(PlaceCursor(0, 0, confirm = true, backedUp = true), session.showing?.cursor)
                assertFalse("a second tap on Stop must not hit Play", primary().overlaps(stop))
                assertTrue(screen.visible("One moment earlier"))
                assertTrue(screen.visible("Play from here"))
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test
    @Config(qualifiers = "w320dp-h568dp-mdpi")
    fun theLastScanPictureDoesNotReplaceStopWithAnotherAction() = runBlocking {
        val session = visit()
        try {
            session.start(3)
            repeat(2) { still() }
            until { session.ready(PlaceCursor(0, 2)) }
            RenderedScreen(320, 568, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                screen.tap("place:scan")
                fun stopTarget() = screen.nodes().single {
                    it.config.getOrNull(SemanticsProperties.TestTag) == "place:primary"
                }.boundsInRoot
                session.advance()
                screen.settle()
                val target = stopTarget().center
                session.advance()
                session.advance()
                screen.settle()
                assertTrue(stopTarget().contains(target))
                assertEquals("This is new", screen.says("place:primary"))
                assertTrue(screen.visible("Keep picture"))
                assertFalse(screen.visible("Play from here"))
                screen.picture("story-scan-end")
                screen.tap("place:scan")
                assertFalse(session.scanning)
                assertTrue(screen.visible("Choose this moment"))
                assertEquals(PlaceCursor(0, 2), session.showing?.cursor)
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test
    @Config(qualifiers = "w320dp-h480dp-mdpi")
    fun largeTextOnAShortPhoneKeepsTheExplanationAndChoiceReachable() = runBlocking {
        val session = visit()
        try {
            session.start(2)
            still()
            until { session.ready(PlaceCursor(0, 1)) }
            fun RenderedScreen.scrollToEnd() {
                val node = nodes().first { it.config.getOrNull(SemanticsActions.ScrollBy) != null }
                assertTrue(requireNotNull(node.config[SemanticsActions.ScrollBy].action).invoke(0f, 1000f))
                advanceFrames(45)
            }
            var revealed = false
            RenderedScreen(320, 480, television = false) {
                FerrexTheme {
                    CompositionLocalProvider(LocalDensity provides Density(1f, 1.6f)) {
                        PlaceWelcome(session, false) { revealed = true }
                    }
                }
            }.use { screen ->
                assertTrue(screen.visible("Find my place"))
                screen.picture("story-large-welcome")
                if (!screen.visible("Cancel")) screen.scrollToEnd()
                assertTrue(screen.visible("Cancel"))
                assertTrue(screen.visible("Show previews"))
                screen.tap("place:primary")
                assertTrue(revealed)
            }
            RenderedScreen(320, 480, television = false) {
                FerrexTheme {
                    CompositionLocalProvider(LocalDensity provides Density(1f, 1.6f)) {
                        PlaceScreen(session, false)
                    }
                }
            }.use { screen ->
                screen.picture("story-large-browse")
                assertTrue(screen.visible("Cancel"))
                assertTrue(screen.visible("1 / 2"))
                assertTrue(screen.nodes().any {
                    it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains("Moment 1 of 2") == true
                })
                if (!screen.visible("Choose this moment")) screen.scrollToEnd()
                assertTrue(screen.visible("Choose this moment"))
                screen.tap("place:choose")
                screen.settle()
                assertTrue(screen.visible("Play from here"))
                assertTrue(opened.isEmpty())
            }
        } finally { session.dispose() }
    }

    @Test
    @Config(qualifiers = "w640dp-h320dp-land-mdpi")
    fun shortLandscapeKeepsBothStepAndReviewControlsInView() = runBlocking {
        val session = visit()
        try {
            session.start(2)
            still()
            until { session.ready(PlaceCursor(0, 1)) }
            RenderedScreen(640, 320, television = false) { FerrexTheme { PlaceScreen(session, false) } }.use { screen ->
                screen.picture("story-landscape")
                assertTrue(screen.visible("Next moment"))
                assertTrue(screen.visible("Tap the picture to advance. Hold to scan."))
                assertTrue(screen.visible("Scan ahead"))
                assertTrue(screen.visible("Choose this moment"))
                screen.tap("place:primary")
                assertTrue(screen.visible("Choose this moment"))
                screen.tap("place:choose")
                assertTrue(screen.visible("Play from here"))
                assertTrue(screen.visible("Keep looking"))
                assertTrue(opened.isEmpty())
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
            session.start(3)
            repeat(2) { still() }
            until { session.ready(PlaceCursor(0, 2)) }
            dialogScreen(session, tv = true).use { screen ->
                assertEquals("Next moment", screen.focused())
                screen.picture("story-remote")
                screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
                until { !session.loading }
                screen.settle()
                assertEquals(PlaceCursor(0, 1), session.showing?.cursor)
                assertFalse(screen.visible("This is new"))
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertEquals("Scan ahead", screen.focused())
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals("This is new", screen.focused())
                session.advance()
                screen.settle()
                assertEquals("This is new", screen.focused())
                assertTrue(screen.visible("Keep picture"))
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals("Play from here", screen.focused())
                assertEquals(PlaceCursor(0, 1, confirm = true, backedUp = true), session.showing?.cursor)
                assertTrue(screen.visible("One moment earlier"))
                screen.tap("place:cancel")
                assertNull(session.showing)
                assertEquals(1, dismissed)
                assertTrue(opened.isEmpty())
                assertEquals(4, server.requestCount)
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
            session.start(3)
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
            places(1)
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
            session.start(1)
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
            session.start(2)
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
