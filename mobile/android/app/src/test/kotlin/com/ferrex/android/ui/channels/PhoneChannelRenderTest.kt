package com.ferrex.android.ui.channels

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.compose.ui.semantics.*
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.Surface
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.SideEffect
import androidx.compose.material3.Text
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.broadcast.BroadcastTransport
import com.ferrex.android.core.broadcast.AirTime
import com.ferrex.android.core.broadcast.OnAir
import com.ferrex.android.ui.broadcast.airingChoiceLabel
import com.ferrex.android.ui.broadcast.LiveBanner
import com.ferrex.android.ui.broadcast.LiveReadout
import com.ferrex.android.ui.broadcast.BroadcastScreen
import com.ferrex.android.ui.broadcast.BroadcastTab
import com.ferrex.android.ui.broadcast.rememberBroadcastDirectory
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import com.ferrex.android.core.collections.ChannelProgress
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.ui.artwork.ChannelCover
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.time.Duration
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.emptyFlow

/** Bounded authored-fixture pixel capture of production leaves, not a runtime/account journey. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneChannelRenderTest {
    // Robolectric resets Choreographer across methods. Drive recomposition and
    // layout together so the assertions observe the current, rendered form.
    private class PhoneScreen(private val height: Int = 900, content: @Composable () -> Unit) : AutoCloseable {
        private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frames = BroadcastFrameClock()
        private val scope = CoroutineScope(Dispatchers.Main.immediate)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameTime = 0L
        init {
            scope.launch(frames) { recomposer.runRecomposeAndApplyChanges() }
            activity.get().setContent(parent = recomposer, content = content)
            activity.visible()
        }
        // The broadcast guide swaps a lazy list for programme details and
        // then an editor. Give those lists real measure and draw passes.
        private val bitmap = android.graphics.Bitmap.createBitmap(
            1080, height, android.graphics.Bitmap.Config.ARGB_8888
        )
        private val canvas = android.graphics.Canvas(bitmap)
        fun settle() {
            val root = activity.get().window.decorView
            fun remeasure(view: View) {
                if (view is ViewGroup) for (index in 0 until view.childCount) remeasure(view.getChildAt(index))
                view.forceLayout()
            }
            repeat(3) {
                Snapshot.sendApplyNotifications()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
                frames.sendFrame(++frameTime * 32_000_000L)
                remeasure(root)
                root.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                root.layout(0, 0, 1080, height)
                root.draw(canvas)
            }
        }
        private fun nodes(): List<SemanticsNode> {
            settle()
            fun views(root: View): List<View> = listOf(root) + if (root is ViewGroup)
                (0 until root.childCount).flatMap { views(root.getChildAt(it)) } else emptyList()
            fun tree(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::tree)
            val owner = views(activity.get().window.decorView).firstNotNullOf { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }
            return tree(owner.rootSemanticsNode)
        }
        fun actions(label: String): List<SemanticsNode> =
            nodes().filter { node ->
                node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true ||
                    node.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(label) == true
            }

        fun awaitLabel(label: String) {
            repeat(30) { if (actions(label).isNotEmpty()) return }
            error("Timed out waiting for $label")
        }

        fun tap(label: String) {
            val node = actions(label).singleOrNull() ?: run {
                val seen = nodes().flatMap {
                    it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text }
                }
                error("Expected one $label. Visible labels: ${seen.joinToString()}")
            }
            assertNull(node.config.getOrNull(SemanticsProperties.Disabled))
            assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
            settle()
        }
        override fun close() {
            activity.pause().stop().destroy()
            bitmap.recycle()
            recomposer.cancel()
            scope.cancel()
        }
    }
    @Test(timeout = 60_000)
    fun broadcastActionsLeaveTheCentreOfTheVideoClear() {
        val earlier = AirTime(1799998200, 1800000000, "Along the Coast", "Headlands")
        val now = AirTime(1800000000, 1800003600, "Evening report")
        val air = OnAir("news", "City News", "7", 1800000300, true, false, listOf(earlier, now))
        for ((height, density, scale) in listOf(
            Triple(2350, 2.75f, 1f), Triple(2040, 3.25f, 1.6f), Triple(520, 1.5f, 1f)
        )) {
            var chosen = ""
            val info = mutableStateOf(LiveReadout("News", air, 1799999700, now, 600L, false, false))
            PhoneScreen(height) {
                androidx.compose.runtime.CompositionLocalProvider(
                    androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(density, scale)
                ) {
                    FerrexTheme {
                        Surface(Modifier.fillMaxSize()) {
                            Box {
                                LiveBanner(
                                    info.value, busy = false, recordEnabled = true, retry = false,
                                    jump = { chosen = "live" }, beginning = { chosen = "start" },
                                    switch = if (info.value.growing) null else { { direction -> chosen = "step $direction" } },
                                    record = if (info.value.growing) null else { { chosen = "record" } },
                                    dismiss = { chosen = "exit" }, onFocus = {}
                                )
                            }
                        }
                    }
                }
            }.use { screen ->
                screen.awaitLabel("Along the Coast · Headlands")
                val labels = listOf("Jump to live", "Previous channel", "Next channel", "Record now")
                val targets = labels.map { screen.actions(it).single().boundsInRoot }
                assertTrue(targets.toString(), targets.all {
                    it.left >= 0 && it.right <= 1080 && it.bottom < height / 2f && it.width >= 36 * density
                })
                assertTrue(targets.toString(), targets.zipWithNext().all { (a,b) -> a.right <= b.left && kotlin.math.abs(a.center.y - b.center.y) <= 1f })
                screen.tap("Next channel")
                assertEquals("step 1", chosen)
                screen.tap("Record now")
                assertEquals("record", chosen)
                screen.tap("Jump to live")
                assertEquals("live", chosen)
                info.value = info.value.copy(lag = 2L, at = air.now)
                screen.awaitLabel("Evening report")
                assertTrue(screen.actions("Jump to live").isEmpty())
                info.value = info.value.copy(growing = true, air = null, at = null)
                screen.awaitLabel("Beginning")
                assertTrue(screen.actions("Next channel").isEmpty())
                assertTrue(screen.actions("Record now").isEmpty())
                screen.tap("Beginning")
                assertEquals("start", chosen)
            }
        }
    }

    @Test(timeout = 60_000)
    fun broadcastLinksFollowTheCurrentLoginWithoutLeavingAnEmptyHeadingGap() {
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val server = MockWebServer()
        server.start()
        try {
            val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader().use { org.json.JSONObject(it.readText()) }
            val binding = mutableStateOf<ChannelBinding?>(null)
            val transport = BroadcastTransport(scope, { ChannelCredentials("viewer") { true } }, { false })
            PhoneScreen(height = 1900) {
                FerrexTheme {
                    val live = rememberBroadcastDirectory(transport, binding.value, true)
                    PhoneChannelDirectory(ChannelDirectoryReadModel(emptyList(), false, null, true, true),
                        androidx.compose.foundation.lazy.grid.rememberLazyGridState(), true, null, true,
                        {}, {}, {}, {}, {}, {}, GuideFilters(), {}, {}, broadcast = live)
                }
            }.use { screen ->
                fun heading() = screen.actions("Make your first channel").single().boundsInRoot.top
                val top = heading()
                assertTrue(screen.actions("Live TV").isEmpty())
                assertTrue(screen.actions("Recordings").isEmpty())
                assertEquals(0, server.requestCount)
                for (section in listOf("guide", "recordings_only")) {
                    val page = org.json.JSONObject().put("data", fixture.getJSONObject(section))
                    server.enqueue(MockResponse().setBody(page.toString()))
                    binding.value = channelBinding(server.url("/").toString(), section)
                    screen.awaitLabel("Recordings")
                    assertEquals(section == "guide", screen.actions("Live TV").isNotEmpty())
                    assertTrue(heading() > top)
                }
                server.enqueue(MockResponse().setResponseCode(403))
                binding.value = channelBinding(server.url("/").toString(), "no-access")
                screen.settle()
                assertTrue(screen.actions("Live TV").isEmpty())
                assertTrue(screen.actions("Recordings").isEmpty())
                assertEquals(top, heading(), 0.5f)
                assertEquals(3, server.requestCount)
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastLinksComeBackWithAServerThatRestarted() {
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val server = MockWebServer()
        server.start()
        try {
            val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader().use { org.json.JSONObject(it.readText()) }
            val binding = channelBinding(server.url("/").toString())
            val restorations = mutableStateOf(0L)
            val transport = BroadcastTransport(scope, { ChannelCredentials("viewer") { true } }, { false })
            server.enqueue(MockResponse().setResponseCode(502))
            PhoneScreen(height = 1900) {
                androidx.compose.runtime.CompositionLocalProvider(
                    com.ferrex.android.ui.components.LocalRestorations provides restorations.value
                ) {
                    FerrexTheme {
                        com.ferrex.android.ui.broadcast.BroadcastEntry(rememberBroadcastDirectory(transport, binding, true))
                    }
                }
            }.use { screen ->
                screen.settle()
                assertNotNull(server.takeRequest(10, java.util.concurrent.TimeUnit.SECONDS))
                assertTrue(screen.actions("Live TV").isEmpty())
                server.enqueue(MockResponse().setBody(org.json.JSONObject().put("data", fixture.getJSONObject("guide")).toString()))
                restorations.value = 1
                repeat(400) { if (screen.actions("Live TV").isEmpty()) Thread.sleep(5) }
                screen.awaitLabel("Live TV")
                assertEquals(2, server.requestCount)
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastWatchShelfOpensTheExactResumeEditionAndCanInspectFutureProgrammes() {
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val server = MockWebServer()
        server.start()
        try {
            val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader().use { org.json.JSONObject(it.readText()) }
            for (section in listOf("guide", "recorder")) {
                val envelope = org.json.JSONObject().put("data", fixture.getJSONObject(section))
                server.enqueue(MockResponse().setBody(envelope.toString()))
            }
            val binding = channelBinding(server.url("/").toString())
            val transport = BroadcastTransport(scope, { ChannelCredentials("viewer") { true } }, { true })
            var played: String? = null
            PhoneScreen(height = 2350) {
                androidx.compose.runtime.CompositionLocalProvider(
                    androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(2.75f)
                ) {
                    FerrexTheme {
                        BroadcastScreen(transport, binding, BroadcastTab.Library, false, { item, fromStart, current ->
                            if (current()) played = item.file + if (fromStart) ":start" else ""
                            true
                        }, {})
                    }
                }
            }.use { screen ->
                screen.awaitLabel("Resume at 12:14")
                screen.awaitLabel("Resume at 12:14 · Northern Coast · S1 E1 · Sandbanks")
                // The populated guide must not use the short startup poll.
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(4))
                screen.tap("Resume at 12:14")
                val media = fixture.getJSONObject("recorder").getJSONArray("recordings")
                    .getJSONObject(1).getJSONObject("media")
                assertEquals(media.getString("file"), played)
                screen.tap("Northern Coast · S1 E1 · Sandbanks")
                screen.awaitLabel("Start over")
                screen.tap("Start over")
                assertEquals(media.getString("file") + ":start", played)
                screen.tap("Back")
                screen.awaitLabel("Resume at 12:14")
                screen.tap("Live TV")
                screen.tap("Field Notes")
                screen.awaitLabel("Watch live")
                screen.awaitLabel("Watch from beginning")
                screen.awaitLabel("Recording options")
                assertTrue(screen.actions("Record now").isEmpty())
                screen.tap("Back")
                screen.tap("Northern Coast · S1 E3 · Headlands")
                screen.awaitLabel("Record programme")
                assertTrue(screen.actions("Record now").isEmpty())
                assertTrue(screen.actions("Watch live").isEmpty())
                screen.tap("Record programme")
                screen.awaitLabel("Schedule recording")
                assertTrue(screen.actions("Allow repeats").isEmpty())
                screen.tap("More options")
                assertTrue(screen.actions("Allow repeats").isNotEmpty())
                screen.tap("Back")
                screen.awaitLabel("Record programme")
                assertEquals(2, server.requestCount)
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test
    fun broadcastConflictUsesTheComparisonWhenTheTitleWouldBeAmbiguous() {
        for (title in listOf("News", " NEWS ", "An exceptionally long programme", "")) {
            assertEquals("Compare airings", airingChoiceLabel(title, "News"))
        }
    }

    @Test(timeout = 60_000)
    fun broadcastConflictComparesTheOtherAiringBeforeSendingAnyChange() {
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val server = MockWebServer()
        server.start()
        try {
            val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader().use { org.json.JSONObject(it.readText()) }
            for (section in listOf("guide", "competition")) {
                val envelope = org.json.JSONObject().put("data", fixture.getJSONObject(section))
                server.enqueue(MockResponse().setBody(envelope.toString()))
            }
            val binding = channelBinding(server.url("/").toString())
            val transport = BroadcastTransport(scope, { ChannelCredentials("viewer") { true } }, { true })
            PhoneScreen(height = 2350) {
                androidx.compose.runtime.CompositionLocalProvider(
                    androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(2.75f)
                ) {
                    FerrexTheme {
                        BroadcastScreen(transport, binding, BroadcastTab.Library, false, { _, _, _ -> false }, {})
                    }
                }
            }.use { screen ->
                screen.awaitLabel("Needs attention")
                screen.tap("Needs attention")
                screen.awaitLabel("Match Report")
                screen.tap("Match Report")
                screen.awaitLabel("Priority 0  ·  No padding")
                screen.awaitLabel("Would skip")
                screen.awaitLabel("Northern Coast · S1 E3 · Headlands")
                screen.awaitLabel("Record Match Report instead")
                screen.awaitLabel("Edit other rule  ·  Priority 3")
                screen.tap("Record Match Report instead")
                // Entering the comparison dialog must never cancel the other booking.
                assertEquals(2, server.requestCount)
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastSharedRecordingOpensThePublishedFileWithoutManagementActions() {
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val server = MockWebServer()
        server.start()
        try {
            val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader().use { org.json.JSONObject(it.readText()) }
            for (section in listOf("recordings_only", "household")) {
                val envelope = org.json.JSONObject().put("data", fixture.getJSONObject(section))
                server.enqueue(MockResponse().setBody(envelope.toString()))
            }
            val binding = channelBinding(server.url("/").toString())
            val transport = BroadcastTransport(scope, { ChannelCredentials("viewer") { true } }, { true })
            var played: String? = null
            PhoneScreen(height = 2350) {
                androidx.compose.runtime.CompositionLocalProvider(
                    androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(2.75f)
                ) {
                    FerrexTheme {
                        BroadcastScreen(transport, binding, BroadcastTab.Library, false, { item, fromStart, current ->
                            if (current()) played = item.file + if (fromStart) ":start" else ""
                            true
                        }, {})
                    }
                }
            }.use { screen ->
                val episode = "Northern Coast · S1 E1 · Sandbanks"
                screen.awaitLabel(episode)
                screen.tap(episode)
                screen.awaitLabel("Play recording")
                for (control in listOf("Protect", "Protected", "Move to trash", "Add to Library", "Recording options")) {
                    assertTrue(control, screen.actions(control).isEmpty())
                }
                screen.tap("Play recording")
                val publication = fixture.getJSONObject("household").getJSONArray("recordings")
                    .getJSONObject(0).getJSONObject("media")
                assertEquals(publication.getString("file"), played)
                assertEquals(2, server.requestCount)
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastWeekdayTimerSavesOneRuleWithTheLatestThreeWithoutStartingPlayback() {
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val server = MockWebServer()
        server.start()
        try {
            val binding = channelBinding(server.url("/").toString())
            val transport = BroadcastTransport(scope, { ChannelCredentials("local-session") { true } }, { true })
            server.enqueue(MockResponse().setBody("""
                {"data":{"version":1,"now":1800000000,"start":1799998200,"end":1800012600,"total":1,
                    "sources":[{"id":"a","name":"Antenna","can_record":true,"streams":2,"in_use":0}],
                    "channels":[{"id":"news","source":"a","name":"City News","number":"7",
                        "favourite":true,"hidden":false,"programmes":[{"id":"report","title":"Evening report",
                        "start":1799999800,"end":1800001600,"genre":"news","new":true}]}]}}
            """.trimIndent()))
            val schedule = """
                {"data":{"now":1800000000,"storage":{"used":0,"quota":99999999,"available":90000000,"trash_hours":48},
                    "rules":[],"recordings":[],"destinations":[]}}
            """.trimIndent()
            repeat(2) { server.enqueue(MockResponse().setBody(schedule)) }
            PhoneScreen(height = 2350) {
                androidx.compose.runtime.CompositionLocalProvider(
                    androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(2.75f)
                ) {
                    FerrexTheme {
                        BroadcastScreen(transport, binding, BroadcastTab.Guide, false, { _, _, _ -> error("No playback") }, {})
                    }
                }
            }.use { screen ->
                screen.awaitLabel("Evening report")
                screen.awaitLabel("Watch City News live")
                screen.tap("City News")
                screen.tap("Set timer")
                screen.tap("Weekdays")
                screen.tap("More options")
                for (count in listOf("default", "1", "2")) screen.tap("Increase Keep latest · " + count)
                assertTrue(screen.actions("Keep latest · 3").isNotEmpty())
                assertEquals(2, server.requestCount)
                screen.tap("Schedule recording")
                val saved = "Recording settings saved."
                screen.awaitLabel(saved)
                assertEquals(3, server.requestCount)
                repeat(2) { assertEquals("GET", server.takeRequest().method) }
                val update = server.takeRequest()
                assertEquals("POST", update.method)
                assertEquals("/api/v1/live/recordings", update.path)
                val sent = org.json.JSONObject(update.body.readUtf8())
                assertEquals("schedule", sent.getString("op"))
                assertEquals("news", sent.getString("channel"))
                assertEquals("timer", sent.getJSONObject("schedule").getString("kind"))
                assertEquals("[1,2,3,4,5]", sent.getJSONObject("schedule").getJSONArray("weekdays").toString())
                assertEquals(3, sent.getJSONObject("options").getInt("keep_latest"))
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastPollsWhileTheLineupLoadsAndSlowsDownWhenItArrives() {
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val server = MockWebServer()
        server.start()
        try {
            val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader().use { org.json.JSONObject(it.readText()) }
            val guide = fixture.getJSONObject("guide")
            val loading = org.json.JSONObject(guide.toString())
                .put("initializing", true).put("total", 0).put("channels", org.json.JSONArray())
            val schedule = fixture.getJSONObject("recorder")
            for (page in listOf(loading, schedule, guide, schedule)) {
                server.enqueue(MockResponse().setBody(org.json.JSONObject().put("data", page).toString()))
            }
            val binding = channelBinding(server.url("/").toString())
            val transport = BroadcastTransport(scope, { ChannelCredentials("viewer") { true } }, { true })
            PhoneScreen(height = 2350) {
                // Exercise the time grid and its per-station focus targets.
                androidx.compose.runtime.CompositionLocalProvider(
                    androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(1f)
                ) {
                    FerrexTheme {
                        BroadcastScreen(transport, binding, BroadcastTab.Guide, false, { _, _, _ -> false }, {})
                    }
                }
            }.use { screen ->
                screen.awaitLabel("Loading channels and programmes…")
                val clock = Shadows.shadowOf(Looper.getMainLooper())
                // Only an incomplete guide should trigger another read within these six seconds.
                repeat(2) {
                    clock.idleFor(Duration.ofMillis(3100))
                    screen.settle()
                }
                screen.awaitLabel("Field Notes")
                repeat(10) {
                    if (server.requestCount < 4) screen.settle()
                }
                clock.idleFor(Duration.ofSeconds(4))
                screen.settle()
                assertEquals(4, server.requestCount)
                repeat(4) { assertEquals("GET", server.takeRequest().method) }

                // A subsequent update can also extend an already populated time grid.
                val stations = guide.getJSONArray("channels")
                stations.put(org.json.JSONObject(stations.getJSONObject(0).toString())
                    .put("id", "second-station").put("name", "City desk")
                    .put("programmes", org.json.JSONArray()))
                guide.put("total", stations.length())
                for (page in listOf(guide, schedule)) {
                    server.enqueue(MockResponse().setBody(org.json.JSONObject().put("data", page).toString()))
                }
                screen.tap("Refresh")
                screen.awaitLabel("City desk")
                screen.awaitLabel("Field Notes")
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test fun playAddsThisPhoneWithoutAskingToMoveTheOtherScreensPlayback() {
        for ((progress, label) in listOf(ChannelProgress.Shared to "Play together", ChannelProgress.Individual to "Play channel")) {
            val binding = channelBinding()
            val definition = ChannelDocument.Personal(personalDefinition().copy(access = ChannelAccess("shared", true, progress)))
            val state = ChannelFeatureState(
                binding = binding, scene = ChannelScene(1, ChannelSurface.TurnBoard, CH_CHANNEL),
                status = ChannelFeatureStatus.Ready, selected = definition, definitions = listOf(definition),
                session = ChannelSessionDocument.Personal(personalSession(binding)), recoveryRestored = true,
                capabilities = channelCapabilities(), mode = ChannelMode(3, CH_CHANNEL, CH_SOURCE, 3),
            )
            val model = channelFeatureReadModel(state, null, emptyList(), ChannelRuntimeReadState(true),
                { _, _, _ -> null }, 100)
            var joins = 0
            val screen = PhoneScreen(height = 2200) {
                FerrexTheme {
                    PhoneChannelTurnBoard(model.board!!, rememberLazyListState(), {}, {}, { joins++ }, {}, {},
                        artwork = { _, title, modifier -> ChannelCover(title.orEmpty(), modifier) },
                        recovery = {}, currentFence = model.fence, onPlayOption = { error("Unexpected transfer") })
                }
            }
            screen.use {
                assertTrue(it.actions("Move playback here").isEmpty())
                it.tap(label)
                assertEquals(1, joins)
            }
        }
    }

    @Test fun privateChannelDisplaysMoveOnlyForTheCheckedSelection() {
        val binding = channelBinding()
        val definition = ChannelDocument.Personal(personalDefinition().copy(
            access = ChannelAccess("private", true, ChannelProgress.Individual)))
        val mode = ChannelMode(3, CH_CHANNEL, CH_SOURCE, 3)
        val scene = ChannelScene(1, ChannelSurface.TurnBoard, CH_CHANNEL)
        val state = ChannelFeatureState(
            binding = binding, scene = scene, status = ChannelFeatureStatus.Ready, selected = definition,
            definitions = listOf(definition), session = ChannelSessionDocument.Personal(
                personalSession(binding).copy(status = PersonalSessionStatus.Paused, ticket = null)),
            recoveryRestored = true, capabilities = channelCapabilities(), mode = mode)
        val offer = ChannelMoveOffer(scene, mode, "Friday on Living room")
        for (checked in listOf(null, offer, offer.copy(mode = mode.copy(revision = 2)))) {
            val model = channelFeatureReadModel(state.copy(moveOffer = checked), null, emptyList(), ChannelRuntimeReadState(true),
                { _, _, _ -> null }, 100)
            var plays = 0
            PhoneScreen(height = 2200) {
                FerrexTheme {
                    PhoneChannelTurnBoard(model.board!!, rememberLazyListState(), {}, {}, { plays++ }, {}, {},
                        artwork = { _, title, modifier -> ChannelCover(title.orEmpty(), modifier) },
                        recovery = {}, currentFence = model.fence, onPlayOption = { error("Unexpected transfer") })
                }
            }.use {
                assertEquals(checked == offer, it.actions("Move playback here").isNotEmpty())
                assertEquals(checked != offer, it.actions("Play on my own").isNotEmpty())
                it.tap("Play channel")
                assertEquals(1, plays)
            }
        }
    }

    @Test fun directoryBoardAndLateReadPublicationsSurviveRepeatedCompositionEntryAtLargeText() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val binding = channelBinding(); val transport = FakeChannelTransport(); val effects = RecordingChannelEffects(); val store = MemoryChannelStore()
        val owner = ChannelController(transport, store, scope, { it == binding }, effects)
        val sources = object : ChannelSourceReader {
            override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> = error("no catalog read")
        }
        val runtime = object : ChannelRuntimeFeaturePort {
            override val changes = emptyFlow<Unit>()
            override fun readState() = ChannelRuntimeReadState(true)
            override suspend fun nextTurn(expected: ChannelPlaybackContext) = error("no playback")
            override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget) = error("no playback")
            override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
        }
        val feature = ChannelFeatureAdapter(owner, sources, runtime, { _, _, _ -> null }, scope)
        owner.bind(binding)
        val present = mutableStateOf(true)
        val screen = PhoneScreen {
            androidx.compose.runtime.CompositionLocalProvider(androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(2.625f, 2f)) {
                FerrexTheme {
                    if (present.value) PhoneChannelsScreen(feature, null, emptyMap(), null, {}, {}, { _, _ -> }, {})
                }
            }
        }
        fun frame() = screen.settle()
        try {
            repeat(6) {
                frame(); assertEquals(CH_CHANNEL, feature.snapshot().directory!!.items.single().id)
                owner.open(CH_CHANNEL); frame(); assertNotNull(feature.snapshot().board)
                // Coalesce an old board publication and directory navigation before the next frame.
                owner.refreshForecast(); owner.showDirectory(); frame(); assertNull(feature.snapshot().board)
                present.value = false; frame(); present.value = true; frame()
            }
            assertTrue(transport.mutations.isEmpty()); assertTrue(store.records.isEmpty()); assertTrue(effects.playback.isEmpty())
        } finally { screen.close(); scope.cancel() }
    }
    @Test fun hiddenDraftKeepsAuthoringScrollUntilDiscardOrAuthorityReplacement() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        var binding = channelBinding()
        val controller = ChannelController(FakeChannelTransport(), MemoryChannelStore(), scope, { it == binding }, RecordingChannelEffects())
        val sources = object : ChannelSourceReader {
            override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> = error("no catalog read")
        }
        val runtime = object : ChannelRuntimeFeaturePort {
            override val changes = emptyFlow<Unit>()
            override fun readState() = ChannelRuntimeReadState(true)
            override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> = error("no playback")
            override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> = error("no playback")
            override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
        }
        val feature = ChannelFeatureAdapter(controller, sources, runtime, { _, _, _ -> null }, scope)
        controller.bind(binding)
        assertTrue(feature.beginNew(feature.snapshot().fence!!, emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)))
        val form = feature.snapshot().authoring!!.form
        val model = mutableStateOf(feature.snapshot())
        var visible: LazyListState? = null
        var rendered: ChannelFeatureReadModel? = null
        val screen = PhoneScreen {
            val shown = model.value
            val list = rememberChannelAuthoringListState(feature, shown)
            SideEffect { visible = list; rendered = shown }
            LazyColumn(state = list) { items(80) { Text("Draft row $it") } }
        }
        fun frame() {
            screen.settle()
            assertSame("The current form must have been composed", model.value, rendered)
        }
        try {
            frame(); val original = visible!!
            original.requestScrollToItem(8, 11); frame()
            assertEquals(8, original.firstVisibleItemIndex); assertEquals(11, original.firstVisibleItemScrollOffset)
            assertTrue(feature.hideEditor(form.key)); model.value = feature.snapshot(); frame()
            assertSame(original, visible); assertEquals(8, visible!!.firstVisibleItemIndex)
            assertTrue(feature.resumeAuthoring(feature.snapshot().fence!!, form.key)); model.value = feature.snapshot(); frame()
            assertSame(original, visible); assertEquals(11, visible!!.firstVisibleItemScrollOffset)
            assertTrue(feature.hideEditor(form.key, discard = true)); model.value = feature.snapshot(); frame()
            assertNull(feature.retainedForm())
            assertNull(rendered?.authoring)
            assertNotSame(original, visible)
            assertEquals(0, visible!!.firstVisibleItemIndex)
            assertTrue(feature.beginNew(feature.snapshot().fence!!, emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)))
            model.value = feature.snapshot(); frame(); val next = visible!!
            binding = channelBinding(login = "replacement"); controller.bind(binding); model.value = feature.snapshot(); frame()
            assertNotSame(next, visible)
        } finally { screen.close(); scope.cancel() }
    }
    @Test fun moveOneRepeatedRequiredTitleToTheEndAndReviewOnlyThatOrder() {
        val draft = upcomingDraft()
        val original = draft.order
        var applied: List<String>? = null
        PhoneScreen {
            FerrexTheme {
                PhoneChannelTheme {
                    UpcomingEditor(draft, stale = false, enabled = true, close = { error("Unexpected dismissal") }) {
                        assertNull(applied)
                        applied = it
                    }
                }
            }
        }.use { screen ->
            val move = "Choose a new position, The Pilot at position 1"
            screen.tap(move)
            screen.tap("Cancel move")
            assertSame(original, draft.order)
            screen.tap(move)
            screen.tap("After The Finale")
            assertEquals(original.ids.drop(1) + original.ids.first(), draft.order.ids)
            assertTrue(draft.order.rows.last().locked)
            assertFalse(draft.update(original, original.remove(1)))
            screen.tap("Undo")
            assertEquals(original.ids, draft.order.ids)
            screen.tap(move)
            screen.tap("After The Finale")
            screen.tap("Review changes")
            assertTrue(draft.reviewing)
            screen.tap("Back to edit")
            screen.tap("Review changes")
            assertNull(applied)
            screen.tap("Apply to session")
            assertEquals(original.ids.drop(1) + original.ids.first(), applied)
        }
    }

    @Test fun selectedEpisodesArePreviewedBeforeReturningToSave() {
        val series = QualifiedEpisodes(CanonicalSeriesKey("tmdb", 42), IncludedEpisodes.All, 3, 2, 1,
            CollectionMediaId("series", CH_MEDIA), "Evenings", true)
        val state = mutableStateOf<EditingEpisodes?>(EditingEpisodes(CH_OPERATION, series.canonical_series_key, series.selection,
            season = "3", first = "1", last = "5"))
        var previewed: IncludedEpisodes? = null
        PhoneScreen {
            FerrexTheme {
                PhoneChannelTheme {
                    state.value?.let { editor ->
                        PhoneEpisodeEditor(editor, series, PhoneEpisodeActions(
                            navigate = { change -> state.value = change(state.value) },
                            preview = { row, selection -> assertEquals(series, row); previewed = selection }))
                    }
                }
            }
        }.use { screen ->
            screen.tap("Use this selection")
            assertNull(previewed)
            screen.tap("Preview choices")
            assertEquals(IncludedEpisodes.Only(listOf(EpisodeWindow(3, 1, 5))), previewed)
        }
    }

    @Test fun includeMissingLibraryKeepsTheCurrentChoiceAndWaitsForExplicitReview() {
        val account = channelBinding().let { it.copy(route = it.route.copy(permittedLibraries = setOf(CH_CHANNEL, CH_SOURCE))) }
        val library = com.ferrex.android.core.library.LibraryInfo(CH_CHANNEL, "Movies", com.ferrex.android.core.library.LibraryKind.Movies)
        val state = ChannelFeatureState(binding = account, capabilities = channelCapabilities())
        val selected = FiniteSource.Manual(listOf(CollectionMediaId("movie", CH_MEDIA)))
        val draft = ChannelAuthoringDraft.Finite(FinitePreviewRequest("Coastal roads", CH_CHANNEL, source = selected))
        val form = mutableStateOf(ChannelAuthoringForm(ChannelFormKey(account, 1, 1), null, draft))
        var previews = 0
        PhoneScreen(height = 2160) {
            FerrexTheme {
                PhoneChannelTheme {
                    val issues = channelAuthoringIssues(state, form.value)
                    PhoneChannelAuthoring(ChannelAuthoringReadModel.Finite(form.value, issues, selected, null, issues.isEmpty(), false),
                        true, rememberLazyListState(), listOf(library, library.copy(id = CH_SOURCE, name = "Family")),
                        { "The Lighthouse" }, { null }, { null },
                        onEdit = { form.value = checkNotNull(applyChannelAuthoringFormEdit(form.value, it)) },
                        onPick = {}, onSource = {}, onBack = {}, onCancel = {}, onSave = { error("Review first") },
                        onPreview = { previews++ }, artwork = { _, _, _ -> }, recovery = {})
                }
            }
        }.use { screen ->
            screen.tap("Family")
            screen.tap("Movies")
            assertEquals(setOf(CH_CHANNEL), form.value.outOfScopePicks().values.toSet())
            screen.tap("Include missing library")
            val request = (form.value.draft as ChannelAuthoringDraft.Finite).request
            assertEquals(CH_SOURCE, request.library_id)
            assertEquals(listOf(CH_CHANNEL), request.additional_library_ids)
            assertEquals(selected, request.source)
            assertEquals(0, previews)
            screen.tap("Review lineup")
            assertEquals(1, previews)
        }
    }

    @Test fun onlyExplicitConfirmationAfterReviewSavesTheDraft() {
        val binding = channelBinding()
        val draft = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))
        val form = ChannelAuthoringForm(ChannelFormKey(binding, 1, 1), null, draft)
        val choices = ChannelAuthoringChoices(listOf(SourceOrder.ShuffledRounds), listOf("one_item"), listOf(CollectionProcessing.AfterTurn),
            listOf(ProgressPolicy.Independent), listOf(IndependentStart.Beginning), listOf(CaughtUp.Wait))
        val sources = listOf(ChannelAuthoringSourceRow(personalDraft().sources.single(), "The Good Place", null,
            ChannelStartingPointState.Selected, emptyList()))
        var saves = 0
        val reviewing = mutableStateOf(false)
        PhoneScreen {
            FerrexTheme {
                PhoneChannelTheme {
                    val active = form.copy(navigation = ChannelAuthoringNavigation(reviewing = reviewing.value))
                    val preview = previewResult(binding, draft.request)
                    PhoneChannelAuthoring(ChannelAuthoringReadModel.Personal(active, emptyList(), sources, choices, preview, true, true),
                        true, rememberLazyListState(), emptyList(), { null }, { null }, { null }, {}, {}, {}, {}, {},
                        { saves++ }, { error("A current preview must be reused") }, { _, _, _ -> }, {}, onReview = { reviewing.value = it })
                }
            }
        }.use { screen ->
            screen.tap("Review lineup")
            assertTrue(reviewing.value)
            screen.tap("Back to edit")
            assertFalse(reviewing.value)
            screen.tap("Review lineup")
            assertEquals(0, saves)
            screen.tap("Create channel")
            assertEquals(1, saves)
        }
    }
    @Test fun captureApprovedProductionLeavesAtBothDeclaredPhoneProfiles() {
        captureScenes(listOf("guide", "empty", "board", "sources", "review", "source-editor", "episodes", "filters", "missing-library", "saved-source", "replace-source", "lineup-edit", "lineup-move"))
    }
    @Test fun turnLengthAndValidationAtBothDeclaredProfiles() {
        captureScenes(listOf("turn-count", "turn-duration", "turn-count-error"))
    }
    private fun captureScenes(scenes: List<String>) {
        val target = System.getenv("FERREX_CHANNEL_CAPTURE_DIR")?.let(::File)
        target?.mkdirs()
        for ((width, height, dpi, scale) in listOf(Profile(1080, 2400, 420, 1f), Profile(1440, 3120, 560, 1.3f))) {
            for (scene in scenes) {
                if (scene == "turn-count-error" && scale == 1f) continue
                val selected = System.getenv("FERREX_CHANNEL_CAPTURE_CASE")
                if (selected != null && selected != "$scene-$width") continue
                val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
                val activity = controller.get()
                val metrics = activity.resources.displayMetrics
                metrics.densityDpi = dpi; metrics.density = dpi / 160f; metrics.scaledDensity = metrics.density * scale
                metrics.widthPixels = width; metrics.heightPixels = height
                val configuration = activity.resources.configuration
                configuration.densityDpi = dpi; configuration.fontScale = scale
                @Suppress("DEPRECATION") activity.resources.updateConfiguration(configuration, metrics)
                activity.setContent { FerrexTheme { PhoneChannelTheme { Surface(color = ChannelPhoneColors.Canvas) { CaptureScene(scene, scale > 1f) } } } }
                controller.visible()
                val view = activity.window.decorView
                repeat(5) {
                    Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
                    view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                    view.layout(0, 0, width, height)
                }
                val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                view.draw(Canvas(bitmap))
                val colors = mutableSetOf<Int>()
                for (y in 0 until height step 12) for (x in 0 until width step 12) colors += bitmap.getPixel(x, y)
                assertTrue("Production leaf must paint content", colors.size > 20)
                if (target != null) {
                    File(target, "$scene-${width}x$height-${dpi}dpi-${scale}x.png").outputStream().use {
                        assertTrue(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it))
                    }
                }
                bitmap.recycle()
                controller.pause().stop().destroy()
            }
        }
    }
    private data class Profile(val width: Int, val height: Int, val dpi: Int, val fontScale: Float)
}

private fun upcomingDraft(): UpcomingDraft {
    val media = finiteTicket().media_id
    val rows = listOf("The Pilot", "The Pilot", "The Library", "The Reunion", "The Finale").mapIndexed { index, title ->
        FiniteEntry(java.util.UUID(0, index + 1L).toString(), media, title, 1000, 0, media, index == 0)
    }
    return UpcomingDraft(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 1, ChannelLineup(CH_TURN, 1, "hash", rows),
        0, false, 0, 1000, FiniteSessionStatus.Paused))
}

@Composable
private fun CaptureScene(scene: String, longTitles: Boolean) {
    val binding = channelBinding()
    val source = personalDraft().sources.single().copy(source = PersonalSource.Collection(CH_SOURCE), independent_start = null)
    val second = source.copy(source_id = CH_OPERATION, source = PersonalSource.Series(CollectionMediaId("series", CH_MEDIA)), progress_policy = ProgressPolicy.Ordinary)
    val turn = when (scene) { "turn-count", "turn-count-error" -> TurnLength.EpisodeCount(3); "turn-duration" -> TurnLength.ApproximateTime(2_700_000); else -> TurnLength.OneItem }
    val draft = PersonalChannelDraft(if (longTitles) "Weeknight mix for long evenings and weekend mornings" else "Weeknight mix", SourceOrder.ShuffledRounds, turn, listOf(source, second))
    val validForm = ChannelAuthoringForm(ChannelFormKey(binding, 1, 1), CH_CHANNEL, ChannelAuthoringDraft.Personal(PersonalPreviewRequest(CH_CHANNEL, 1, draft)), 1)
    val invalidTurn = scene == "turn-count-error"
    val form = if (invalidTurn) validForm.copy(turnLengthInput = validForm.turnLengthInput!!.copy(episodes = "")) else validForm
    val choices = ChannelAuthoringChoices(listOf(SourceOrder.Ordered, SourceOrder.ShuffledRounds), listOf("one_item"), listOf(CollectionProcessing.AfterTurn),
        listOf(ProgressPolicy.Ordinary, ProgressPolicy.Independent), listOf(IndependentStart.FromOrdinary, IndependentStart.Beginning), listOf(CaughtUp.Wait))
    val current = ChannelItemPresentation(CH_OCCURRENCE, personalTicket().ticket.media_id, "Derek", "The Good Place", "S02 E07", null, 1_320_000, 756_000, ProgressPolicy.Ordinary)
    val next = current.copy(key = "next", title = "The Library", seriesTitle = "Seinfeld", episodeLabel = "S03 E05")
    val board = ChannelBoardPresentation(CH_CHANNEL, draft.title, ChannelTurnPresentation(CH_TURN, CH_SOURCE, ProgressPolicy.Ordinary, listOf(current), false),
        listOf(ChannelTurnPresentation("future", CH_SOURCE, ProgressPolicy.Independent, listOf(next), false)), emptyList(), false, false, true, true, true)
    val artwork: PhoneChannelArtwork = { _, title, modifier -> ChannelCover(title.orEmpty(), modifier) }
    when (scene) {
        "lineup-edit", "lineup-move" -> {
            val state = androidx.compose.runtime.remember {
                upcomingDraft().also { if (scene == "lineup-move") it.moving = it.order.rows[2] }
            }
            UpcomingEditor(state, stale = false, enabled = true, close = {}, apply = {})
        }
        "guide", "empty" -> {
            val mix = ChannelDirectoryItem(CH_CHANNEL, 1, draft.title, ChannelProgramKind.Personal, null, 2, true,
                place = ChannelGuidePlace("The Good Place · Derek", 756_000, 1_320_000))
            val lineup = ChannelDirectoryItem(CH_OPERATION, 1, "Friday movie night", ChannelProgramKind.Finite, 5, null, false,
                place = ChannelGuidePlace("The Lego Movie", 0, 6_000_000))
            val saved = mix.copy(id = CH_VIEWING, title = "Following", activeMode = false, place = ChannelGuidePlace(waiting = true))
            PhoneChannelDirectory(ChannelDirectoryReadModel(if (scene == "empty") emptyList() else listOf(mix, lineup, saved),
                false, null, true, true), androidx.compose.foundation.lazy.grid.rememberLazyGridState(), true, null, true,
                {}, {}, {}, {}, {}, {}, GuideFilters(), {}, {}, onNewReruns = {}, following = {})
        }
        "board" -> PhoneChannelTurnBoard(ChannelBoardReadModel.Personal(personalDefinition(), personalSession(), board, ChannelLocalPlayPlan(ChannelLocalPlayAction.Resume), true),
            rememberLazyListState(), {}, {}, {}, {}, {}, artwork, {})
        "missing-library" -> {
            val account = binding.copy(route = binding.route.copy(permittedLibraries = setOf(CH_CHANNEL, CH_SOURCE)))
            val media = CollectionMediaId("movie", CH_MEDIA)
            val source = FiniteSource.Manual(listOf(media))
            val draft = ChannelAuthoringDraft.Finite(FinitePreviewRequest("Coastal roads", CH_CHANNEL, source = source))
            val form = ChannelAuthoringForm(ChannelFormKey(account, 1, 1), null, draft)
            val editing = checkNotNull(applyChannelAuthoringFormEdit(form, ChannelFormEdit.Libraries(CH_SOURCE)))
            assertEquals(mapOf(media to CH_CHANNEL), editing.outOfScopePicks())
            val issue = ChannelFormIssue("libraries", "channel_pick_library_required")
            val library = com.ferrex.android.core.library.LibraryInfo(CH_CHANNEL, "Movies", com.ferrex.android.core.library.LibraryKind.Movies)
            PhoneChannelAuthoring(ChannelAuthoringReadModel.Finite(editing, listOf(issue), source, null, false, false),
                true, rememberLazyListState(), listOf(library, library.copy(id = CH_SOURCE, name = "Family")), { "The Lighthouse" }, { null }, { null },
                onEdit = {}, onPick = {}, onSource = {}, onBack = {}, onCancel = {}, onSave = {}, onPreview = {}, artwork = artwork, recovery = {})
        }
        "saved-source", "replace-source" -> {
            val original = ChannelAuthoringDraft.Finite(FinitePreviewRequest("Fridays after dark", CH_CHANNEL,
                source = FiniteSource.Proposal(CH_OPERATION)))
            val retained = ChannelAuthoringForm(ChannelFormKey(binding, 1, 1), CH_CHANNEL, original, expectedDefinitionRevision = 3)
            val editing = if (scene == "saved-source") retained else
                checkNotNull(applyChannelAuthoringFormEdit(retained, ChannelFormEdit.ReplaceSource))
            val source = (editing.draft as ChannelAuthoringDraft.Finite).request.source
            val library = com.ferrex.android.core.library.LibraryInfo(CH_CHANNEL, "Movies", com.ferrex.android.core.library.LibraryKind.Movies)
            val issues = channelFormIssues(binding, editing.draft, channelCapabilities().copy(proposal_authoring = true))
            assertEquals(scene == "saved-source", issues.isEmpty())
            PhoneChannelAuthoring(ChannelAuthoringReadModel.Finite(editing, issues, source, null, issues.isEmpty(), false),
                true, rememberLazyListState(), listOf(library), { null }, { null }, { null },
                onEdit = {}, onPick = {}, onSource = {}, onBack = {}, onCancel = {}, onSave = {}, onPreview = {}, artwork = artwork, recovery = {})
        }
        "filters" -> {
            val rule = ChannelLineupInputs(genre = "Comedy", minutes = "90").filter()
            val lineup = ChannelAuthoringDraft.Finite(FinitePreviewRequest("Short films", CH_CHANNEL, source = rule))
            val editing = ChannelAuthoringForm(ChannelFormKey(binding, 1, 1), null, lineup)
            val library = com.ferrex.android.core.library.LibraryInfo(CH_CHANNEL, "Movies", com.ferrex.android.core.library.LibraryKind.Movies)
            PhoneChannelAuthoring(ChannelAuthoringReadModel.Finite(editing, emptyList(), rule, null, true, false),
                true, rememberLazyListState(), listOf(library), { null }, { null }, { null },
                onEdit = {}, onPick = {}, onSource = {}, onBack = {}, onCancel = {}, onSave = {}, onPreview = {}, artwork = artwork, recovery = {})
        }
        "episodes" -> {
            val series = QualifiedEpisodes(CanonicalSeriesKey("tmdb", 42), IncludedEpisodes.All, 1, 2, 1,
                CollectionMediaId("series", CH_MEDIA), if (longTitles) "The Good Place and the adventures of Team Cockroach" else "The Good Place", true)
            PhoneEpisodeEditor(EditingEpisodes(CH_OPERATION, series.canonical_series_key,
                IncludedEpisodes.Only(listOf(EpisodeWindow(1), EpisodeWindow(2, 3, 8)))), series, PhoneEpisodeActions({}, { _, _ -> }))
        }
        "sources" -> PhoneChannelAuthoring(ChannelAuthoringReadModel.Personal(form, emptyList(), listOf(
            ChannelAuthoringSourceRow(source, "Favorite sitcoms", null, ChannelStartingPointState.RequiresChoice, emptyList()),
            ChannelAuthoringSourceRow(second, "The Good Place", null, ChannelStartingPointState.NotApplicable, emptyList())), choices, null, true, false),
            true, rememberLazyListState(), emptyList(), { null }, { null }, { null },
            onEdit = {}, onPick = {}, onSource = {}, onBack = {}, onCancel = {}, onSave = {}, onPreview = {}, artwork = artwork, recovery = {})
        "review", "turn-count", "turn-duration", "turn-count-error" -> {
            val proposed = ChannelAuthoringReadModel.Personal(form, if (invalidTurn) listOf(ChannelFormIssue("episodes", "channel_turn_count_required")) else emptyList(), listOf(
                ChannelAuthoringSourceRow(source, "Favorite sitcoms", null, ChannelStartingPointState.Retained, emptyList()),
                ChannelAuthoringSourceRow(second, "The Good Place", null, ChannelStartingPointState.NotApplicable, emptyList())),
                choices.copy(turnLengthKinds = listOf("one_item", "episode_count", "approximate_time"), maxTurnItems = 50),
                if (invalidTurn) null else previewResult(binding, (form.draft as ChannelAuthoringDraft.Personal).request), !invalidTurn, !invalidTurn)
            if (scene == "review") ChannelPreviewReview(proposed, { "The Good Place" }, { null }, artwork, {}, {}, {}, {}, false)
            else PhoneChannelTurnLengthControls(proposed, true) {}
        }
        else -> PhoneChannelSourceEditor(if (longTitles) "Favorite sitcoms for long evenings and weekend mornings" else "Favorite sitcoms", "Collection source", choices,
            ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Independent, null, CaughtUp.Wait), false, true, false,
            rememberLazyListState(), {}, {}, {}, {}, "Done", {})
    }
}
