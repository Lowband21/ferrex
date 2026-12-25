package com.ferrex.android.ui.admin

import android.app.Application
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Shader
import android.graphics.drawable.BitmapDrawable
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsOwner
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.TextLayoutResult
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import coil.ImageLoader
import coil.decode.DataSource
import coil.request.SuccessResult
import com.ferrex.android.core.admin.AdminIdentity
import com.ferrex.android.core.admin.SampleServer
import com.ferrex.android.core.admin.ServerSample
import com.ferrex.android.core.admin.ServerSample.answer
import com.ferrex.android.core.admin.ServerSample.playback
import com.ferrex.android.core.admin.ServerWatch
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.ui.artwork.ArtworkUi
import com.ferrex.android.ui.artwork.LocalArtworkUi
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.time.Duration
import java.util.Base64
import java.util.TimeZone
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.SocketPolicy
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowDialog

/**
 * The account page and the Server screen as an administrator uses them, in the frame of the phone and
 * with a server that answers. With FERREX_CHANNEL_CAPTURE_DIR set, their pictures are kept there, one
 * for each screen that there is to scroll through.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "en-rGB-w411dp-h914dp-420dpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneServerScreenTest {
    private val zone = TimeZone.getDefault()
    @Before fun before() = TimeZone.setDefault(TimeZone.getTimeZone("GMT+1"))
    @After fun after() = TimeZone.setDefault(zone)

    private val administrator = "/users/self/permissions" to
        { answer("""{"user_id":"self","roles":[{"id":"role","name":"admin"}],"permissions":{"libraries:scan":true}}""") }

    private fun noConsole(server: SampleServer) =
        "The server shows no console at ${server.address}, where settings, backups, people and logs would be. " +
            "It may need an update, or a proxy in front of it may let only the apps through."

    private fun server(vararg more: Pair<String, () -> MockResponse>, direct: ServerConfig? = null) =
        SampleServer(administrator, *more, direct = direct)
    private fun troubled(direct: ServerConfig? = null) = server(
        "/admin/health" to { answer(ServerSample.health) },
        "/admin/playback" to { answer(playback(ServerSample.anna, ServerSample.ben, ServerSample.clara)) },
        "/admin/libraries" to { answer(ServerSample.libraries(ServerSample.scan("running"))) },
        "/admin/jobs" to { answer(ServerSample.jobs) },
        direct = direct,
    )

    @Test fun theSignLeadsToTheScreenAndSomebodyIsStoppedAfterAYes() = troubled().use { server ->
        server.answers["/admin/playback/stop"] = {
            server.answers["/admin/playback"] = { answer(playback(ServerSample.anna, ServerSample.clara)) }
            answer(playback(ServerSample.anna, ServerSample.clara))
        }
        Screen(server, PhoneShellDestination.Home).use { screen ->
            screen.until("Two things need you on the server")
            screen.capture("server-sign-home")
            screen.tap("Connection status, open Account")
            screen.tap("Server")
            screen.until("Running. Two things need you.")
            for (words in listOf("A folder of Series does not answer", "3 people are watching", "Anna · Living room",
                "The connection carries 18 Mb/s", "0:06:20 of 1:57:00", "Scanning, 312 of 1,204 folders", "Paddington 2 (2017)",
                "6 running, 212 waiting", "14 jobs failed", "Open the whole console")) screen.until(words)
            assertFalse("the scan is told by its library", screen.displays("Reading folders"))
            screen.capture("server-trouble")

            screen.tap("Stop Spirited Away for Ben")
            screen.until("Ben sees that an administrator stopped it, and can start it again in a minute.")
            screen.capture("server-stop", at = "Cancel")
            screen.tap("Cancel")
            assertEquals(0, server.count("/admin/playback/stop", "POST"))
            screen.tap("Stop Spirited Away for Ben")
            screen.tap("server.stop.yes")
            screen.until("2 people are watching")
            assertFalse(screen.displays("Spirited Away"))
            screen.until("Stopped")
            screen.capture("server-stopped", at = "Stopped")
            assertEquals(1, server.count("/admin/playback/stop", "POST"))
        }
    }

    @Test fun theSignIsOnTheMenuWhereAccountHasNoIcon() = troubled().use { server ->
        for ((size, name) in listOf(1f to "server-sign", 2f to "server-sign-largest")) {
            RuntimeEnvironment.setFontScale(size)
            Screen(server, PhoneShellDestination.Libraries).use { screen ->
                screen.until("Two things need you on the server")
                screen.capture("$name-menu")
                screen.tap("Open navigation")
                screen.until("Close navigation")
                screen.capture("$name-drawer")
                screen.tap("Account")
                screen.until("Two things need you")
                screen.capture("$name-account", at = "Two things need you")
            }
        }
    }

    @Test fun aCalmServerSaysSoAndLeadsToItsConsole() = server(
        "/admin/health" to { answer(ServerSample.well) },
        "/admin/playback" to { answer(playback()) },
        "/admin/libraries" to { answer(ServerSample.libraries()) },
        "/admin/jobs" to { answer(ServerSample.idle) },
    ).use { server ->
        for ((size, name) in listOf(1f to "server-calm", 1.5f to "server-calm-150")) {
            RuntimeEnvironment.setFontScale(size)
            Screen(server).use { screen ->
                screen.until("How it is, who is watching and what it does")
                screen.tap("Server")
                for (words in listOf("Everything is well.", "Nobody is watching", "Nothing to do")) screen.until(words)
                screen.capture(name)
                screen.tap("Open the whole console")
                val opened = screen.opened()
                assertEquals(Intent.ACTION_VIEW, opened?.action)
                assertEquals("${server.address}/", opened?.dataString)
            }
        }
    }

    @Test fun aScanPausesAndGoesOn() = troubled().use { server ->
        val pressed = CountDownLatch(1)
        server.answers["/admin/libraries/${ServerSample.id(20)}/scan"] = {
            pressed.await(25, TimeUnit.SECONDS)
            server.answers["/admin/libraries"] = { answer(ServerSample.libraries(ServerSample.scan("paused"))) }
            answer("null")
        }
        Screen(server).use { screen ->
            screen.tap("Server")
            screen.tap("Pause the scan of Films")
            for (words in listOf("Pause the scan of Films", "Stop the scan of Films"))
                assertTrue("$words waits for the answer", SemanticsProperties.Disabled in screen.button(words).config)
            screen.capture("server-pausing", at = "Stop the scan of Films")
            pressed.countDown()
            for (words in listOf("Paused at 312 of 1,204 folders", "Go on with the scan of Films")) screen.until(words)
            screen.capture("server-paused", at = "Go on with the scan of Films")
        }
    }

    @Test fun aServerThatStopsAnsweringIsShownAsItWas() = troubled().use { server ->
        Screen(server).use { screen ->
            screen.tap("Server")
            for (words in listOf("Running. Two things need you.", "3 people are watching", "Paddington 2 (2017)", "14 jobs failed"))
                screen.until(words)
            for (path in server.answers.keys) if (path.startsWith("/admin/")) server.answers[path] = {
                MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
            }
            screen.until("The server does not answer since 19:58. This is how it was then.", step = 1_000)
            assertTrue(screen.displays("Spirited Away"))
            screen.capture("server-lost")
        }
        Screen(server).use { screen ->
            screen.tap("Server")
            screen.until("The server does not answer. This fills in as soon as it is back.")
            screen.capture("server-never-answered")
        }
    }

    @Test fun aDirectConnectionLeavesTheConsoleToAComputer() = ServerConfig().use { direct ->
        val link = """{"version":1,"server_id":"11111111-2222-4333-8444-555555555555",""" +
            """"endpoint_key":"${"11".repeat(32)}","addresses":["127.0.0.1:9"]}"""
        direct.setUrl("ferrex://connect/v1/" + Base64.getUrlEncoder().withoutPadding().encodeToString(link.toByteArray()))
        troubled(direct).use { server ->
            Screen(server).use { screen ->
                screen.tap("Server")
                for (words in listOf("Settings, backups, people and logs are in the server's console. This app reaches the server " +
                    "through a direct connection, which no browser can use. Open the console on a computer in its network.",
                    "The last backup could not be made", "Check again")) screen.until(words)
                assertFalse(screen.displays("Open setting"))
                assertFalse(screen.displays("Open the whole console"))
                assertEquals("nobody looks for a console", 0, server.visits().size)
                screen.capture("server-direct")
            }
        }
    }

    @Test fun anOlderServerSaysOnceWhatItCannotDo() = server(
        "/admin/playback" to { answer("""{"watching":[{"user":"Anna","device":"Living room","title":"Arrival",
            "position":4350.0,"duration":7020.0,"plays":"Original","converted":false}]}""") },
    ).use { server ->
        server.console = { MockResponse().setResponseCode(404) }
        Screen(server).use { screen ->
            screen.tap("Server")
            screen.until("One person is watching")
            screen.until(noConsole(server))
            screen.capture("server-older")
            assertEquals("for how it is, and for scans and jobs together", 2, screen.count("This server cannot do that yet"))
            assertFalse("nobody can be stopped there", screen.displays("Stop Arrival for Anna"))
        }
    }

    @Test fun nothingLeadsToAConsoleThatIsNotThere() = troubled().use { server ->
        server.console = { MockResponse().setResponseCode(404) }
        Screen(server).use { screen ->
            screen.tap("Server")
            for (words in listOf(noConsole(server), "The last backup could not be made", "Check again")) screen.until(words)
            assertFalse(screen.displays("Open setting"))
            assertFalse(screen.displays("Open the whole console"))
        }
    }

    @Test fun aRemedyThatOnlyTheConsoleHasOpensItsPage() = troubled().use { server ->
        Screen(server).use { screen ->
            screen.tap("Server")
            screen.until("Open setting")
            screen.tap("Open setting")
            assertEquals("${server.address}/#settings", screen.opened()?.dataString)
            assertNull("one press, one page", screen.opened())
        }
    }

    @Test fun nothingIsLostWithLargeText() = troubled().use { server ->
        for ((size, name) in listOf(1.5f to "server-trouble-150", 2f to "server-largest-text")) {
            RuntimeEnvironment.setFontScale(size)
            Screen(server).use { screen ->
                screen.tap("Server")
                screen.until("Running. Two things need you.")
                for (words in listOf("Check again", "Open setting", "Stop Arrival for Anna", "Pause the scan of Films",
                    "Stop the scan of Films", "Try again", "Open the whole console")) {
                    val button = screen.button(words)
                    val (left, wide) = button.positionInRoot.x to button.size.width
                    assertTrue("$words begins at $left and is $wide wide", left >= 0f && left + wide <= screen.width)
                }
                screen.capture(name)
                assertEquals("no text is cut at $size", emptyList<String>(), screen.cut())
                screen.tap("Stop Spirited Away for Ben")
                screen.capture("$name-stop", at = "Cancel")
                assertEquals("no text of the question is cut at $size", emptyList<String>(), screen.cut())
                screen.tap("Cancel")
            }
        }
    }

    @Config(qualifiers = "en-rGB-w1280dp-h800dp-land-xhdpi")
    @Test fun aTabletKeepsTheWayThereBesideIt() = troubled().use { server ->
        Screen(server).use { screen ->
            screen.until("Overview")
            screen.tap("Server")
            screen.until("Running. Two things need you.")
            assertTrue(screen.displays("Overview"))
            screen.capture("server-tablet")
        }
    }

    /** Runs the composition, its effects and the requests of real threads, one frame after the other. */
    private inner class Screen(server: SampleServer, start: PhoneShellDestination = PhoneShellDestination.AccountServer) : AutoCloseable {
        private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val root get() = activity.get().window.decorView
        private val metrics = activity.get().resources.displayMetrics
        val width = metrics.widthPixels
        /** Lists only have what is in view, so all of the page is in view while a test looks at it. */
        private val everything = 4 * metrics.heightPixels
        private var height = everything
        private val clock = BroadcastFrameClock()
        private val effects = StandardTestDispatcher()
        private val recomposer = Recomposer(effects + clock)
        private val runner = CoroutineScope(effects + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        private var frame = 0L
        /** Drawing brings artwork in, also where nobody looks. */
        private val sketch = Bitmap.createBitmap(width / 8, height / 8, Bitmap.Config.ARGB_8888)

        init {
            val origin = server.identity.origin
            val session = testSession(origin, CurrentUser("self", "anna", "Anna"))
            val identity = AdminIdentity(origin, "self", session.sessionKey)
            val transport = server.transport(identity)
            // The household of the sample lives on one evening.
            ViewModelProvider(activity.get(), viewModelFactory {
                initializer { ServerWatch(transport, identity) { ServerSample.NOW } }
            })[serverWatchKey(identity), ServerWatch::class.java]
            activity.get().setContent(parent = recomposer) {
                var destination by remember { mutableStateOf(start) }
                val watch = rememberServerWatch(session, transport)
                ServerGlance(watch, online = true)
                Artwork {
                    FerrexTheme {
                        AuthenticatedPhoneShell(destination, { destination = it }, connection = session.connectionRecoveryUi(),
                            serverCalls = watch.calls) { padding ->
                            if (destination == PhoneShellDestination.AccountServer) PhoneAccountWorkspace(session, transport, padding,
                                {}, {}, {}, {}, {}, {}, null, {}, null, session.connectionRecoveryUi(), LibraryFreshness.Empty)
                        }
                    }
                }
            }
            activity.visible()
            root.dispatchWindowFocusChanged(true)
            settle()
        }

        /** A question lies in a window of its own. */
        private fun question(): View? = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window?.decorView

        private fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()

        fun settle() = repeat(6) {
            Snapshot.sendApplyNotifications()
            effects.scheduler.runCurrent()
            clock.sendFrame(++frame * 32_000_000L)
            effects.scheduler.runCurrent()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            for (view in listOfNotNull(root, question())) {
                views(view).forEach { it.forceLayout() }
                // Android tries 320dp for a question first, and that is enough. It is never higher than the device.
                val (wide, high, mode) = if (view === root) Triple(width, height, View.MeasureSpec.EXACTLY)
                    else Triple((320 * metrics.density).toInt(), metrics.heightPixels, View.MeasureSpec.AT_MOST)
                view.measure(View.MeasureSpec.makeMeasureSpec(wide, mode), View.MeasureSpec.makeMeasureSpec(high, mode))
                view.layout(0, 0, view.measuredWidth, view.measuredHeight)
            }
            draw(Canvas(sketch).apply { scale(1 / 8f, 1 / 8f) })
        }

        private fun draw(canvas: Canvas) {
            canvas.drawColor(Color.BLACK)
            root.draw(canvas)
            question()?.let {
                canvas.drawColor(0x99000000.toInt())
                canvas.translate((width - it.width) / 2f, (height - it.height) / 2f)
                it.draw(canvas)
            }
        }

        private fun owners(): List<SemanticsOwner> = listOfNotNull(root, question()).flatMap(::views).mapNotNull { view ->
            view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }?.invoke(view) as? SemanticsOwner
        }
        private fun tree(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::tree)
        private fun nodes() = owners().flatMap { tree(it.rootSemanticsNode) }

        /** The closed drawer waits outside of the window. */
        private fun SemanticsNode.isInView() = boundsInRoot.let { it.height > 0 && it.right > 0 && it.left < width }

        /** Texts that have less room than they need. */
        fun cut(): List<String> = owners().flatMap { tree(it.unmergedRootSemanticsNode) }.filter { it.isInView() }.mapNotNull { node ->
            val layouts = mutableListOf<TextLayoutResult>()
            node.config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(layouts)
            layouts.firstOrNull { it.didOverflowHeight }?.layoutInput?.text?.text
        }

        private fun SemanticsNode.says(words: String) =
            config.getOrNull(SemanticsProperties.Text)?.any { it.text == words } == true ||
                config.getOrNull(SemanticsProperties.ContentDescription)?.any { it == words } == true ||
                config.getOrNull(SemanticsProperties.TestTag) == words

        fun displays(words: String) = nodes().any { it.says(words) && it.isInView() }
        fun count(words: String) = nodes().count { it.config.getOrNull(SemanticsProperties.Text)?.singleOrNull()?.text == words }

        /** Waits for [words], while [step] milliseconds go by at each look. */
        fun until(words: String, step: Long = 0) {
            val end = System.nanoTime() + 20_000_000_000
            while (!displays(words)) {
                if (System.nanoTime() > end) {
                    capture("missing")
                    error("\"$words\" never came. There is " +
                        nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text })
                }
                Thread.sleep(5)
                effects.scheduler.advanceTimeBy(step)
                settle()
            }
        }

        fun button(words: String): SemanticsNode {
            until(words)
            return nodes().first { it.says(words) && it.isInView() && it.config.getOrNull(SemanticsActions.OnClick) != null }
        }

        fun tap(words: String) {
            val button = button(words)
            assertFalse(words, SemanticsProperties.Disabled in button.config)
            assertTrue(words, button.config[SemanticsActions.OnClick].action!!.invoke())
            settle()
        }

        fun opened(): Intent? = Shadows.shadowOf(activity.get()).nextStartedActivity

        /** Keeps what the device shows: screen after screen to the end of the page, or only the one that has all of [at]. */
        fun capture(name: String, at: String? = null) {
            val folder = File(System.getenv("FERREX_CHANNEL_CAPTURE_DIR") ?: return).apply { mkdirs() }
            height = metrics.heightPixels
            for (screen in 1..20) {
                rest()
                val here = at != null && nodes().any { it.says(at) && it.boundsInRoot.height > it.size.height - 1 }
                if (here || at == null) keep(File(folder, if (here || screen == 1) "$name.png" else "$name-$screen.png"))
                if (here || !scrollOn()) break
            }
            height = everything
            settle()
        }

        /** Until the account page has the answer to its own request, and nothing moves any more. */
        private fun rest() {
            for (look in 1..1_000) {
                if (nodes().none { it.says("Refresh") && SemanticsProperties.Disabled in it.config }) break
                Thread.sleep(5)
                settle()
            }
            repeat(5) { settle() }
        }

        private fun keep(file: File) {
            val image = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
            draw(Canvas(image))
            file.outputStream().use { image.compress(Bitmap.CompressFormat.PNG, 100, it) }
            image.recycle()
        }

        /** False at the end of the page. */
        private fun scrollOn(): Boolean {
            val page = nodes().filter { SemanticsProperties.VerticalScrollAxisRange in it.config }.maxByOrNull { it.size.width } ?: return false
            val range = page.config[SemanticsProperties.VerticalScrollAxisRange]
            return range.value() < range.maxValue() &&
                page.config[SemanticsActions.ScrollBy].action!!.invoke(0f, page.size.height * .85f)
        }

        override fun close() {
            recomposer.cancel()
            runner.cancel()
            effects.scheduler.runCurrent()
            activity.pause().stop().destroy()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
            sketch.recycle()
        }
    }

    /** Pictures that nobody has the rights to: colours of an evening, another one for each film. */
    @Composable
    private fun Artwork(content: @Composable () -> Unit) {
        val artwork = remember {
            val keys = (1..3).map { ImageRequestKey(ServerSample.id(it), BrowseImageCategory.Backdrop, BackdropImageSize.W300) }
            val loader = ImageLoader.Builder(RuntimeEnvironment.getApplication())
                .dispatcher(Dispatchers.Unconfined).interceptorDispatcher(Dispatchers.Unconfined)
                .components { add(coil.intercept.Interceptor { chain ->
                    val number = (chain.request.data as String).substringAfterLast('/').toInt()
                    SuccessResult(BitmapDrawable(chain.request.context.resources, evening(number)), chain.request, DataSource.MEMORY)
                }) }.build()
            ArtworkUi(null, keys.withIndex().associate { (at, key) ->
                key to ImageResolution.Ready(key, "https://films.invalid/$at", "token")
            }, loader, mutableMapOf())
        }
        CompositionLocalProvider(LocalArtworkUi provides artwork, content = content)
    }

    private fun evening(number: Int): Bitmap = Bitmap.createBitmap(320, 180, Bitmap.Config.ARGB_8888).also { picture ->
        val (sky, ground) = listOf(0xFF27566B to 0xFFE0A458, 0xFF5B2A5E to 0xFFE27D60, 0xFF1F4E3D to 0xFFB8C480)[number]
        val paint = Paint().apply {
            shader = LinearGradient(0f, 0f, 0f, 180f, sky.toInt(), ground.toInt(), Shader.TileMode.CLAMP)
        }
        Canvas(picture).apply {
            drawPaint(paint)
            drawCircle(230f, 70f, 26f, Paint().apply { color = 0xCCFFF3D6.toInt() })
        }
    }
}
