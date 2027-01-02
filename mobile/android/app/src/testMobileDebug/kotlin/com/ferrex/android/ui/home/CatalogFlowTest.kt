@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.home

import android.app.Application
import android.os.Looper
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.media3.datasource.DataSpec
import androidx.media3.common.C
import androidx.media3.extractor.DefaultExtractorInput
import androidx.media3.extractor.DummyTrackOutput
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.mp4.Mp4Extractor
import androidx.media3.extractor.mkv.MatroskaExtractor
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.admin.AdminIdentity
import com.ferrex.android.core.admin.AdminTransport
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.ui.admin.PhoneAccountWorkspace
import com.ferrex.android.ui.composeOwners
import com.ferrex.android.ui.forceLayoutTree
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCredentials
import com.ferrex.android.core.collections.OkHttpCollectionOccurrenceResolver
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.playback.CatalogDataSource
import com.ferrex.android.ui.player.CatalogPlayer
import com.ferrex.android.ui.preorder
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.presentation.core.CatalogRoute
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import okio.Buffer
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import java.io.File
import java.time.Duration
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/** The real Compose rows drive the account-bound transport and Rust handles.
 * A loopback server supplies controlled races, a real test film and receipts. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w411dp-h891dp-xhdpi")
@LooperMode(LooperMode.Mode.PAUSED)
class CatalogFlowTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-" + n.toString().padStart(12, '0')
    private val user = id(1)
    private val host = id(2)
    private val library = id(3)
    private val clip = id(4)
    private val edition = id(5)
    private val variant = id(6)
    private val part = id(7)
    private val asset = id(8)
    private val lease = id(9)
    private val other = id(10)
    private val base = "/api/v1/catalog"
    private val target = """{"library":"$library","item":"$clip"}"""
    private val scope = """"account_id":"$user","server_id":"$host","policy_revision":2,"corpus_revision":3"""
    private val folder = """{"id":"$library","name":"Journeys","family":"personal_videos","enabled":true,"private":true}"""
    private val video = File(requireNotNull(System.getProperty("ferrex.testFilm"))).readBytes()
    private val active = AtomicBoolean(true)
    private var created: String? = null
    private var stale = false

    private fun client(server: MockWebServer, empty: Boolean): CatalogBrowser {
        val url = server.url("/").toString().trimEnd('/')
        val route = RouteRestoreBinding(RouteRestoreIdentity(url, user, "login", host), "session", "scope", 7,
            if (empty) emptySet() else setOf(library))
        val network = CatalogNetwork(LibraryIndexBinding(route, 2, 3),
            OkHttpLibraryIndexTransport { LibraryIndexCredentials("tester", active::get) })
        return CatalogBrowser(network, { if (it == null) stale = true else created = it },
            { _, _, _, _ -> error("A private clip cannot use the movie resolver") }, {})
    }
    private fun json(value: String) = MockResponse().setHeader("x-ferrex-catalog-version", "1")
        .setBody("""{"status":"success","data":{"version":"1","scope":{$scope},"value":$value}}""")

    private fun management(browser: CatalogBrowser, refresh: () -> Unit): Screen {
        val binding = browser.network.binding
        val session = testSession(binding.origin, CurrentUser(user, "owner"))
        val identity = AdminIdentity(binding.origin, user, session.sessionKey)
        val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("tester") }
        val admin = AdminTransport(okhttp3.OkHttpClient.Builder().addInterceptor(auth).build(), auth) { identity }
        val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("tester", active::get) }
        return Screen(browser) {
            PhoneAccountWorkspace(session, admin, androidx.compose.foundation.layout.PaddingValues(),
                {}, {}, {}, {}, {}, {}, null, {}, null, session.connectionRecoveryUi(), LibraryFreshness.Empty,
                binding, transport, refresh)
        }
    }

    private class Screen(private val browser: CatalogBrowser, render: Boolean = false,
                         admin: (@Composable () -> Unit)? = null) : AutoCloseable {
        private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frames = BroadcastFrameClock()
        private val main = CoroutineScope(Dispatchers.Main.immediate)
        private val composer = Recomposer(main.coroutineContext + frames)
        private val canvas = android.graphics.Canvas()
        private var tick = 0L
        init {
            main.launch(frames) { composer.runRecomposeAndApplyChanges() }
            activity.get().setContent(parent = composer) {
                val screen by browser.state.collectAsState()
                val visit = screen.visit
                FerrexTheme {
                    val playing = screen.playback
                    val libraries = rememberLibraryActions(browser)
                    if (admin != null) admin()
                    else if (render && playing != null) {
                        CatalogPlayer(playing, screen.detail?.summary?.title.orEmpty(), null,
                            // This JVM has no Android FFmpeg binary. Keep the real
                            // ExoPlayer loader, data source and access watchdog.
                            renderers = { androidx.media3.exoplayer.DefaultRenderersFactory(it) },
                            back = { main.launch { browser.act(visit, CatalogCommand.Back) } },
                            revoke = { if (browser.state.value.playback === playing) browser.revoke() })
                    } else if (playing == null) {
                        if (screen.selected == null) {
                            LibraryPickerRows(libraryChoices(emptyList(), screen), null) { row ->
                                libraries.select(requireNotNull(row.folder))
                            }
                        } else PersonalLibraryGrid(libraries, 2, PhoneLibraryViewMode.Posters)
                    }
                }
            }
            activity.visible()
            settle()
        }
        private fun settle() {
            val root = activity.get().window.decorView
            // Use the activity's viewport for every frame. Switching between
            // Robolectric's window and a fixed size during navigation clamps
            // the last row to the smaller grid's maximum scroll position.
            val width = root.width.takeIf { it > 0 } ?: root.resources.displayMetrics.widthPixels
            val height = root.height.takeIf { it > 0 } ?: root.resources.displayMetrics.heightPixels
            val end = System.nanoTime() + 10_000_000_000
            val looper = Shadows.shadowOf(Looper.getMainLooper())
            do {
                // HTTP uses real worker threads. Pace animation frames
                // instead of fast-forwarding across the access deadline.
                if (browser.state.value.busy) {
                    if (System.nanoTime() > end) error("Timed out waiting for the browser")
                    Thread.sleep(10)
                }
                repeat(4) {
                    Snapshot.sendApplyNotifications()
                    looper.idleFor(Duration.ofMillis(20))
                    frames.sendFrame(++tick * 20_000_000L)
                    // BoxWithConstraints and nested lazy layouts subcompose on
                    // measure. Give route replacements a complete frame.
                    root.forceLayoutTree()
                    root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                    root.layout(0, 0, width, height)
                    root.draw(canvas)
                }
            } while (browser.state.value.busy)
        }
        fun until(condition: () -> Boolean) {
            // Advance Compose, the lifecycle watchdog and Media3's application
            // looper. The loader and the mock server have their own threads.
            repeat(150) {
                settle()
                if (condition()) return
                Thread.sleep(10)
            }
            error("The player did not reach the expected state")
        }
        private fun nodes(): List<SemanticsNode> {
            settle()
            return activity.get().window.decorView.composeOwners().first().rootSemanticsNode.preorder()
        }
        fun tap(text: String) {
            // A completed scan inserts the result before the buttons.
            // Wait for LazyColumn to measure and publish the new semantics.
            repeat(70) { attempt ->
                val tree = nodes()
                val button = tree.singleOrNull { node ->
                    node.config.getOrNull(SemanticsActions.OnClick) != null &&
                        (node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == text } == true ||
                            node.config.getOrNull(SemanticsProperties.ContentDescription)?.any { it.startsWith("$text,") } == true)
                }
                if (button != null && button.config.getOrNull(SemanticsProperties.Disabled) == null) {
                    assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
                    settle()
                    return
                }
                if (attempt == 12 && button == null && text == "Add library") {
                    tree.firstNotNullOfOrNull { it.config.getOrNull(SemanticsActions.ScrollBy) }
                        ?.action?.invoke(0f, 1200f)
                }
                Thread.sleep(5)
            }
            val labels = nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }
            error("Missing enabled button $text. Found $labels, ${nodes().size} nodes, ${composer.currentState.value}, message ${browser.state.value.notice}")
        }
        fun displays(label: String): Boolean = nodes().any { node ->
            node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true
        }

        fun scrollToVideo(index: Int) {
            val scroll = nodes().firstNotNullOf { it.config.getOrNull(SemanticsActions.ScrollToIndex) }
            assertTrue(scroll.action!!.invoke(index))
            settle()
        }

        fun videoBounds(title: String): androidx.compose.ui.geometry.Rect {
            // Compare the visible card in the window on both visits.
            val card = nodes().single { node ->
                node.config.getOrNull(SemanticsActions.OnClick) != null &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription)?.any {
                        it.startsWith("$title,")
                    } == true
            }
            return card.boundsInRoot.also { assertTrue("Video must be visible", it.width > 0 && it.height > 0) }
        }

        fun type(name: String) {
            val entry = nodes().single { it.config.getOrNull(SemanticsActions.SetText) != null }
            assertTrue(entry.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(name)))
            settle()
        }
        override fun close() {
            activity.pause().stop().destroy()
            composer.cancel()
            main.cancel()
        }
    }

    private fun directory(exists: Boolean): MockResponse {
        val ids = if (exists) "\"" + library + "\"" else ""
        val folders = if (exists) folder else ""
        return json("""{"access":{$scope,"permitted_library_ids":[$ids],"verified_at":"2026-01-01T00:00:00Z","expires_at":"2026-01-02T00:00:00Z"},
            "libraries":[$folders],"controls":{"create":true,"scan":true,"owned":[$ids]}}""")
    }

    @Test fun oldServersAndAnExpiredLoginCannotFillTheDirectory() {
        MockWebServer().use { server ->
            val browser = client(server, false)
            for (incompatible in listOf(
                MockResponse().setResponseCode(404),
                MockResponse().setResponseCode(426),
                directory(true).setHeader("x-ferrex-catalog-version", "2"),
            )) {
                server.enqueue(directory(true))
                runBlocking { browser.start() }
                assertEquals(library, browser.state.value.libraries.single().id)
                server.enqueue(incompatible)
                runBlocking { browser.act(browser.state.value.visit, CatalogCommand.Refresh) }
                val cleared = browser.state.value
                assertTrue(cleared.libraries.isEmpty())
                assertNull(cleared.controls)
                assertNull(cleared.notice)
                val film = LibraryInfo(id(50), "Movies", LibraryKind.Movies)
                assertEquals(listOf(film.name), libraryChoices(listOf(film), cleared).map { it.name })
                assertFalse(LibraryTypeChoice.PersonalVideos in LibraryTypeChoice.offered(cleared))
            }
            browser.close()
        }

        for (changedAccount in listOf(false, true)) {
            val entered = java.util.concurrent.CountDownLatch(1)
            val release = java.util.concurrent.CountDownLatch(1)
            MockWebServer().use { server ->
                server.dispatcher = object : Dispatcher() {
                    override fun dispatch(request: RecordedRequest): MockResponse {
                        if (request.path == "$base/libraries") return directory(true)
                        if (request.path != "$base/page") return MockResponse().setResponseCode(400)
                        entered.countDown()
                        if (!release.await(10, java.util.concurrent.TimeUnit.SECONDS)) return MockResponse().setResponseCode(504)
                        return json("""{"library":"$library","revision":1,"entries":[
                            {"target":$target,"kind":"personal.video","title":"Lake","revision":1,"available":true}]}""")
                    }
                }
                val browser = client(server, false)
                runBlocking {
                    browser.start()
                    val pending = async(start = CoroutineStart.UNDISPATCHED) {
                        browser.act(browser.state.value.visit, CatalogCommand.Go(CatalogRoute.Titles(library)))
                    }
                    try {
                        assertTrue(withContext(Dispatchers.IO) { entered.await(6, java.util.concurrent.TimeUnit.SECONDS) })
                        if (changedAccount) active.set(false)
                        else browser.act(browser.state.value.visit, CatalogCommand.Back)
                    } finally { release.countDown() }
                    pending.await()
                }
                val result = browser.state.value
                assertEquals(CatalogRoute.Libraries, result.visit.route)
                assertFalse(result.busy)
                assertNull(result.page)
                assertNull(result.detail)
                assertNull(result.playback)
                assertEquals(changedAccount, result.libraries.isEmpty())
                browser.close()
            }
        }
    }

    /** A restart can meet the very first read. Its warning must not stay once the server is back. */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test fun librariesThatCouldNotBeReadAreReadAgainOnceTheServerIsBack() {
        MockWebServer().use { server ->
            val url = server.url("/").toString().trimEnd('/')
            val binding = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity(url, user, "login", host), "session", "scope", 7,
                setOf(library)), 2, 3)
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("tester", active::get) }
            var returns by mutableLongStateOf(0)
            var shown: CatalogScreen? = null
            server.enqueue(MockResponse().setResponseCode(503))
            com.ferrex.android.ui.RenderedScreen(720, 1280, television = false) {
                CompositionLocalProvider(com.ferrex.android.ui.components.LocalRestorations provides returns) {
                    val libraries = rememberPersonalLibraries(binding, transport) { fail("Unexpected re-verification") }
                    val screen = libraries?.screen
                    SideEffect { shown = screen }
                }
            }.use { rendered ->
                fun until(done: () -> Boolean) {
                    val end = System.nanoTime() + 10_000_000_000L
                    while (!done()) {
                        check(System.nanoTime() < end) { "Not reached: $shown" }
                        Thread.sleep(5)
                        rendered.advanceFrames(2)
                    }
                }
                until { shown?.notice != null }
                assertTrue(shown!!.libraries.isEmpty())
                repeat(30) { rendered.settle() }
                assertEquals("it does not ask by itself", 1, server.requestCount)
                server.enqueue(directory(true))
                returns++
                until { shown?.libraries?.isNotEmpty() == true }
                assertNull(shown!!.notice)
                assertEquals(2, server.requestCount)
            }
        }
    }

    @Test fun backRechecksTheSelectedPageAndSwitchingStartsAFreshGrid() {
        MockWebServer().use { server ->
            val beach = id(41)
            val first = """{"library":"$library","revision":1,"entries":[{"target":{"library":"$library","item":"$beach"},
                "kind":"personal.video","title":"Beach","revision":1,"available":true}],
                "next":{"library":"$library","revision":1,"after":"$beach"}}"""
            val lake = """{"target":$target,"kind":"personal.video","title":"Lake","revision":1,"available":true}"""
            val otherVideos = (1..11).joinToString(",") { index ->
                """{"target":{"library":"$library","item":"${id(100 + index)}"},
                    "kind":"personal.video","title":"Frame $index","revision":1,"available":true}"""
            }
            val second = """{"library":"$library","revision":1,"entries":[$otherVideos,$lake]}"""
            server.enqueue(directory(true))
            server.enqueue(json(first))
            server.enqueue(json(second))
            server.enqueue(json("""{"summary":$lake,"orderings":[],"renditions":[],
                "credits":[],"more_credits":false,"artwork":[]}"""))
            server.enqueue(json(second))
            server.enqueue(json(first))
            val browser = client(server, false)
            runBlocking { browser.start() }
            val folder = browser.state.value.personalLibraries.single()
            runBlocking { browser.select(folder) }
            Screen(browser).use { ui ->
                ui.tap("Next")
                ui.scrollToVideo(11)
                val opened = ui.videoBounds("Lake")
                ui.tap("Lake")
                assertEquals("Lake", browser.state.value.detail?.summary?.title)
                ui.tap("Back")
                assertTrue(browser.state.value.earlier)
                assertEquals("Lake", browser.state.value.page?.titles?.last()?.title)
                assertEquals(opened, ui.videoBounds("Lake"))
            }
            runBlocking {
                browser.deselect()
                browser.select(folder)
                assertFalse(browser.state.value.earlier)
                assertEquals("Beach", browser.state.value.page?.titles?.single()?.title)
            }
            assertEquals(6, server.requestCount)
            val reads = List(6) { server.takeRequest() }
            assertEquals(reads[2].body.readUtf8(), reads[4].body.readUtf8())
            assertEquals(reads[1].body.readUtf8(), reads[5].body.readUtf8())
            browser.close()
        }
    }

    @Test fun aTemporaryLibraryCheckKeepsTheEditorButARefusalStillRevokesIt() = runBlocking {
        MockWebServer().use { server ->
            val browser = client(server, false)
            fun folders() = json("""{"result":"folders","parent":"","more":false,"entries":[{"name":"Trips","selectable":true}]}""")
            server.enqueue(directory(true))
            browser.start()
            server.enqueue(folders())
            browser.act(browser.state.value.visit, CatalogCommand.Go(CatalogRoute.Create))
            val editor = browser.state.value
            assertEquals(CatalogRoute.Create, editor.visit.route)
            for (response in listOf(MockResponse().setResponseCode(503), MockResponse().setResponseCode(429), folders())) {
                server.enqueue(response)
                browser.act(editor.visit, CatalogCommand.Check)
                assertSame(editor, browser.state.value)
                assertFalse(stale)
                assertNull(browser.state.value.notice)
            }
            server.enqueue(MockResponse().setResponseCode(403))
            browser.act(editor.visit, CatalogCommand.Check)
            assertTrue(stale)
            assertTrue(browser.state.value.libraries.isEmpty())
            assertNotNull(browser.state.value.notice)
            assertEquals(6, server.requestCount)
            server.takeRequest()
            repeat(5) {
                val body = Json.parseToJsonElement(server.takeRequest().body.readUtf8()).jsonObject
                assertEquals("folders", body.getValue("action").jsonObject.getValue("action").jsonPrimitive.content)
            }
            browser.close()
        }
    }

    @Test fun aDisconnectedLibraryProbeIsQuietOnlyWhileTheGrantIsActive() = runBlocking {
        val browser = MockWebServer().use { server ->
            val client = client(server, false)
            server.enqueue(directory(true))
            client.start()
            client
        }
        val loaded = browser.state.value
        assertTrue(loaded.libraries.isNotEmpty())
        browser.act(loaded.visit, CatalogCommand.Check)
        assertSame(loaded, browser.state.value)
        assertFalse(stale)
        active.set(false)
        browser.act(loaded.visit, CatalogCommand.Check)
        // Clear the old account's data without asking it to refresh credentials.
        assertFalse(stale)
        assertTrue(browser.state.value.libraries.isEmpty())
        assertNull(browser.state.value.controls)
        assertNotNull(browser.state.value.notice)
        browser.close()
    }

    @Test fun libraryChecksRetrySilentlyOnlyUntilTheServerConfirmsAChange() = runBlocking {
        MockWebServer().use { server ->
            val browser = client(server, false)
            server.enqueue(directory(true))
            browser.start()
            server.enqueue(json("""{"library":"$library","revision":1,"entries":[
                {"target":$target,"kind":"personal.video","title":"Lake","revision":1,"available":true}]}"""))
            browser.select(browser.state.value.personalLibraries.single())
            val titles = browser.state.value
            assertEquals(CatalogRoute.Titles(library), titles.visit.route)
            repeat(2) {
                server.enqueue(MockResponse().setResponseCode(503))
                browser.act(titles.visit, CatalogCommand.Check)
                assertSame(titles, browser.state.value)
                assertNull(browser.state.value.notice)
            }
            server.enqueue(json("""{"library":"$library","through":2,"head":2,"reset":false,
                "entries":[{"target":$target,"revision":2,"removed":false}]}"""))
            server.enqueue(MockResponse().setResponseCode(503))
            browser.act(titles.visit, CatalogCommand.Check)
            assertNull(browser.state.value.page)
            assertNotNull(browser.state.value.notice)
            browser.close()
        }
    }

    @Test fun accessProbeDoesNotStealFocusOrOverwriteNavigation() {
        val entered = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        MockWebServer().use { server ->
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "$base/libraries" -> directory(true)
                    "$base/page" -> json("""{"library":"$library","revision":1,"entries":[
                        {"target":$target,"kind":"personal.video","title":"Lake","revision":1,"available":true}]}""")
                    "$base/changes" -> {
                        entered.countDown()
                        release.await(10, java.util.concurrent.TimeUnit.SECONDS)
                        MockResponse().setResponseCode(403)
                    }
                    else -> MockResponse().setResponseCode(400)
                }
            }
            val browser = client(server, false)
            runBlocking {
                browser.start()
                browser.select(browser.state.value.personalLibraries.single())
                val titles = browser.state.value
                assertEquals(CatalogRoute.Titles(library), titles.visit.route)
                val probe = async(start = CoroutineStart.UNDISPATCHED) {
                    browser.act(titles.visit, CatalogCommand.Check)
                }
                try {
                    assertTrue(withContext(Dispatchers.IO) { entered.await(6, java.util.concurrent.TimeUnit.SECONDS) })
                    assertSame(titles, browser.state.value)
                    browser.deselect()
                } finally { release.countDown() }
                probe.await()
            }
            assertFalse(stale)
            assertEquals(CatalogRoute.Libraries, browser.state.value.visit.route)
            assertEquals(library, browser.state.value.libraries.single().id)
            browser.close()
        }
    }

    @Test fun ownerAndReturningViewerAcrossGrants() {
        var exists = false
        var shared = false
        var saved: JsonObject? = null
        var firstBody: String? = null
        val allowed = AtomicBoolean(true)
        val ambiguousRange = AtomicBoolean(false)
        val probes = java.util.concurrent.atomic.AtomicInteger()
        val mediaReads = java.util.concurrent.atomic.AtomicInteger()
        val artworkRevision = java.util.concurrent.atomic.AtomicInteger(3)
        fun jpeg(width: Int, color: Int): ByteArray {
            val bitmap = android.graphics.Bitmap.createBitmap(width, 64, android.graphics.Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(color)
            val output = java.io.ByteArrayOutputStream()
            assertTrue(bitmap.compress(android.graphics.Bitmap.CompressFormat.JPEG, 92, output))
            return output.toByteArray()
        }
        val purple = jpeg(48, android.graphics.Color.MAGENTA)
        val green = jpeg(56, android.graphics.Color.GREEN)
        val selected = """"edition":"$edition","rendition":"$variant","content":"video""""
        MockWebServer().use { server ->
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    if (request.getHeader("Authorization") != "Bearer tester") return MockResponse().setResponseCode(401)
                    if (request.path == "/api/v1/users/$user/permissions") return MockResponse().setBody(
                        """{"status":"success","data":{"user_id":"$user","permissions":{"libraries:read":true,"libraries:scan":true,"libraries:create":true}}}""")
                    // So late that the buttons of the page are there before the page is read.
                    if (request.path == "/api/v1/libraries") return MockResponse().setBody("""{"status":"success","data":[]}""")
                        .setBodyDelay(200, TimeUnit.MILLISECONDS)
                    if (request.getHeader("x-ferrex-catalog-version") != "1") return MockResponse().setResponseCode(401)
                    val body = request.body.readUtf8()
                    val art = artworkRevision.get()
                    val summary = """{"target":$target,"kind":"personal.video","title":"Lake","revision":$art,"available":true,"cover_revision":$art}"""
                    return when (request.path) {
                        "$base/libraries" -> directory(exists)
                        "$base/manage" -> {
                            val action = Json.parseToJsonElement(body).jsonObject.getValue("action").jsonObject
                            when (action.getValue("action").jsonPrimitive.content) {
                                "folders" -> json("""{"result":"folders","parent":"","more":false,"entries":[{"name":"Trips","selectable":true}]}""")
                                "create" -> {
                                    if (action["name"]?.jsonPrimitive?.content != "Journeys" ||
                                        action["roots"]?.jsonArray?.single()?.jsonPrimitive?.content != "Trips") return MockResponse().setResponseCode(422)
                                    exists = true
                                    json("""{"result":"created","library":$folder}""")
                                }
                                "scan" -> json("""{"result":"scanned","library":"$library","report":{"published":1,"inspected":1,"unchanged":0,"quarantined":0,"warnings":0,"unavailable":0}}""")
                                "people" -> json("""{"result":"people","library":"$library","more":false,"entries":[{"account_id":"$other",
                                    "username":"viewer","revision":${if (shared) 4 else 3},"shared":$shared,"eligible":true}]}""")
                                "share" -> {
                                    shared = action.getValue("shared").jsonPrimitive.boolean
                                    json("""{"result":"shared","library":"$library","account_id":"$other","shared":$shared}""")
                                }
                                else -> MockResponse().setResponseCode(422)
                            }
                        }
                        "$base/page" -> json("""{"library":"$library","revision":$art,"entries":[$summary]}""")
                        "$base/changes" -> json("""{"library":"$library","through":$art,"head":$art,"reset":false,
                            "entries":[{"target":$target,"revision":$art,"removed":false}]}""")
                        "$base/$library/$clip/artwork/cover/$art" ->
                            MockResponse().setHeader("x-ferrex-catalog-version", "1")
                                .setHeader("Content-Type", "image/jpeg")
                                .setBody(Buffer().write(if (art == 3) purple else green))
                        "$base/detail" -> json("""{"summary":$summary,"orderings":[],"renditions":[{$selected,"available":true,"whole_file":true}],
                            "credits":[],"more_credits":false,"artwork":[{"slot":"cover","width":56,"height":64,"revision":$art}]}""")
                        "$base/open" -> {
                            val position = saved?.let { """{"revision":1,"bookmark":${it["bookmark"]}}""" } ?: "null"
                            json("""{"manifest":{"target":$target,"kind":"personal.video",$selected,"revision":1,"parts":[{"id":"$part",
                                "asset":"$asset","asset_revision":1,"extent":{"kind":"whole"},"duration_ms":10000}]},"presentation":"video",
                                "delivery":"catalog_resource","position":$position,"lease":{"id":"$lease","expires_at":"2099-01-01T00:00:00Z"}}""")
                        }
                        "$base/$library/$clip/$edition/$variant/$part/1/1" -> {
                            if (!allowed.get() || request.getHeader("x-ferrex-catalog-lease") != lease) return MockResponse().setResponseCode(403)
                            val (start, end) = request.getHeader("Range")!!.removePrefix("bytes=").split("-").map(String::toInt)
                            if (end > start) mediaReads.incrementAndGet() else probes.incrementAndGet()
                            MockResponse().setResponseCode(206).setHeader("x-ferrex-catalog-version", "1")
                                .setHeader("Content-Range", "bytes $start-$end/${video.size}")
                                .apply {
                                    if (ambiguousRange.get()) addHeader("Content-Range", "bytes $start-$end/${video.size}")
                                }
                                .setHeader("Content-Type", "video/x-matroska")
                                .setBody(Buffer().write(video, start, end - start + 1))
                        }
                        "$base/position" -> {
                            saved = Json.parseToJsonElement(body).jsonObject.getValue("command").jsonObject
                            if (firstBody == null) {
                                firstBody = body
                                MockResponse().setResponseCode(503)
                            } else if (firstBody == body) {
                                json("""{"operation_id":${saved!!["operation_id"]},"revision":1}""")
                            } else MockResponse().setResponseCode(409)
                        }
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            server.start()
            val owner = client(server, true)
            var refreshed = false
            management(owner) { refreshed = true }.use { screen ->
                screen.tap("Libraries & scans")
                screen.tap("Add library")
                screen.tap("Personal Videos")
                screen.tap("Choose")
                screen.type("Journeys")
                screen.tap("Add library")
                screen.until { refreshed }
            }
            assertTrue(exists)
            owner.close()
            val browser = client(server, false)
            management(browser) { fail("Unexpected change of owner grant") }.use { screen ->
                screen.tap("Libraries & scans")
                screen.tap("Journeys")
                screen.tap("Scan folders")
                screen.until { screen.displays("Scan finished. 1 changed · 0 unchanged · 0 unavailable · 0 skipped · 0 warnings") }
                screen.tap("Manage access")
                screen.tap("Grant")
                screen.until { screen.displays("Has access") }
                assertTrue(shared)
                screen.tap("Revoke")
                screen.until { screen.displays("No access") }
                assertFalse(shared)
                screen.tap("Back")
                screen.tap("Scan folders")
                screen.until { screen.displays("Scan finished. 1 changed · 0 unchanged · 0 unavailable · 0 skipped · 0 warnings") }
                assertFalse(screen.displays("Lake"))
            }
            runBlocking { browser.start() }
            Screen(browser).use { screen ->
                screen.tap("Journeys")
                assertFalse(screen.displays("Scan folders"))
                val prior = browser.state.value
                val first = requireNotNull(prior.page).titles.single()
                runBlocking {
                    assertArrayEquals(purple, browser.cover(prior.visit, first))
                    artworkRevision.incrementAndGet()
                    browser.act(prior.visit, CatalogCommand.Check)
                    val refreshed = browser.state.value
                    val title = requireNotNull(refreshed.page).titles.single()
                    assertEquals(first.target, title.target)
                    assertNotEquals(first.coverPath, title.coverPath)
                    assertNull(browser.cover(prior.visit, first))
                    assertArrayEquals(green, browser.cover(refreshed.visit, title))
                }
                assertEquals(first.target, browser.state.value.page?.titles?.single()?.target)
                screen.tap("Lake")
                val before = android.os.SystemClock.elapsedRealtime()
                screen.tap("Play or resume")
                val time = android.os.SystemClock.elapsedRealtime() - before
                assertEquals("Initial range check after $time ms, ${browser.state.value.notice}", 1, probes.get())
            }
            val stream = requireNotNull(browser.state.value.playback) { browser.state.value.notice.orEmpty() }
            assertEquals(video.size.toLong(), stream.length)
            ambiguousRange.set(true)
            assertThrows(CatalogFailure::class.java) { runBlocking { stream.network.check(stream.plan, part) } }
            ambiguousRange.set(false)
            runBlocking(Dispatchers.IO) {
                val source = CatalogDataSource(stream.network, stream.plan, part, stream.length, stream.type, stream::current)
                assertEquals(video.size.toLong(), source.open(DataSpec(CatalogDataSource.URI)))
                val input = DefaultExtractorInput(source, 0, stream.length)
                assertTrue(MatroskaExtractor().sniff(input))
                input.resetPeekPosition()
                val bytes = ByteArray(video.size)
                input.readFully(bytes, 0, bytes.size)
                assertArrayEquals(video, bytes)
                source.close()
            }

            stream.observe(4270)
            runBlocking {
                assertFalse(stream.save(true))
                assertTrue(stream.save(true, retry = true))
            }
            assertTrue(firstBody!!.contains("4270"))
            // Simulate a long sleep without a foreground watchdog. A late
            // probe must not revive a stream whose authorization lapsed.
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(8))
            val requestsAfterSleep = server.requestCount
            assertFalse(stream.current())
            assertFalse(runBlocking { stream.confirm() })
            assertEquals(requestsAfterSleep, server.requestCount)
            browser.close()
            val returning = client(server, false)
            runBlocking {
                returning.start()
                val staleVisit = returning.state.value.visit
                returning.select(returning.state.value.personalLibraries.single())
                returning.act(staleVisit, CatalogCommand.Back)
                assertNotNull(returning.state.value.page)
                returning.act(returning.state.value.visit, CatalogCommand.Go(CatalogRoute.Detail(library, clip)))
                returning.act(returning.state.value.visit, CatalogCommand.Play(false))
            }
            val resumed = requireNotNull(returning.state.value.playback)
            assertEquals(4270L, resumed.playback.resumeMs?.toLong())
            // Mount the actual player. The loader must request media independently
            // of the one-byte access probes. No device codec is assumed here.
            val beforePlay = mediaReads.get()
            Screen(returning, render = true).use { screen ->
                screen.until { mediaReads.get() > beforePlay }
                allowed.set(false)
                screen.until { stale && returning.state.value.playback == null }
            }
            assertTrue(stale)
            assertFalse(resumed.current())
            assertNull(returning.state.value.detail)
            active.set(false)
            val prior = server.requestCount
            assertThrows(CatalogFailure::class.java) { runBlocking { resumed.network.check(resumed.plan, part) } }
            assertEquals(prior, server.requestCount)
            returning.close()
        }
    }

    // Use the same progressive range source as ExoPlayer. The JVM test
    // measures actual demuxed samples without requiring a hardware decoder.
    private fun readAfterSeek(source: CatalogDataSource, length: Long, resumeMs: Long): Long {
        val extractor = Mp4Extractor()
        val next = PositionHolder()
        var map: SeekMap? = null
        var sought = false
        var audio = 0
        var video = 0
        var sample = -1L
        val output = object : ExtractorOutput {
            override fun track(id: Int, type: Int) = object : TrackOutput by DummyTrackOutput() {
                override fun sampleMetadata(timeUs: Long, flags: Int, size: Int, offset: Int, cryptoData: TrackOutput.CryptoData?) {
                    if (!sought || size == 0 || timeUs / 1000 < resumeMs) return
                    if (type == C.TRACK_TYPE_VIDEO) {
                        video++
                        sample = timeUs / 1000
                    }
                    if (type == C.TRACK_TYPE_AUDIO) audio++
                }
            }
            override fun endTracks() = Unit
            override fun seekMap(seekMap: SeekMap) { map = seekMap }
        }
        fun openAt(position: Long): DefaultExtractorInput {
            source.close()
            val spec = DataSpec.Builder().setUri(CatalogDataSource.URI).setPosition(position).build()
            assertEquals(length - position, source.open(spec))
            return DefaultExtractorInput(source, position, length)
        }
        try {
            var input = openAt(0)
            assertTrue(extractor.sniff(input))
            input.resetPeekPosition()
            extractor.init(output)
            repeat(3000) {
                val result = extractor.read(input, next)
                if (sample >= resumeMs + 1750 && video >= 3 && audio >= 3) return sample
                if (result == Extractor.RESULT_END_OF_INPUT) error("No samples at the expected position")
                if (!sought && map != null) {
                    val seekable = requireNotNull(map)
                    assertTrue(seekable.isSeekable)
                    val point = seekable.getSeekPoints(resumeMs * 1000).first
                    assertTrue(point.position > 0 && point.timeUs <= resumeMs * 1000)
                    extractor.seek(point.position, point.timeUs)
                    input = openAt(point.position)
                    sought = true
                } else if (result == Extractor.RESULT_SEEK) input = openAt(next.position)
            }
            error("Could not reach the saved scene")
        } finally {
            extractor.release()
            source.close()
        }
    }

    // Compare the catalog plan with the ordinary movie resolver and the TV
    // FlatBuffers bundle. Both libraries have an Alpha with the same raw UUID.
    private fun checkViewing(network: CatalogNetwork, access: ContentAccessSnapshot, login: String) {
        val url = network.binding.origin
        ContentAccessAuthority.publish(url, access.accountId, access, 7)
        try {
            val authority = requireNotNull(CollectionAuthority.fromVerifiedSession(url, access.accountId, "session"))
            val statuses = java.util.concurrent.CopyOnWriteArrayList<Int>()
            val http = okhttp3.OkHttpClient.Builder().addInterceptor { chain ->
                chain.proceed(chain.request()).also { statuses.add(it.code) }
            }.build()
            val resolver = OkHttpCollectionOccurrenceResolver(http, { CollectionCredentials(authority, login) })
            val routes = mutableListOf<MediaRouteArgs>()
            for (tv in listOf(false, true)) {
                var ordinary: DetailLoadResult? = null
                statuses.clear()
                val browser = CatalogBrowser(network, { error("Unexpected authority change") },
                    { ref, library, file, current ->
                        assertNotNull(file)
                        ordinary = resolveCatalogViewing(resolver, authority, ref, library, file, current)
                        ordinary != null
                    }, {})
                try {
                    runBlocking {
                        browser.start()
                        val rows = browser.state.value.libraries
                        val folder = rows.single { it.name == if (tv) "Offline TV" else "Offline films" }
                        val indexed = LibraryInfo(folder.id, folder.name, if (tv) LibraryKind.Series else LibraryKind.Movies)
                        val choices = libraryChoices(listOf(indexed), browser.state.value)
                        assertEquals(1, choices.count { it.id == indexed.id })
                        assertTrue(choices.none { it.folder != null && !it.folder.isPrivate })
                        suspend fun go(target: CatalogRoute) = browser.act(browser.state.value.visit, CatalogCommand.Go(target))
                        suspend fun title(name: String) {
                            val item = requireNotNull(browser.state.value.page).titles.single { it.title == name }
                            go(CatalogRoute.Detail(folder.id, item.target.item))
                        }
                        go(CatalogRoute.Titles(folder.id))
                        title("Alpha")
                        if (tv) {
                            val series = requireNotNull(browser.state.value.detail).summary.target
                            assertEquals(routes.single().mediaId, series.item)
                            go(CatalogRoute.Children(folder.id, series.item, "season"))
                            title("Season 1")
                            val season = requireNotNull(browser.state.value.detail).summary.target
                            go(CatalogRoute.Children(folder.id, season.item, "episode"))
                            title("Opening")
                        }
                        browser.act(browser.state.value.visit, CatalogCommand.Play(false))
                        assertNull(browser.state.value.playback)
                        val detail = requireNotNull(ordinary) {
                            "Missing ordinary title or asset, responses $statuses, message " + browser.state.value.notice
                        }
                        if (tv) {
                            assertTrue(detail is DetailLoadResult.Episode)
                            val episode = detail as DetailLoadResult.Episode
                            assertEquals("Opening", episode.detail.title)
                            assertEquals(routes.single().mediaId, episode.detail.seriesId)
                            assertEquals(listOf(1, 2, 3), episode.siblingEpisodes.map { it.episodeNumber })
                        } else assertTrue(detail is DetailLoadResult.Movie)
                        routes.add(detail.route)
                    }
                } finally { browser.close() }
            }
            assertNotEquals(routes.first().libraryId, routes.last().libraryId)
        } finally {
            ContentAccessAuthority.publish(null, null, null, 0)
        }
    }

    /** Optional peer of the server's desktop_client_catalog_trial. Only the
     * issuing test can provide a fresh login and the measured stop time. */
    @Test fun resumeFromDesktopOverLoopback() {
        val root = System.getenv("FERREX_CATALOG_HANDOFF")
        org.junit.Assume.assumeTrue("Needs the loopback trial", !root.isNullOrEmpty())
        val handoff = File(requireNotNull(root), "returning")
        val (url, login, saved) = handoff.readLines()
        check(url.matches(Regex("http://127[.]0[.]0[.]1:[0-9]+")))
        val access = runBlocking(Dispatchers.IO) {
            com.ferrex.android.core.contentaccess.verifyContentAccess(
                okhttp3.OkHttpClient(), url, login, java.util.UUID.randomUUID().toString().replace("-", ""),
                { com.ferrex.android.core.playback.elapsedNow() }
            ).snapshot
        } ?: error("The new login could not verify access")
        val route = RouteRestoreBinding(RouteRestoreIdentity(url, access.accountId, "login", access.serverId),
            "session", "scope", 7, access.permittedLibraryIds.toSet())
        val network = CatalogNetwork(LibraryIndexBinding(route, access.policyRevision, access.corpusRevision),
            OkHttpLibraryIndexTransport { LibraryIndexCredentials(login, active::get) })
        val browser = CatalogBrowser(network, { error("Unexpected authority change") },
            { _, _, _, _ -> error("Unexpected movie") }, {})
        try {
            runBlocking { browser.start() }
            Screen(browser).use { screen ->
                screen.tap("Personal Videos")
                screen.tap("Lake")
                val state = browser.state.value
                val image = requireNotNull(runBlocking { browser.cover(state.visit, requireNotNull(state.detail).summary) })
                // The original poster was 48 wide and the watcher replacement
                // 72. A new login must see the final rescan, even on Android.
                val cover = requireNotNull(android.graphics.BitmapFactory.decodeByteArray(image, 0, image.size))
                assertEquals(84, cover.width)
                assertEquals(64, cover.height)
                screen.tap("Play or resume")
            }
            val stream = requireNotNull(browser.state.value.playback)
            assertEquals(saved.toLong(), stream.playback.resumeMs?.toLong())
            runBlocking(Dispatchers.IO) {
                val source = CatalogDataSource(network, stream.plan, stream.playback.part, stream.length, stream.type, stream::current)
                val sample = readAfterSeek(source, stream.length, saved.toLong())
                assertTrue(sample - saved.toLong() in 1750L..2000L)
                stream.observe(sample)
                assertTrue(stream.save(true))
            }
            browser.close()
            checkViewing(network, access, login)
            assertTrue(File(root, "saved").createNewFile())
        } finally { browser.close() }
    }
}
