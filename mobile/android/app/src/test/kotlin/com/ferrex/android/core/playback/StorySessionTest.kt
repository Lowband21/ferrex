@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivityResultRegistryOwner
import androidx.activity.compose.setContent
import androidx.activity.result.ActivityResultRegistry
import androidx.activity.result.ActivityResultRegistryOwner
import androidx.activity.result.contract.ActivityResultContract
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.*
import androidx.core.app.ActivityOptionsCompat
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.TrackGroup
import androidx.media3.common.Tracks
import androidx.media3.datasource.DataSpec
import com.ferrex.android.core.noDelayServer
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.components.StoryCardPreference
import com.ferrex.android.ui.player.StoryChoices
import com.ferrex.android.ui.player.StoryDocumentPicker
import com.ferrex.android.ui.player.StoryPanel
import com.ferrex.android.ui.player.StoryPauseCard
import java.lang.reflect.Proxy
import java.time.Duration
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.withTimeout
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class StorySessionTest {
    private val file = "10000000-0000-4000-8000-000000000001"
    private val id = "20000000-0000-4000-8000-000000000002"
    private val server = noDelayServer()
    private lateinit var connection: StoryConnection
    private var playing = true
    private var position = 30_000L
    private var intent = 0L
    private var admitted = true
    private var time = 0L
    private var samples = 0
    private var tracks = Tracks.EMPTY
    private var onSeek: (Long) -> Unit = { error("Unexpected parent seek") }
    private val parent: Player by lazy {
        Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, args ->
            when (method.name) {
                "seekTo" -> onSeek(args!!.single() as Long)
                "isCommandAvailable" -> args!!.single() == Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM
                "getPlaybackState" -> Player.STATE_READY
                "getPlayerError" -> null
                "isPlayingAd" -> false
                "getDuration" -> 80_000L
                "getCurrentPosition" -> position
                "getCurrentTracks" -> tracks
                "isPlaying", "getPlayWhenReady" -> playing
                "getPlaybackParameters" -> PlaybackParameters.DEFAULT
                "pause" -> { playing = false; intent++ }
                "play" -> { playing = true; intent++ }
                else -> error("Unexpected parent operation ${method.name}")
            }
        } as Player
    }
    @Before fun start() {
        server.start()
        val client = OkHttpClient()
        connection = StoryConnection(server.url("/p").toString(), file, { true }) { client }
    }
    @After fun close() = server.shutdown()
    private fun source(enabled: Boolean = true, manage: Boolean = true, pause: Boolean = false) =
        ok("""{"file_id":"$file","enabled":$enabled,"revision":"cut","can_manage":$manage,"pause_context":$pause}""")
    private val recent = """{"dialogue":"no_track","authored":false,"callback":"no_dialogue","thread":"no_dialogue",
        "can_search":false,"threads":{"phrases":[]},"recent_ms":12000,
        "can_include_earlier":false,"includes_earlier":false}"""
    private val show = """{"season":1,"episode":4,"dialogue":"no_coverage","authored":false,"callback":"no_coverage",
        "recap":"no_coverage","thread":"no_coverage","can_search":false,"threads":{"phrases":[]},"recent_ms":0,
        "can_include_earlier":true,"includes_earlier":false}"""
    private val linked = """{"season":1,"episode":4,"dialogue":"available","authored":false,
        "line":{"season":1,"episode":4,"source_ms":29000,"text":"Where is the brass compass from the lighthouse?"},
        "earlier":{"season":1,"episode":2,"source_ms":51200,"text":"Dad hid the brass compass in the lighthouse wall."},
        "can_search":true,"threads":{"phrases":["brass compass"]},"pause_thread":0,"recent_ms":8000,
        "can_include_earlier":true,"includes_earlier":false}"""
    private val clue = """{"season":1,"episode":4,"dialogue":"available","authored":false,
        "line":{"season":1,"episode":4,"source_ms":29000,"text":"Find the compass"},
        "earlier":{"season":1,"episode":2,"source_ms":51200,"text":"Where is the compass?"},
        "can_search":true,"threads":{"phrases":["compass"]},"recent_ms":8000,
        "can_include_earlier":true,"includes_earlier":false}"""
    private suspend fun until(done: () -> Boolean) = withTimeout(6_000) {
        while (!done()) delay(10)
    }
    private fun CoroutineScope.session(pin: StorySourcePin = StorySourcePin()) =
        StorySession(connection, parent, this, { admitted }, { true }, { intent }, { samples++; time }, sourcePin = pin)

    private fun ok(data: String) = server.enqueue(MockResponse().setBody("""{"status":"success","data":$data}"""))
    private fun request() = requireNotNull(server.takeRequest(1, TimeUnit.SECONDS))

    private class ReplayPlayer {
        var tracks = Tracks.EMPTY
        var playing = true
        var at = 1_000L
        val seeks = mutableListOf<Long>()
        val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, args ->
            when (method.name) {
                "getPlaybackState" -> Player.STATE_READY
                "getDuration" -> 12_000L
                "getCurrentPosition" -> at
                "getCurrentTracks" -> tracks
                "getPlayWhenReady" -> playing
                "play" -> { playing = true }
                "pause" -> { playing = false }
                "seekTo" -> { at = args!!.single() as Long; seeks.add(at) }
                else -> error("Unexpected replay operation ${method.name}")
            }
        } as Player
    }

    private class Screen : AutoCloseable {
        private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val root = activity.get().window.decorView
        private val dispatcher = StandardTestDispatcher()
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(dispatcher + clock)
        private val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        private var tick = 0L
        val context get() = activity.get()

        fun show(content: @Composable () -> Unit) {
            context.setContent(parent = recomposer, content = content)
            activity.visible()
            frame()
        }

        fun frame() {
            repeat(8) {
                Snapshot.sendApplyNotifications()
                dispatcher.scheduler.runCurrent()
                clock.sendFrame(++tick * 16_000_000L)
                dispatcher.scheduler.runCurrent()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
                root.measure(View.MeasureSpec.makeMeasureSpec(480, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(720, View.MeasureSpec.EXACTLY))
                root.layout(0, 0, 480, 720)
            }
        }

        fun nodes(): List<SemanticsNode> {
            fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
                (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
            val owner = views(root).firstNotNullOf { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }
            fun children(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::children)
            return children(owner.rootSemanticsNode)
        }

        fun tagged(tag: String) = nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }

        override fun close() {
            activity.pause().stop().destroy()
            runner.cancel()
            recomposer.cancel()
        }
    }

    @Test
    @LooperMode(LooperMode.Mode.PAUSED)
    fun phoneUsesOnlySystemDocumentActionsWithAnAnonymousExportTitle() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        val screen = Screen()
        val intents = mutableListOf<Intent>()
        val registry = object : ActivityResultRegistryOwner {
            override val activityResultRegistry = object : ActivityResultRegistry() {
                override fun <I, O> onLaunch(
                    requestCode: Int, contract: ActivityResultContract<I, O>, input: I, options: ActivityOptionsCompat?,
                ) {
                    intents.add(contract.createIntent(screen.context, input))
                    dispatchResult(requestCode, Activity.RESULT_CANCELED, null)
                }
            }
        }
        try {
            until { story.available }
            story.show()
            ok("""{"edits":[{"id":"$id","name":"Private","duration_ms":1000,"links":0,"position_ms":0,"revision":0}]}""")
            story.listEdits()
            until { !story.busy }
            story.requestImport()
            screen.show {
                CompositionLocalProvider(LocalActivityResultRegistryOwner provides registry) {
                    story.document?.let { StoryDocumentPicker(story, it) }
                }
            }
            assertEquals(Intent.ACTION_OPEN_DOCUMENT, intents.single().action)
            until { story.document == null }
            screen.frame()
            val item = requireNotNull(story.edits).single()
            story.select(item)
            val edition = StoryEdition(StoryWork.Unknown, "a".repeat(64), 80_000)
            val cut = StoryInstructions(listOf(StoryScene(0, 0, 1_000)), listOf(0))
            ok(StoryManifest(1, listOf(edition), cut).portable().decodeToString())
            story.requestExport(item)
            until { !story.busy }
            screen.frame()
            assertEquals(2, intents.size)
            val exported = intents.last()
            assertEquals(Intent.ACTION_CREATE_DOCUMENT, exported.action)
            assertEquals("application/json", exported.type)
            assertEquals("story-edit.json", exported.getStringExtra(Intent.EXTRA_TITLE))
            until { story.document == null }
            assertNull(story.message)
            assertSame(item, story.selected)
            assertEquals(3, server.requestCount)
        } finally {
            screen.close()
            story.stop()
            observation.cancelAndJoin()
        }
    }

    @Test fun markingAcrossMenuVisitsSavesOnlyTheTriggerLastCallbackAndResetsTheDraft() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            request()
            story.show()
            ok("""{"edits":[]}""")
            story.listEdits()
            until { !story.busy }
            request()
            story.composeEdit()
            story.markStart()
            assertFalse(story.open)
            assertTrue(playing)
            position = 33_400L
            story.show()
            assertTrue(story.authoring)
            story.markEnd()
            assertEquals(listOf(StoryScene(0, 30_000L, 33_400L)), story.draft.scenes)
            story.markStart()
            position = 40_000L
            story.show()
            story.markEnd()
            val link = requireNotNull(story.draft.instructions(true))
            assertEquals(1, link.links.single().trigger)
            val edition = StoryEdition(StoryWork.Unknown, "a".repeat(64), 80_000)
            ok(StoryManifest(1, listOf(edition), link).portable().decodeToString())
            ok("""{"id":"$id","name":"Highlight","duration_ms":0,"links":1,"position_ms":0,"revision":0}""")
            story.draft.name = "  Highlight  "
            story.saveDraft(true)
            until { !story.busy }
            assertEquals("/p/api/v1/story/edits/draft", request().path)
            assertEquals("/p/api/v1/story/edits", request().path)
            assertEquals(4, server.requestCount)
            assertTrue(story.draft.scenes.isEmpty())
            assertFalse(story.authoring)
            assertNull(story.reader)
            assertFalse(playing)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun onlyFullCutsCanSupplyScenesAndTheyDoNotBringLinksOrProgress() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        val other = "30000000-0000-4000-8000-000000000003"
        try {
            until { story.available }
            request()
            story.show()
            ok("""{"edits":[]}""")
            story.listEdits()
            until { !story.busy }
            request()
            story.composeEdit()
            ok("""{"edits":[{"id":"$id","name":"Part one","duration_ms":3000,"links":1,"position_ms":500,"revision":4},{"id":"$other","name":"Link","duration_ms":0,"links":1,"position_ms":0,"revision":0}]}""")
            story.browseCuts()
            until { !story.busy }
            assertEquals("/p/api/v1/story/edits", request().path)
            val cut = requireNotNull(story.cuts).single()
            ok("""{"sources":[{"file_id":"$other","revision":"first"}],"instructions":{"scenes":[{"source":0,"start_ms":40000,"end_ms":43000}],"order":[0],"links":[]}}""")
            story.appendCut(cut)
            until { !story.busy }
            assertEquals("/p/api/v1/story/edits/$id/scenes", request().path)
            assertNull(story.cuts)
            assertNull(story.playback)
            assertTrue(story.authoring)
            assertEquals(listOf(StoryScene(1, 40_000, 43_000)), story.draft.scenes)
            story.markEnd()
            val callback = requireNotNull(story.draft.instructions(true))
            assertEquals(listOf(StoryLink(1, replay = listOf(0))), callback.links)
            val editions = listOf("a", "b").map { StoryEdition(StoryWork.Unknown, it.repeat(64), 80_000) }
            ok(StoryManifest(1, editions, callback).portable().decodeToString())
            ok("""{"id":"$id","name":"Story edit","duration_ms":0,"links":1,"position_ms":0,"revision":0}""")
            story.saveDraft(true)
            until { !story.busy }
            val body = request().body.readUtf8()
            assertTrue(body.contains("""[{"file_id":"$file","revision":"cut"},{"file_id":"$other","revision":"first"}]"""))
            assertFalse(body.contains("position_ms"))
            assertEquals("/p/api/v1/story/edits", request().path)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun onlyRenderedPrivateReplaysCanBeCopiedAndExpiredOrRevokedCopiesLeaveMarksUntouched() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        val other = "30000000-0000-4000-8000-000000000003"
        suspend fun replayAndOpenDraft(lease: String, rendered: Boolean) {
            story.show()
            ok("""{"reel":{"id":"$lease","bytes":600,"duration_ms":4000,"clips":2}}""")
            story.preview(StoryMode.Recap)
            until { !story.busy }
            assertEquals("/p/api/v1/story/preview", request().path)
            val reader = requireNotNull(story.reader)
            if (rendered) story.playedFrame(reader)
            story.ended(reader, failed = false)
            story.playedFrame(reader) // late frame after release
            story.show()
            ok("""{"edits":[]}""")
            story.listEdits()
            until { !story.busy }
            request()
            story.composeEdit()
        }
        try {
            until { story.available }
            request()
            replayAndOpenDraft(other, false)
            assertFalse(story.canAppendReplay)
            story.continueVideo()
            replayAndOpenDraft(id, true)
            assertTrue(story.canAppendReplay)
            ok("""{"sources":[{"file_id":"$other","revision":"earlier"},{"file_id":"$file","revision":"cut"}],"instructions":{"scenes":[{"source":0,"start_ms":12000,"end_ms":14500},{"source":1,"start_ms":200,"end_ms":1700}],"order":[0,1],"links":[]}}""")
            story.appendReplay()
            until { !story.busy }
            val copy = request()
            assertEquals("GET", copy.method)
            assertEquals("/p/api/v1/story/edits/from-replay/$id", copy.path)
            val expected = listOf(StoryScene(1, 12_000, 14_500), StoryScene(0, 200, 1_700))
            assertEquals(expected, story.draft.scenes)
            assertEquals(listOf(StoryBinding(other, "earlier")), story.draft.additional)
            time = 599_999
            assertTrue(story.canAppendReplay)
            time = 600_000
            assertFalse(story.canAppendReplay)
            story.appendReplay()
            assertFalse(story.busy)
            assertEquals(expected, story.draft.scenes)
            story.continueVideo()
            replayAndOpenDraft(other, true)
            server.enqueue(MockResponse().setResponseCode(404))
            story.appendReplay()
            until { !story.busy }
            assertEquals("/p/api/v1/story/edits/from-replay/$other", request().path)
            assertFalse(story.canAppendReplay)
            assertEquals(expected, story.draft.scenes)
            assertNotNull(story.message)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun documentPickerSurvivesTemporaryBackgroundButRejectsChangedParentsAndReusedResults() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            story.show()
            ok("""{"edits":[]}""")
            story.listEdits()
            until { !story.busy }
            story.requestImport()
            val first = requireNotNull(story.document)
            admitted = false
            story.interrupt()
            assertTrue(story.open)
            var reads = 0
            val scene = StoryInstructions(listOf(StoryScene(0, 0, 1_000)), listOf(0))
            val edition = StoryEdition(StoryWork.Unknown, "b".repeat(64), 80_000)
            ok("""{"sources":[{"status":"exact","binding":{"file_id":"$file","revision":"cut"}}]}""")
            story.documentResult(first) { reads++; StoryManifest(1, listOf(edition), scene) }
            delay(310)
            assertEquals(0, reads)
            assertFalse(playing)
            admitted = true
            until { story.review != null }
            assertEquals(1, reads)
            assertTrue(requireNotNull(story.review).reviewed)
            story.back()
            story.requestImport()
            val second = requireNotNull(story.document)
            story.documentResult(first) { reads++; null }
            intent++
            story.documentResult(second) { reads++; null }
            until { !story.open }
            assertEquals(1, reads)
            assertEquals(3, server.requestCount)
            assertFalse(playing)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun linksOnlyRequireConfirmationToDeleteAndNeverPlayAsFullEdits() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            story.show()
            ok("""{"edits":[{"id":"$id","name":"Echo","duration_ms":0,"links":1,"position_ms":0,"revision":0}]}""")
            story.listEdits()
            until { !story.busy }
            val entry = requireNotNull(story.edits).single()
            story.select(entry)
            story.playEdit(entry, false)
            story.delete(entry)
            assertFalse(story.busy)
            story.askDelete(entry)
            story.back()
            assertSame(entry, story.selected)
            assertFalse(story.deleting)
            story.askDelete(entry)
            ok(""""$id"""")
            story.delete(entry)
            until { !story.busy }
            assertTrue(requireNotNull(story.edits).isEmpty())
            assertEquals(3, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun explicitEditHandsOffContiguousWindowsWithAcknowledgedProgressOnly() = runBlocking {
        fun group(mime: String, language: String, chosen: Boolean) = Tracks.Group(
            TrackGroup(Format.Builder().setSampleMimeType(mime).setLanguage(language).build()),
            false, intArrayOf(C.FORMAT_HANDLED), booleanArrayOf(chosen))
        tracks = Tracks(listOf(group("audio/ac3", "ar", false), group("audio/aac", "de", true),
            group("text/vtt", "fr", true)))
        source()
        val story = session()
        val observation = launch { story.observe() }
        val firstId = "30000000-0000-4000-8000-000000000003"
        val secondId = "40000000-0000-4000-8000-000000000004"
        try {
            until { story.available }
            request()
            story.show()
            ok("""{"edits":[{"id":"$id","name":"Side story","duration_ms":26000,"links":0,"position_ms":10000,"revision":5}]}""")
            story.listEdits()
            until { !story.busy }
            assertEquals("/p/api/v1/story/edits?file_id=$file", request().path)
            val item = requireNotNull(story.edits).single()
            story.playEdit(item, resume = true)
            story.select(item)
            assertSame(item, story.selected)
            assertNull(story.reader)
            assertEquals(2, server.requestCount)
            story.back()
            assertNull(story.selected)
            assertTrue(story.open)
            story.select(item)
            ok("""{"start_ms":10000,"total_ms":26000,"next_ms":22000,"reel":{"id":"$firstId","bytes":6,"duration_ms":12000,"clips":1}}""")
            story.playEdit(item, resume = true)
            until { !story.busy }
            val first = requireNotNull(story.reader)
            val decoder = ReplayPlayer()
            story.attachDecoder(first, decoder.player)
            assertFalse(story.seekScene(true))
            story.playedFrame(first)
            val play = request()
            assertEquals("/p/api/v1/story/edits/$id/window", play.path)
            assertEquals("""{"start_ms":10000,"include_unseen":true,"expected_revision":5,"audio_language":"de","language":"fr"}""",
                play.body.readUtf8())
            tracks = Tracks.EMPTY
            assertFalse(playing)

            ok("""{"start_ms":22000,"total_ms":26000,"next_ms":null,"reel":{"id":"$secondId","bytes":6,"duration_ms":4000,"clips":1}}""")
            server.enqueue(MockResponse().setResponseCode(206).setBody("abcdef")
                .setHeader("Content-Type", "video/mp4").setHeader("Content-Range", "bytes 0-5/6"))
            story.sampleEdit(first, 2_500, paused = false)
            until { server.requestCount == 5 && story.playback?.preparing == false }
            val ahead = request()
            assertEquals("/p/api/v1/story/edits/$id/window", ahead.path)
            assertEquals("""{"start_ms":22000,"include_unseen":true,"expected_revision":5,"audio_language":"de","language":"fr"}""",
                ahead.body.readUtf8())
            val preload = request()
            assertEquals("/p/api/v1/story/reels/$secondId", preload.path)
            assertEquals("bytes=0-5", preload.getHeader("Range"))
            assertSame(first, story.reader)
            assertEquals(12_500L, story.playback?.position)
            ok("6")
            story.ended(first, failed = false)
            assertSame(first, story.reader)
            assertTrue(story.busy)
            assertFalse(story.mediaControl(PlaybackControl.SetPlaying(true)))
            until { !story.busy }
            val checkpoint = request()
            assertEquals("PUT", checkpoint.method)
            assertEquals("/p/api/v1/story/edits/$id/checkpoint", checkpoint.path)
            assertEquals("""{"expected_revision":5,"reel_id":"$firstId","position_ms":22000}""", checkpoint.body.readUtf8())
            val next = requireNotNull(story.reader)
            assertEquals(secondId, next.reel.id)
            assertFalse(first.current())
            story.detachDecoder(first)
            story.attachDecoder(next, decoder.player)
            story.ended(first, failed = true)
            assertSame(next, story.reader)
            assertFalse(playing)
            ok("7")
            story.ended(next, failed = false)
            until { !story.open }
            assertEquals("""{"expected_revision":6,"reel_id":"$secondId","position_ms":26000}""", request().body.readUtf8())
            assertEquals(7, server.requestCount)
            assertTrue(playing)
            assertEquals(30_000L, position)
            assertEquals(2L, intent)
            story.show()
            ok("""{"edits":[]}""")
            story.listEdits()
            until { !story.busy }
            story.composeEdit()
            assertTrue(story.authoring)
            assertFalse(story.canAppendReplay)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test
    @Config(qualifiers = "w480dp-h720dp-mdpi")
    @LooperMode(LooperMode.Mode.PAUSED)
    fun scenePickerUsesEachOccurrenceOnTheEditClockOnlyAfterAnExplicitChoice() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        val manifest = StoryManifest(1, listOf(
            StoryEdition(StoryWork.Unknown, "a".repeat(64), 80_000),
            StoryEdition(StoryWork.Episode(8, 0, 3), "b".repeat(64), 90_000),
        ), StoryInstructions(
            listOf(StoryScene(0, 600, 2_200), StoryScene(1, 70_000, 71_211)), listOf(1, 0, 1),
        )).portable().decodeToString()
        try {
            until { story.available }
            request()
            story.show()
            ok("""{"edits":[{"id":"$id","name":"Mix","duration_ms":4022,"links":0,"position_ms":120,"revision":5}]}""")
            story.listEdits()
            until { !story.busy }
            request()
            val item = requireNotNull(story.edits).single()
            story.browseScenes(item)
            assertFalse(story.busy)
            story.select(item)
            ok(manifest)
            story.browseScenes(item)
            until { !story.busy }
            val get = request()
            assertEquals("GET", get.method)
            assertEquals("/p/api/v1/story/edits/$id", get.path)
            val rows = requireNotNull(story.sceneStarts)
            assertEquals(listOf(1, 2, 3), rows.map { it.ordinal })
            assertEquals(listOf(0L, 1_211L, 2_811L), rows.map { it.offset })
            assertEquals(listOf(0, null, 0), rows.map { it.season })
            assertEquals(listOf(3, null, 3), rows.map { it.episode })
            assertNull(story.reader)
            Screen().use { screen ->
                screen.show { StoryChoices(story, tv = true) }
                val labels = screen.nodes().flatMap { node ->
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
                }
                assertTrue(labels.any { it.contains("scenes you haven’t watched") })
                assertTrue("Scene 3 · 0:02 · S0 E3" in labels)
                val back = screen.tagged("story:close-scenes")
                assertTrue(back.config[SemanticsProperties.Focused])
                assertTrue(back.config[SemanticsActions.OnClick].action!!.invoke())
            }
            assertSame(item, story.selected)
            assertNull(story.sceneStarts)
            assertFalse(playing)
            ok(manifest)
            story.browseScenes(item)
            until { !story.busy }
            request()
            story.playScene(item, rows.last()) // stale row from the previous picker
            story.playEdit(item, resume = true)
            assertFalse(story.busy)
            assertEquals(4, server.requestCount)
            val chosen = requireNotNull(story.sceneStarts).last()
            ok("""{"start_ms":2810,"total_ms":4022,"next_ms":null,"reel":{"id":"$id","bytes":6,"duration_ms":1212,"clips":1}}""")
            story.playScene(item, chosen)
            until { !story.busy }
            request()
            assertNull(story.reader)
            assertNotNull(story.message)
            ok("""{"start_ms":2811,"total_ms":4022,"next_ms":null,"reel":{"id":"$id","bytes":6,"duration_ms":1211,"clips":1}}""")
            story.playScene(item, chosen)
            until { !story.busy }
            val play = request()
            assertEquals("/p/api/v1/story/edits/$id/window", play.path)
            assertEquals("""{"start_ms":2811,"include_unseen":true,"expected_revision":5}""", play.body.readUtf8())
            assertEquals(2_811L, story.playback?.position)
            assertNull(story.sceneStarts)
            story.back()
            until { !story.open }
            assertEquals(6, server.requestCount) // no progress for a scene never rendered
            assertTrue(playing)
            assertEquals(30_000L, position)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun switchingScreensKeepsOnlyTheObservedTailWithoutWaitingForTheNextReport() = runBlocking {
        source()
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            assertEquals("/p/api/v1/story/source/$file", request().path)
            val prior = samples
            time = 500
            position = 30_500
            until { samples > prior }
            admitted = false
            story.interrupt()
            position = 77_000
            story.stop()
            story.stop()
            val tail = request()
            assertEquals("/p/api/v1/story/coverage", tail.path)
            val body = tail.body.readUtf8()
            assertTrue(body.contains("""{"file_id":"$file","revision":"cut","spans":"""))
            assertTrue(body.contains("""[{"start_ms":30000,"end_ms":30500}]"""))
            assertEquals(2, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun headsetAndSceneControlsStayLocalAndAudioLossCancelsAutomaticResume() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            story.show()
            assertTrue(story.owns(parent))
            assertFalse(story.mediaControl(PlaybackControl.SetPlaying(true)))
            ok("""{"reel":{"id":"$id","bytes":600,"duration_ms":12000,"clips":3,"moments":[{"until_ms":4000,"source_ms":90000},{"until_ms":7000,"source_ms":220000},{"until_ms":12000,"source_ms":230000}]}}""")
            story.preview(StoryMode.Recap)
            until { !story.busy }
            val reader = requireNotNull(story.reader)
            val child = ReplayPlayer()
            story.attachDecoder(reader, child.player)
            fun key(code: Int) = story.mediaKey(KeyEvent(KeyEvent.ACTION_DOWN, code))
            assertTrue(key(KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE))
            assertFalse(child.playing)
            assertTrue(story.seekScene(true))
            assertFalse(child.playing)
            assertTrue(key(KeyEvent.KEYCODE_MEDIA_NEXT))
            assertFalse(story.seekScene(true))
            assertTrue(key(KeyEvent.KEYCODE_MEDIA_PREVIOUS))
            assertEquals(listOf(4_000L, 7_000L, 4_000L), child.seeks)
            assertFalse(story.mediaControl(PlaybackControl.Seek(12_000)))
            assertTrue(story.mediaControl(PlaybackControl.SetPlaying(true)))
            assertTrue(child.playing)
            assertFalse(playing)
            story.externalInterruption(reader)
            story.back()
            assertFalse(child.playing)
            assertFalse(playing)
            assertEquals(30_000L, position)
            assertEquals(1L, intent)
            assertFalse(key(KeyEvent.KEYCODE_MEDIA_PLAY))
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    private fun tools(enabled: Boolean = false) = ok(
        """{"file_id":"$file","enabled":$enabled,"tools":true,"revision":"cut","file_revision":"edition"}""")

    private fun exchangeReply() = ok("""{"reel":{"id":"$id","bytes":73,"duration_ms":1000,"clips":1,
        "moments":[{"until_ms":1000,"source_ms":30100}]}}""")

    @Test fun toolsDoNotEnrollAViewerAndTheReplayReturnsToTheirRunningFrameAndTracks() = runBlocking {
        fun track(mime: String, language: String, selected: Boolean) = Tracks.Group(
            TrackGroup(Format.Builder().setSampleMimeType(mime).setLanguage(language).build()),
            false, intArrayOf(C.FORMAT_HANDLED), booleanArrayOf(selected))
        tracks = Tracks(listOf(track("audio/ac3", "ar", false), track("audio/aac", "de", true),
            track("text/vtt", "fr", true)))
        tools()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.exchangeAvailable }
            request()
            assertFalse(story.available)
            assertFalse(story.enabled)
            assertNull(story.beforeScreenInput(PlaybackControl.SeekBack))
            story.show()
            assertFalse(story.open)
            time = 1400
            position = 31_400
            exchangeReply()
            story.exchange()
            assertTrue(story.exchanging)
            assertFalse(playing)
            until { !story.busy }
            val item = requireNotNull(story.reader)
            val call = request()
            assertEquals("/p/api/v1/story/exchange", call.path)
            val body = call.body.readUtf8()
            assertTrue(body.contains("\"from_ms\":30000"))
            assertTrue(body.contains("\"position_ms\":31400"))
            assertTrue(body.contains("\"language\":\"fr\""))
            assertTrue(body.contains("\"audio_language\":\"de\""))
            val child = ReplayPlayer().apply { playing = false }
            assertFalse(story.startCaptioned(item, child.player))
            assertTrue(story.mediaControl(PlaybackControl.SetPlaying(true)))
            assertFalse(child.playing)
            child.tracks = Tracks(listOf(track("text/vtt", "fr", true)))
            assertTrue(story.startCaptioned(item, child.player))
            assertTrue(child.playing)
            assertFalse(playing)
            assertFalse(story.seekScene(false))
            story.ended(item, failed = false)
            assertFalse(child.playing)
            assertTrue(playing)
            assertEquals(31_400L, position)
            assertEquals(2L, intent)
            assertFalse(story.open)
            assertFalse(item.current())
            assertEquals(2, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun exchangeNeverFillsASeekGapOrReversesAnInterveningIntent() = runBlocking {
        tools()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.exchangeAvailable }
            request()
            position = 62_000
            time = 500
            story.exchange()
            assertTrue(story.exchanging)
            assertFalse(story.busy)
            assertTrue(story.message.orEmpty().contains("without skipping"))
            assertEquals(1, server.requestCount)
            story.back()
            assertTrue(playing)
            position = 63_000
            time = 1500
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"reel":null}}""")
                .setBodyDelay(800, TimeUnit.MILLISECONDS))
            story.exchange()
            until { server.requestCount == 2 }
            assertTrue(story.busy)
            intent++
            story.back()
            assertFalse(story.open)
            assertFalse(playing)
            assertNull(story.reader)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun captionMissesExplainWhatCanChangeAndOnlyATransientFailureOffersRetry() = runBlocking {
        tools()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.exchangeAvailable }
            request()
            time = 1500
            position = 31_500
            for ((reason, explanation) in listOf(
                "no_text_track" to "text subtitle track",
                "dialogue_disabled" to "server operator",
                "subtitle_unavailable" to "another subtitle language",
                "no_dialogue" to "this part",
            )) {
                ok("""{"reel":null,"reason":"$reason"}""")
                story.exchange()
                until { !story.busy }
                assertEquals("/p/api/v1/story/exchange", request().path)
                assertTrue(story.message.orEmpty().contains(explanation))
                assertTrue(story.canRewind)
                assertFalse(story.retryableExchange)
                story.retryExchange()
                assertFalse(story.busy)
                assertFalse(playing)
                story.back()
                assertTrue(playing)
            }
            server.enqueue(MockResponse().setResponseCode(503))
            story.exchange()
            until { !story.busy }
            request()
            assertTrue(story.retryableExchange)
            exchangeReply()
            story.retryExchange()
            until { !story.busy }
            story.ended(requireNotNull(story.reader), failed = false)
            assertTrue(playing)
            assertEquals(31_500L, position)
            assertEquals(7, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun aPausedExchangeRestoresPauseAndADecoderFailureOffersRetryOnTheSameFrame() = runBlocking {
        tools()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.exchangeAvailable }
            request()
            time = 1500
            position = 31_500
            playing = false
            exchangeReply()
            story.exchange()
            until { !story.busy }
            request()
            story.ended(requireNotNull(story.reader), failed = true)
            assertTrue(story.open && story.retryableExchange)
            assertFalse(playing)
            assertNull(story.reader)
            exchangeReply()
            story.retryExchange()
            until { !story.busy }
            request()
            story.ended(requireNotNull(story.reader), failed = false)
            assertFalse(story.open)
            assertFalse(playing)
            assertEquals(0L, intent)
            assertEquals(31_500L, position)
            assertEquals(3, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @LooperMode(LooperMode.Mode.PAUSED)
    fun televisionKeepsTheReasonAndExplicitRewindVisibleWithoutReturningToAStoryMenu() = runBlocking {
        tools()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.exchangeAvailable }
            request()
            time = 1200
            position = 31_200
            onSeek = { position = it }
            ok("""{"reel":null,"reason":"no_dialogue"}""")
            story.exchange()
            until { !story.busy }
            RenderedScreen(960, 540) { StoryPanel(story, tv = true, parent = parent) }.use { screen ->
                assertEquals("Return to 0:31", screen.focused())
                assertTrue(screen.visible("No timed dialogue is available for this part."))
                assertEquals("Rewind 10 seconds", screen.says("story:exchange-rewind"))
                assertEquals(31_200L, position)
                assertFalse(playing)
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertEquals("Rewind 10 seconds", screen.focused())
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFalse(story.open)
                assertTrue(playing)
                assertEquals(21_200L, position)
                assertEquals(2, server.requestCount)
            }
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun anchorRequiresObservedLocalInputDuringEnrolledSoloPlayback() = runBlocking {
        tools(enabled = true)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.exchangeAvailable }
            request()
            assertNull(story.beforeScreenInput(PlaybackControl.SetPlaying(false)))
            assertNull(story.beforeScreenInput(PlaybackControl.Next))
            assertNull(story.beforeScreenInput(PlaybackControl.Previous))
            playing = false
            assertNull(story.beforeScreenInput(PlaybackControl.SeekBack))
            playing = true
            requireNotNull(story.beforeScreenInput(PlaybackControl.SeekForward)).invoke()
            val ignored = requireNotNull(story.beforeScreenInput(PlaybackControl.Seek(55_000)))
            position += 10
            ignored()
            delay(500)
            assertEquals(1, server.requestCount)
            val first = requireNotNull(story.beforeScreenInput(PlaybackControl.SeekBack))
            position = 20_000
            first()
            val second = requireNotNull(story.beforeScreenInput(PlaybackControl.SeekForward))
            ok("""{"anchor":{"file_id":"$file","file_revision":"edition","position_ms":20000}}""")
            position = 50_000
            second()
            until { server.requestCount >= 2 }
            val write = request()
            assertEquals("/p/api/v1/story/anchor", write.path)
            assertEquals("""{"file_id":"$file","revision":"cut","position_ms":20000}""", write.body.readUtf8())
            val third = requireNotNull(story.beforeScreenInput(PlaybackControl.SeekBack))
            position = 10_000
            third()
            story.interrupt()
            delay(500)
            assertEquals(2, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun replayFlushesActualTimeBeforePreviewAndRestoresTheParent() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            val prior = samples
            time = 500
            position = 30_500
            until { samples > prior }
            time = 608
            position = 30_608
            story.show()
            assertFalse(playing)
            source()
            server.enqueue(MockResponse().setBody(
                """{"status":"success","data":{"reel":{"id":"$id","bytes":6,"duration_ms":12000,"clips":1}}}"""))
            story.preview(StoryMode.Callback)
            until { !story.busy }
            val reader = requireNotNull(story.reader)
            assertEquals("/p/api/v1/story/source/$file", server.takeRequest().path)
            val report = server.takeRequest()
            assertEquals("/p/api/v1/story/coverage", report.path)
            assertTrue(report.body.readUtf8().contains("""{"start_ms":30000,"end_ms":30608}"""))
            assertEquals("/p/api/v1/story/preview", server.takeRequest().path)
            story.ended(reader, false)
            assertFalse(reader.current())
            assertFalse(story.open)
            assertTrue(playing)
            assertEquals(30_608L, position)
            assertEquals(2L, intent)
            assertEquals(3, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun rejectedCoveragePermanentlyRetiresTheDecoderAcrossNewScreens() = runBlocking {
        source()
        val pin = StorySourcePin()
        val story = session(pin)
        val observation = launch { story.observe() }
        try {
            until { story.available }
            request()
            val before = samples
            time = 500
            position = 30_500
            until { samples > before }
            story.show()
            server.enqueue(MockResponse().setResponseCode(409))
            story.preview(StoryMode.Recap)
            until { !story.busy }
            assertEquals("/p/api/v1/story/coverage", request().path)
            assertTrue(story.sourceChanged)
            assertNull(story.reader)
            story.settings(null)
            assertFalse(story.busy)
            story.back()
            assertTrue(playing)
        } finally { story.stop(); observation.cancelAndJoin() }
        val recreated = session(pin)
        recreated.observe()
        assertFalse(recreated.available)
        assertEquals(2, server.requestCount)
    }

    @Test fun aManualRetryAfterATransientFailureCannotAdoptAReplacement() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            val before = samples
            time = 500
            position = 30_500
            until { samples > before }
            story.show()
            server.enqueue(MockResponse().setResponseCode(503))
            story.preview(StoryMode.Callback)
            until { !story.busy }
            assertTrue(story.unverified)
            assertFalse(story.sourceChanged)
            ok("""{"file_id":"$file","enabled":true,"revision":"new","can_manage":true}""")
            story.settings(null)
            until { !story.busy }
            assertTrue(story.sourceChanged)
            story.preview(StoryMode.Callback)
            story.settings(true)
            assertFalse(story.busy)
            assertEquals(3, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun detailsHearsOnceThatAnotherFileOfTheTitleHasNoStory() = runBlocking {
        playing = false
        val notices = mutableListOf<String>()
        val pin = StorySourcePin().also { it.retire(); it.entry = StoryEntry(position, intent) }
        // The second screen is the same player after a turn of the phone.
        repeat(2) {
            val story = StorySession(connection, parent, this, { admitted }, { true }, { intent }, sourcePin = pin, playerNotice = { notices += it })
            story.observe()
            assertFalse(story.available || story.exchangeAvailable || story.open)
        }
        assertEquals(listOf("Story isn’t available here. Press play to continue."), notices)
        assertEquals(0, server.requestCount)
    }

    @Test fun onlyAConfirmedSettingChangeCanRotateAnActivePin() {
        val pin = StorySourcePin()
        assertTrue(pin.accept(StorySource(file, "disabled", false, fileRevision = "edition")))
        val first = StorySource(file, "first", true, fileRevision = "edition")
        assertTrue(pin.accept(first, toggled = true))
        assertTrue(pin.accept(first))
        assertFalse(pin.accept(StorySource(file, "other", true, fileRevision = "edition"), toggled = true))
        assertFalse(pin.accept(first))
    }

    @Test fun replacingAFileDuringOptInCannotTransferPlayedTimeToTheNewEdition() {
        for ((before, after) in listOf("cut" to "replacement", "cut" to null, null to "cut",
            null to null, "" to "")) {
            val pin = StorySourcePin()
            assertTrue(pin.accept(StorySource(file, "off", false, fileRevision = before)))
            assertFalse(pin.accept(StorySource(file, "on", true, fileRevision = after), toggled = true))
            assertTrue(pin.retired)
        }
        val mismatch = StorySourcePin()
        assertTrue(mismatch.accept(StorySource(file, "same", true, fileRevision = "one")))
        assertFalse(mismatch.accept(StorySource(file, "same", true, fileRevision = "two")))
        val legacy = StorySourcePin()
        assertTrue(legacy.accept(StorySource(file, "same", true)))
        assertTrue(legacy.accept(StorySource(file, "same", true)))
    }

    @Test fun newerIntentAndLostAuthorityCannotBeUndoneByClosingStory() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            story.show()
            intent++
            story.back()
            assertFalse(playing)
            story.show()
            story.back()
            assertFalse("Already paused stays paused", playing)
            playing = true
            story.show()
            admitted = false
            story.back()
            assertFalse(playing)
            assertEquals(1, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun acknowledgedEraseConfirmsOnceAndReturnsToTheSamePauseWithoutOfferingSetup() = runBlocking {
        playing = false
        source(pause = true)
        ok(linked)
        val notices = mutableListOf<String>()
        val story = StorySession(connection, parent, this, { admitted }, { true }, { intent },
            { samples++; time }, playerNotice = { notices.add(it) })
        val observation = launch { story.observe() }
        try {
            until { story.card != null }
            story.show()
            story.confirmErase()
            ok("""{"enabled":false}""")
            source(enabled = false, pause = true)
            story.settings(false)
            until { !story.busy }
            assertFalse(story.enabled)
            assertFalse(story.open)
            assertEquals(listOf("Story is off. Only your Story data was deleted."), notices)
            val before = samples
            until { samples > before }
            assertNull(story.card)
            assertFalse(playing)
            assertEquals(0L, intent)
            assertEquals(4, server.requestCount)
            story.show()
            assertTrue(story.open)
            assertFalse(story.enabled)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun onlyConfirmedEraseSendsAPutAndAnUncertainResultStopsCollection() = runBlocking {
        source()
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            story.show()
            story.settings(false)
            story.confirmErase()
            story.back()
            assertFalse(story.confirming)
            assertTrue(story.open)
            assertEquals(1, server.requestCount)
            story.confirmErase()
            server.enqueue(MockResponse().setResponseCode(503))
            story.settings(false)
            until { !story.busy }
            assertTrue(story.unverified)
            story.preview(StoryMode.Recap)
            assertEquals(2, server.requestCount)
            server.takeRequest()
            val write = server.takeRequest()
            assertEquals("PUT", write.method)
            assertEquals("""{"enabled":false}""", write.body.readUtf8())
            source(false)
            story.settings(null)
            until { !story.busy }
            assertFalse(story.unverified)
            assertFalse(story.enabled)
            assertEquals("GET", server.takeRequest().method)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun pauseReportsTheLatestCoverageThenReadsOnceWithoutCreatingAReplay() = runBlocking {
        source(pause = true)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available && samples >= 2 }
            request()
            position += 650
            time += 650
            val before = samples
            until { samples > before }
            assertEquals(1, server.requestCount)
            source(pause = true)
            ok(linked)
            parent.pause()
            until { story.card != null }
            val coverage = request()
            assertEquals("/p/api/v1/story/coverage", coverage.path)
            assertTrue(coverage.body.readUtf8().contains("""{"start_ms":30000,"end_ms":30650}"""))
            val context = request()
            assertEquals("/p/api/v1/story/context", context.path)
            assertTrue(context.body.readUtf8().contains("\"position_ms\":30650"))
            val token = requireNotNull(story.card)
            story.show()
            assertSame(token, story.moment)
            story.back()
            assertFalse(playing)
            assertEquals(30_650L, position)
            story.dismissCard(token)
            assertNull(story.card)
            delay(400)
            assertEquals(3, server.requestCount)
            position += 100
            story.shortcut(token, StoryShortcut.Recent)
            assertFalse(story.open)
            story.interrupt()
            assertNull(story.moment)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun invitationAndDeviceVisibilityNeverEnrollOrDelete() = runBlocking {
        source(enabled = false, pause = true)
        playing = false
        val app = org.robolectric.RuntimeEnvironment.getApplication()
        val device = StoryCardPreference(app)
        val story = StorySession(connection, parent, this, { admitted }, { true }, { intent },
            saveHidden = { device.hidden = it })
        val observation = launch { story.observe() }
        try {
            until { story.card != null }
            val token = requireNotNull(story.card)
            assertFalse(story.enabled)
            assertNull(token.context)
            story.shortcut(token, StoryShortcut.Explore)
            assertTrue(story.open)
            story.hideOnPause(true)
            story.back()
            assertTrue(StoryCardPreference(app).hidden)
            assertNull(story.card)
            story.show()
            story.hideOnPause(false)
            story.back()
            assertFalse(StoryCardPreference(app).hidden)
            delay(400)
            assertNull(story.card)
            assertEquals(1, server.requestCount)
            assertEquals("GET", request().method)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun hiddenCardsStillAllowManualContextAndRejectLateActionsAfterASeekOrPartyChange() = runBlocking {
        source(pause = true)
        playing = false
        var party = false
        val story = StorySession(connection, parent, this, { admitted }, { true }, { intent },
            shared = { party }, initiallyHidden = true)
        val observation = launch { story.observe() }
        try {
            until { story.available }
            delay(800)
            assertEquals(1, server.requestCount)
            assertNull(story.moment)
            ok(clue)
            story.show()
            until { story.moment?.context != null }
            val old = requireNotNull(story.moment)
            story.hideOnPause(false)
            story.back()
            position += 100
            story.shortcut(old, StoryShortcut.Callback)
            assertFalse(story.open)
            party = true
            until { story.moment == null }
            assertNull(story.card)
            assertEquals(2, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun resumeCancelsAnOutstandingReadAndDropsItsLateLine() = runBlocking {
        source(pause = true)
        playing = false
        server.enqueue(MockResponse().setBody("""{"status":"success","data":$clue}""")
            .setBodyDelay(2, TimeUnit.SECONDS))
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { server.requestCount == 2 }
            val token = requireNotNull(story.moment)
            assertNull(token.context)
            parent.play()
            until { story.moment == null }
            assertNull(story.card)
            assertTrue(token.read?.isCancelled == true)
            assertNull(token.context)
            assertTrue(playing)
            assertEquals(1L, intent)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun aFailedContextLeavesTheMenuUsableAndAnExplicitRetryCanRepairIt() = runBlocking {
        source(pause = true)
        playing = false
        server.enqueue(MockResponse().setResponseCode(503))
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.moment?.failed == true }
            assertNull(story.card)
            story.show()
            assertTrue(story.open)
            assertFalse(story.busy)
            assertFalse(story.unverified)
            ok("""{"reel":null,"reason":"no_dialogue"}""")
            story.preview(StoryMode.Callback)
            until { !story.busy }
            assertTrue(story.message.orEmpty().contains("Catch me up"))
            ok(recent)
            story.retryContext()
            until { story.moment?.context != null }
            assertNull(story.message)
            assertFalse(story.busy)
            assertEquals(4, server.requestCount)
            story.preview(StoryMode.Callback)
            assertFalse(story.busy)
            assertTrue(story.message.orEmpty().contains("No embedded subtitles"))
            assertEquals(4, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun pauseFollowsTheDisplayedWholePhraseWhileBrowseKeepsTheFullList() = runBlocking {
        source(pause = true)
        playing = false
        ok("""{"season":1,"episode":4,"dialogue":"available","authored":false,
            "line":{"season":1,"episode":4,"source_ms":29000,"text":"Which safe does the brass key open on the train?"},
            "earlier":{"season":1,"episode":2,"source_ms":12040,"text":"The brass key unlocks the station safe."},
            "can_search":true,"pause_thread":2,
            "threads":{"phrases":["rain","train ticket","brass key"]},"recent_ms":8000,
            "can_include_earlier":false,"includes_earlier":false}""")
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.card != null }
            val token = requireNotNull(story.card)
            assertEquals("brass key", token.context?.phrase)
            assertTrue(token.canRead)
            assertFalse(token.lineRevealed)
            assertNull(token.visiblePhrase)
            story.shortcut(token, StoryShortcut.Follow)
            assertFalse(story.open)
            position += 100
            story.readLine(token)
            assertFalse(token.lineRevealed)
            position -= 100
            story.readLine(token)
            assertTrue(token.lineRevealed)
            assertFalse(token.canRead)
            assertEquals("brass key", token.visiblePhrase)
            assertFalse(story.open)
            assertEquals(2, server.requestCount)
            ok("""{"reel":null,"reason":"no_match"}""")
            story.shortcut(token, StoryShortcut.Follow)
            until { !story.busy }
            request()
            request()
            val body = request().body.readUtf8()
            assertTrue(body.contains("\"mode\":\"thread\""))
            assertTrue(body.contains("\"query\":\"brass key\""))
            story.browseThreads()
            assertEquals(listOf("rain", "train ticket", "brass key"), story.phrases)
            assertEquals(3, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun earlierEpisodesAreOptionalVisitScopedAndCannotBecomeAnEdit() = runBlocking {
        source(pause = true)
        playing = false
        ok(show)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.card != null }
            request()
            assertFalse(request().body.readUtf8().contains("include_earlier"))
            val token = requireNotNull(story.card)
            story.shortcut(token, StoryShortcut.Earlier)
            assertEquals(StoryConfirmation.Earlier, story.confirmation)
            assertFalse(story.includeEarlier)
            assertEquals(2, server.requestCount)
            story.back()
            assertNull(story.confirmation)
            story.confirmExtra(token)
            assertFalse(story.includeEarlier)
            assertFalse(story.open)
            assertNull(story.card)
            story.show()
            story.act(token, StoryShortcut.Earlier)
            assertFalse(story.recapAfterConfirm)
            ok(clue.replace("includes_earlier\":false", "includes_earlier\":true"))
            story.confirmExtra(token)
            until { story.moment?.context?.includesEarlier == true }
            assertTrue(request().body.readUtf8().contains("\"include_earlier\":true"))
            assertTrue(story.includeEarlier)
            story.browseThreads()
            assertEquals(listOf("compass"), story.phrases)
            ok("""{"reel":{"id":"$id","bytes":600,"duration_ms":4000,"clips":2}}""")
            story.followPhrase("compass")
            until { !story.busy }
            val preview = request()
            assertEquals("/p/api/v1/story/preview", preview.path)
            assertTrue(preview.body.readUtf8().contains("\"include_earlier\":true"))
            val reader = requireNotNull(story.reader)
            story.playedFrame(reader)
            story.ended(reader, false)
            assertFalse(playing)
            assertTrue(story.includeEarlier)
            story.show()
            ok("""{"edits":[]}""")
            story.listEdits()
            until { !story.busy }
            story.composeEdit()
            assertFalse(story.canAppendReplay)
            story.interrupt()
            assertFalse(story.includeEarlier)
            assertNull(story.moment)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun movieSoFarAlwaysRequiresAnotherConfirmationAndNeverAltersTheParent() = runBlocking {
        source(pause = true)
        playing = false
        ok("""{"dialogue":"no_coverage","authored":false,"callback":"no_coverage","thread":"no_coverage",
            "recap":"no_coverage","can_search":false,"threads":{"phrases":[]},"recent_ms":0,
            "can_recap_movie":true,"can_include_earlier":false,"includes_earlier":false}""")
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.card != null }
            request()
            request()
            val token = requireNotNull(story.card)
            story.show()
            story.preview(StoryMode.MovieSoFar)
            assertFalse(story.busy)
            story.act(token, StoryShortcut.Movie)
            assertEquals(StoryConfirmation.Movie, story.confirmation)
            assertEquals(2, server.requestCount)
            ok("""{"reel":null}""")
            story.confirmExtra(token)
            until { !story.busy }
            val sent = request().body.readUtf8()
            assertTrue(sent.contains("\"mode\":\"movie_so_far\""))
            assertFalse(sent.contains("include_earlier"))
            assertNull(story.confirmation)
            assertNotNull(story.message)
            story.preview(StoryMode.MovieSoFar)
            assertFalse(story.busy)
            story.back()
            assertEquals(3, server.requestCount)
            assertFalse(playing)
            assertEquals(30_000L, position)
            assertEquals(0L, intent)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun backDuringDetailsReadCannotRestoreTheSuggestionOrPrepareAnything() = runBlocking {
        playing = false
        source(pause = true)
        server.enqueue(MockResponse().setBody("""{"status":"success","data":$show}""")
            .setBodyDelay(1, TimeUnit.SECONDS))
        val pin = StorySourcePin().also { it.entry = StoryEntry(position, intent) }
        val story = session(pin)
        val observation = launch { story.observe() }
        try {
            until { story.open && server.requestCount == 2 }
            val token = requireNotNull(story.moment)
            assertNull(token.context)
            story.back()
            until { token.context != null }
            assertFalse(story.open)
            assertNull(story.card)
            assertNull(story.confirmation)
            assertNull(story.reader)
            assertEquals(0L, intent)
            story.show()
            assertTrue(story.open)
            assertSame(token, story.moment)
            assertNull(story.confirmation)
            assertEquals(2, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun detailsRechecksAfterAnExplicitOptInAndWaitsForSeparateSpoilerConsent() = runBlocking {
        playing = false
        source(enabled = false, pause = true)
        val pin = StorySourcePin().also { it.entry = StoryEntry(position, intent) }
        val story = session(pin)
        val observation = launch { story.observe() }
        try {
            until { story.open }
            assertFalse(story.enabled)
            assertEquals(1, server.requestCount)
            request()
            ok("""{"enabled":true}""")
            source(pause = true)
            ok(show)
            story.settings(true)
            until { story.confirmation == StoryConfirmation.Earlier }
            assertEquals("/p/api/v1/story/settings", request().path)
            assertEquals("/p/api/v1/story/source/$file", request().path)
            val context = request()
            assertEquals("/p/api/v1/story/context", context.path)
            assertFalse(context.body.readUtf8().contains("include_earlier"))
            assertTrue(story.enabled)
            assertTrue(story.recapAfterConfirm)
            assertFalse(story.includeEarlier)
            story.back()
            assertFalse(story.recapAfterConfirm)
            assertFalse(story.open)
            assertNull(story.card)
            assertNull(story.reader)
            assertEquals(4, server.requestCount)
            assertEquals(0L, intent)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun coldDetailsNeverOptInAndAMovieStillRequiresExplicitConfirmation() = runBlocking {
        playing = false
        for (enabled in listOf(false, true)) {
            source(enabled = enabled, pause = true)
            if (enabled) ok("""{"dialogue":"no_coverage","authored":false,"callback":"no_coverage","thread":"no_coverage",
                "recap":"no_coverage","can_search":false,"threads":{"phrases":[]},"recent_ms":0,
                "can_recap_movie":true,"can_include_earlier":false,"includes_earlier":false}""")
            val pin = StorySourcePin().also { it.entry = StoryEntry(position, intent) }
            val story = session(pin)
            val observation = launch { story.observe() }
            try {
                until { story.open && (!enabled || story.confirmation != null) }
                assertEquals(enabled, story.enabled)
                assertEquals(if (enabled) StoryConfirmation.Movie else null, story.confirmation)
                assertFalse(story.busy)
                assertNull(story.reader)
                assertEquals(if (enabled) 3 else 1, server.requestCount)
                story.back()
                delay(400)
                assertFalse(story.open)
                assertNull(story.card)
                assertEquals(if (enabled) 3 else 1, server.requestCount)
                assertFalse(playing)
                assertEquals(0L, intent)
            } finally { story.stop(); observation.cancelAndJoin() }
        }
    }

    @Test fun coldSeriesDetailEntryOffersOneConfirmationBeforeReplayingEarlierEpisodes() = runBlocking {
        playing = false
        position = 0
        source(pause = true)
        ok(show)
        val pin = StorySourcePin().also { it.entry = StoryEntry(position, intent) }
        val story = session(pin)
        val observation = launch { story.observe() }
        try {
            until { story.confirmation != null }
            assertEquals(StoryConfirmation.Earlier, story.confirmation)
            assertTrue(story.recapAfterConfirm)
            assertFalse(story.includeEarlier)
            assertEquals(2, server.requestCount)
            ok("""{"season":1,"episode":4,"dialogue":"no_track","authored":false,"callback":"no_dialogue",
                "thread":"no_dialogue","can_search":true,"threads":{"phrases":[]},"recent_ms":0,
                "can_include_earlier":true,"includes_earlier":true}""")
            ok("""{"reel":{"id":"$id","bytes":600,"duration_ms":4000,"clips":2}}""")
            story.confirmExtra(requireNotNull(story.moment))
            until { story.reader != null }
            request()
            request()
            assertTrue(request().body.readUtf8().contains("\"include_earlier\":true"))
            val sent = request().body.readUtf8()
            assertTrue(sent.contains("\"mode\":\"recap\""))
            assertTrue(sent.contains("\"include_earlier\":true"))
            assertTrue(sent.contains("\"position_ms\":0"))
            story.ended(requireNotNull(story.reader), false)
            assertFalse(playing)
            assertEquals(0L, position)
            assertEquals(0L, intent)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun exactSoloDetailEntryChecksBeforePlayingAndConsumesTheRequestOnce() = runBlocking {
        source(pause = true)
        playing = false
        ok(recent)
        ok("""{"reel":{"id":"$id","bytes":600,"duration_ms":4000,"clips":2}}""")
        val pin = StorySourcePin().also { it.entry = StoryEntry(position, intent) }
        val story = session(pin)
        val observation = launch { story.observe() }
        try {
            until { story.reader != null }
            assertNull(pin.entry)
            assertTrue(story.open)
            assertEquals(position, story.pausedAt)
            request()
            assertEquals("/p/api/v1/story/context", request().path)
            assertTrue(request().body.readUtf8().contains("\"mode\":\"recap\""))
            story.ended(requireNotNull(story.reader), false)
            assertFalse(story.open)
            assertFalse(playing)
            assertEquals(0L, intent)
            assertEquals(30_000L, position)
            assertEquals(3, server.requestCount)
        } finally { story.stop(); observation.cancelAndJoin() }

        source(pause = true)
        pin.entry = StoryEntry(position, intent)
        intent++
        val replacement = StorySession(connection, parent, this, { admitted }, { true }, { intent },
            sourcePin = pin, initiallyHidden = true)
        val next = launch { replacement.observe() }
        try {
            until { replacement.available }
            assertNull(pin.entry)
            assertFalse(replacement.open)
            assertEquals(4, server.requestCount)
        } finally { replacement.stop(); next.cancelAndJoin() }
    }

    @Test
    @Config(qualifiers = "w480dp-h720dp-port-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @LooperMode(LooperMode.Mode.PAUSED)
    fun quietPauseKeepsThreadsAndRecentReplayInsideTheManualMenu() = runBlocking {
        source(pause = true)
        playing = false
        ok("""{"dialogue":"no_track","authored":false,"callback":"no_dialogue","thread":"no_dialogue",
            "can_search":true,"threads":{"phrases":["brass key","red compass"]},"recent_ms":12000,
            "can_include_earlier":false,"includes_earlier":false}""")
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.moment?.context != null }
            assertNull(story.card)
            assertEquals(2, server.requestCount)
            val token = requireNotNull(story.moment)
            story.show()
            assertEquals("brass key", token.context?.recurring)
            assertEquals("Replay last 12 seconds", token.context?.replayLabel)
            ok("""{"reel":null,"reason":"no_match"}""")
            story.act(token, StoryShortcut.Follow)
            until { !story.busy }
            request()
            request()
            val thread = request().body.readUtf8()
            assertTrue(thread.contains("\"mode\":\"thread\""))
            assertTrue(thread.contains("\"query\":\"brass key\""))
            ok("""{"reel":null}""")
            story.act(token, StoryShortcut.Recent)
            until { !story.busy }
            val replay = request().body.readUtf8()
            assertTrue(replay.contains("\"mode\":\"recent\""))
            assertTrue(replay.contains("\"query\":null"))
            assertFalse(playing)
            assertEquals(0L, intent)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test
    @Config(qualifiers = "w480dp-h720dp-port-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @LooperMode(LooperMode.Mode.PAUSED)
    fun aPartialReadOffersCheckAgainAndDoesNotBlockBrowsing() = runBlocking {
        source(pause = true)
        playing = false
        ok(recent.replace("\"authored\":false", "\"authored\":false,\"earlier_unavailable\":true"))
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.moment?.context != null }
            assertNull(story.card)
            story.show()
            assertTrue(story.moment?.context?.earlierUnavailable == true)
            ok("""{"phrases":["compass"]}""")
            story.browseThreads()
            until { !story.busy }
            assertEquals(listOf("compass"), story.phrases)
            story.back()
            RenderedScreen(480, 720, television = false) { StoryPanel(story, tv = false, parent = parent) }.use { screen ->
                assertTrue(screen.visible("Check again"))
                ok(recent)
                screen.tap("story:check")
                until { story.moment?.context != null }
                screen.settle()
                assertNull(screen.says("story:check"))
                assertEquals(4, server.requestCount)
                assertEquals(0L, intent)
            }
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test
    @Config(qualifiers = "w480dp-h720dp-port-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @LooperMode(LooperMode.Mode.PAUSED)
    fun phoneCardWithholdsTheQuoteUntilRequestedAndOnlyReplaysOnTap() = runBlocking {
        source(pause = true)
        playing = false
        ok(linked)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.card != null }
            RenderedScreen(480, 720, television = false) { StoryPauseCard(story, tv = false) }.use { screen ->
                assertTrue(screen.visible("Story · S1 E2 · 0:51"))
                val line = "“Dad hid the brass compass in the lighthouse wall.”"
                assertFalse(screen.visible(line))
                assertNull(screen.says("story:quick-follow"))
                assertTrue(screen.visible("Replay earlier line"))
                assertTrue(screen.visible("Read line"))
                assertEquals(2, server.requestCount)
                screen.tap("story:read-line")
                assertTrue(screen.visible(line))
                assertNull(screen.says("story:read-line"))
                assertTrue(screen.visible("Follow “brass compass”"))
                assertFalse(story.open)
                assertFalse(playing)
                assertNull(screen.says("story:quick-replay"))
                assertEquals(2, server.requestCount)
                ok("""{"reel":null,"reason":"no_match"}""")
                screen.tap("story:seed")
                until { !story.busy }
                assertTrue(story.open)
                assertNotNull(story.message)
                assertFalse(playing)
                request()
                request()
                assertTrue(request().body.readUtf8().contains("\"mode\":\"callback\""))
            }
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @LooperMode(LooperMode.Mode.PAUSED)
    fun tvShowsReasonsAndKeepsTheMenuDuringAReplayRequestWithoutTimedDialogue() = runBlocking {
        source(pause = true)
        playing = false
        ok(recent)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.moment?.context != null }
            assertNull(story.card)
            story.show()
            RenderedScreen(960, 540) { StoryPanel(story, tv = true, parent = parent) }.use { screen ->
                assertEquals("Back to video", screen.focused())
                assertEquals("Replay last 12 seconds", screen.says("story:recent"))
                assertTrue(screen.says("story:callback-reason").orEmpty().contains("No embedded subtitles"))
                val callback = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "story:callback" }
                assertNotNull(callback.config.getOrNull(SemanticsProperties.Disabled))
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertEquals("Replay last 12 seconds", screen.focused())
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertTrue(screen.focused().orEmpty().contains("No embedded subtitles"))
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals(2, server.requestCount)
                assertFalse(story.busy)
                screen.press(KeyEvent.KEYCODE_DPAD_UP)
                assertEquals("Replay last 12 seconds", screen.focused())
                ok("""{"reel":null,"reason":"no_coverage"}""")
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(story.busy)
                assertEquals("Replay last 12 seconds", screen.says("story:recent"))
                until { !story.busy }
                screen.settle()
                assertTrue(screen.visible(requireNotNull(story.message)))
                assertEquals("Replay last 12 seconds", screen.says("story:recent"))
                assertEquals(3, server.requestCount)
                request()
                request()
                assertTrue(request().body.readUtf8().contains("\"mode\":\"recent\""))
            }
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @LooperMode(LooperMode.Mode.PAUSED)
    fun tvEarlierEpisodesConfirmationDefaultsToKeepingTheCurrentScope() = runBlocking {
        source(pause = true)
        playing = false
        ok(show)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.card != null }
            story.shortcut(requireNotNull(story.card), StoryShortcut.Earlier)
            RenderedScreen(960, 540) { StoryPanel(story, tv = true, parent = parent) }.use { screen ->
                assertEquals("Back to video", screen.focused())
                assertTrue(screen.visible("Include earlier episodes?"))
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFalse(story.open)
                assertNull(story.card)
                assertFalse(story.includeEarlier)
                assertEquals(2, server.requestCount)
            }
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun absentServerRouteHidesTheFeatureWithoutInterruptingTheFilm() = runBlocking {
        server.enqueue(MockResponse().setResponseCode(404))
        val story = session()
        story.observe()
        assertFalse(story.available)
        story.show()
        assertTrue(playing)
        assertEquals(0L, intent)
        assertEquals(1, server.requestCount)
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @LooperMode(LooperMode.Mode.PAUSED)
    fun tvUnmatchedCallbackFocusesBackAndReturnsToTheOriginalAction() = runBlocking {
        source(manage = false)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            story.show()
            RenderedScreen(960, 540) { StoryPanel(story, tv = true, parent = parent) }.use { screen ->
                assertEquals("Show me why", screen.focused())
                ok("""{"reel":null,"reason":"no_match","suggestions":{"phrases":["red folder"]}}""")
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                until { !story.busy }
                screen.settle()
                assertEquals("Back to Story", screen.focused())
                assertTrue(screen.visible("red folder"))
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals("Show me why", screen.focused())
                assertNull(story.phrases)
                assertNull(story.message)
                assertEquals(2, server.requestCount)
            }
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun unmatchedCallbackWaitsForAnExplicitChoiceAndBackClearsTheOffer() = runBlocking {
        source(manage = false)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            request()
            story.show()
            suspend fun offer() {
                ok("""{"reel":null,"reason":"no_match","suggestions":{"phrases":["the letter","blue bird"]}}""")
                story.preview(StoryMode.Callback)
                until { !story.busy }
                assertEquals("/p/api/v1/story/preview", request().path)
                assertNull(story.reader)
                assertEquals(listOf("the letter", "blue bird"), story.phrases)
                assertTrue(story.message.orEmpty().contains("Choose a phrase"))
            }
            offer()
            assertEquals(2, server.requestCount)
            story.back()
            assertNull(story.phrases)
            assertNull(story.message)
            assertTrue(story.open)
            story.back()
            assertFalse(story.open)
            assertTrue(playing)

            story.show()
            offer()
            ok("""{"reel":{"id":"$id","bytes":73,"duration_ms":12000,"clips":2}}""")
            story.followPhrase("blue bird")
            until { !story.busy }
            val sent = request().body.readUtf8()
            assertTrue(sent.contains(""""mode":"thread""""))
            assertTrue(sent.contains(""""query":"blue bird""""))
            assertFalse(sent.contains("the letter"))
            assertEquals(id, story.reader?.reel?.id)
            assertNull(story.phrases)
            assertNull(story.message)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun browsingThreadsOnlyUsesTheSelectedPhraseAndDropsItOnDismissal() = runBlocking {
        source(manage = false)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            request()
            story.show()
            ok("""{"phrases":["the silver tray","Kiyoshi"]}""")
            story.browseThreads()
            until { !story.busy }
            assertEquals("/p/api/v1/story/threads", request().path)
            assertEquals(2, story.phrases?.size)
            story.followPhrase("unknown")
            assertFalse(story.busy)
            ok("""{"reel":null}""")
            story.followPhrase("Kiyoshi")
            until { !story.busy }
            val play = request()
            assertEquals("/p/api/v1/story/preview", play.path)
            val sent = play.body.readUtf8()
            assertTrue(sent.contains(""""query":"Kiyoshi""""))
            assertFalse(sent.contains("silver"))
            assertNull(story.phrases)
            story.back()
            assertFalse(story.open)
            assertEquals("", story.query)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun playbackOnlyViewerCanReplayButCannotManageStory() = runBlocking {
        source(manage = false)
        val story = session()
        val observation = launch { story.observe() }
        try {
            until { story.available }
            story.show()
            story.confirmErase()
            story.settings(false)
            story.listEdits()
            assertFalse(story.canManage)
            assertFalse(story.confirming)
            assertEquals(1, server.requestCount)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"reel":null}}"""))
            story.preview(StoryMode.Recap)
            until { !story.busy }
            assertEquals(2, server.requestCount)
            assertNotNull(story.message)
        } finally { story.stop(); observation.cancelAndJoin() }
    }

    @Test fun mediaSourceRejectsForeignUrisAndRevokesBufferedBytesImmediately() {
        val reader = connection.open(StoryReel(id, 6, 12_000, 1))
        val data = StoryDataSource(reader)
        assertTrue(runCatching { data.open(DataSpec(Uri.parse("https://example.org/path"))) }.isFailure)
        assertEquals(6L, data.open(DataSpec(StoryDataSource.URI)))
        server.enqueue(MockResponse().setResponseCode(206).setBody("abcdef")
            .setHeader("Content-Type", "video/mp4").setHeader("Content-Range", "bytes 0-5/6"))
        val buffer = ByteArray(2)
        assertEquals(2, data.read(buffer, 0, 2))
        assertEquals("ab", buffer.decodeToString())
        reader.close()
        assertTrue(runCatching { data.read(buffer, 0, 2) }.isFailure)
        assertEquals(1, server.requestCount)
        data.close()
    }
}
