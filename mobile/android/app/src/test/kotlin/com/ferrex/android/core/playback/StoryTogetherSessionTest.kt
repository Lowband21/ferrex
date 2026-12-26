@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import java.lang.reflect.Proxy
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class StoryTogetherSessionTest {
    private val file = "10000000-0000-4000-8000-000000000001"
    private val roomId = "20000000-0000-4000-8000-000000000002"
    private val boot = "30000000-0000-4000-8000-000000000003"
    private val id = "40000000-0000-4000-8000-000000000004"
    private val server = MockWebServer()
    private lateinit var api: StoryConnection
    private var serverUs = 49_000_000L
    private val mapping = StoryClock(boot) { serverUs }
    private var room: StoryRoom? = StoryRoom(roomId, 5, file, boot, 30_000, setOf(file, roomId), mapping)
    private var current = true
    private var samples = 0
    private var now = 0L
    private val film = Decoder(30_000)
    private val reel = """{"id":"$id","bytes":600,"duration_ms":12000,"clips":2}"""

    private class Decoder(var position: Long) {
        var playing = false
        var prepared = true
        var plays = 0
        var pauses = 0
        val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, _ ->
            when (method.name) {
                "getPlaybackState" -> if (prepared) Player.STATE_READY else Player.STATE_BUFFERING
                "getPlayerError" -> null
                "isPlayingAd" -> false
                "getDuration" -> 80_000L
                "getCurrentPosition" -> position
                "isPlaying", "getPlayWhenReady" -> playing
                "getPlaybackParameters" -> PlaybackParameters.DEFAULT
                "pause" -> { playing = false; pauses++ }
                "play" -> { playing = true; plays++ }
                else -> error("Unexpected decoder command ${method.name}")
            }
        } as Player
    }

    @Before fun setup() {
        server.start()
        val client = OkHttpClient()
        api = StoryConnection(server.url("/p").toString(), file, { current }) { client }
        source()
    }

    @After fun close() = server.shutdown()
    private fun ok(data: String) = server.enqueue(MockResponse().setBody("""{"status":"success","data":$data}"""))
    private fun source() = ok("""{"file_id":"$file","enabled":true,"revision":"cut","can_manage":true}""")
    private fun request() = requireNotNull(server.takeRequest(1, TimeUnit.SECONDS))
    private suspend fun until(done: () -> Boolean) = withTimeout(6_000) {
        while (!done()) delay(10)
    }
    private fun noTransport() {
        assertEquals(0, film.pauses)
        assertEquals(0, film.plays)
    }
    private suspend fun CoroutineScope.visit(test: suspend (StorySession) -> Unit) {
        val story = StorySession(api, film.player, this, { true }, { true }, { 0L }, { samples++; now },
            shared = { true }, party = { room })
        val observing = launch { story.observe() }
        try {
            until { samples >= 2 }
            assertEquals("/p/api/v1/story/source/$file", request().path)
            test(story)
        } finally {
            story.stop()
            observing.cancelAndJoin()
            noTransport()
        }
    }

    @Test fun runningFollowerReportsLocalIntervalsWithoutOpeningPrivateControls() = runBlocking {
        room = null
        film.playing = true
        visit { story ->
            assertFalse(story.available)
            story.show()
            assertFalse(story.open)
            val count = samples
            now = 400
            film.position += 400
            until { samples > count }
            source()
            now = 15_000
            film.position = 69_000
            until { server.requestCount == 2 }
            val report = request()
            assertEquals("/p/api/v1/story/coverage", report.path)
            assertEquals("""{"file_id":"$file","revision":"cut","spans":[{"start_ms":30000,"end_ms":30400}]}""",
                report.body.readUtf8())
        }
    }

    @Test fun backWithdrawsTheVoteAndNeverResumesTheRoom() = runBlocking {
        visit { story ->
            assertTrue(story.available)
            story.show()
            assertTrue(story.sharing)
            assertFalse(story.canManage)
            story.confirmErase()
            story.listEdits()
            story.browseThreads()
            assertNull(story.phrases)
            story.changeQuery("private")
            story.preview(StoryMode.Thread)
            assertTrue(story.query.isEmpty())
            assertFalse(story.busy)
            assertEquals(1, server.requestCount)
            ok("""{"id":"$id","clock_id":"$boot","phase":"waiting"}""")
            story.preview(StoryMode.Callback)
            until { story.together?.phase == "waiting" && server.requestCount == 2 }
            val join = request()
            assertEquals("/p/api/v1/story/together", join.path)
            assertEquals("""{"room":"$roomId","revision":5,"file_id":"$file","source_revision":"cut","position_ms":30000,"selection":"callback","action":"join"}""",
                join.body.readUtf8())
            ok("""{"id":"$id","clock_id":"$boot","phase":"ended"}""")
            story.back()
            assertFalse(story.open)
            assertEquals("""{"action":"leave","id":"$id"}""", request().body.readUtf8())
        }
    }

    @Test fun decoderReadinessGatesPlaybackAndRosterChangesRetireIt() = runBlocking {
        visit { story ->
            story.show()
            ok("""{"id":"$id","clock_id":"$boot","phase":"loading","reel":$reel}""")
            story.preview(StoryMode.Recap)
            until { !story.busy }
            assertTrue(request().body.readUtf8().contains(""""selection":"recap""""))
            val lease = requireNotNull(story.reader)
            val decoder = Decoder(0).apply { prepared = false }
            story.attachDecoder(lease, decoder.player)
            assertFalse(story.mediaControl(PlaybackControl.SetPlaying(true)))
            assertFalse(story.seekScene(true))
            ok("""{"id":"$id","clock_id":"$boot","phase":"loading","reel":$reel}""")
            val job = launch { story.synchronize(lease, decoder.player) }
            until { server.requestCount == 3 }
            assertEquals("""{"action":"poll","id":"$id"}""", request().body.readUtf8())
            assertFalse(decoder.playing)
            decoder.prepared = true
            for (count in 4..5) {
                ok("""{"id":"$id","clock_id":"$boot","phase":"loading","reel":$reel}""")
                until { server.requestCount == count }
                assertEquals("""{"action":"ready","id":"$id"}""", request().body.readUtf8())
                assertFalse(decoder.playing)
            }
            decoder.prepared = false
            ok("""{"id":"$id","clock_id":"$boot","phase":"loading","reel":$reel}""")
            until { server.requestCount == 6 }
            assertEquals("""{"action":"poll","id":"$id"}""", request().body.readUtf8())
            assertFalse(decoder.playing)
            decoder.prepared = true
            ok("""{"id":"$id","clock_id":"$boot","phase":"playing","reel":$reel,"start_us":50000000}""")
            until { story.together?.phase == "playing" }
            assertEquals("""{"action":"ready","id":"$id"}""", request().body.readUtf8())
            assertFalse(decoder.playing)
            serverUs = 50_000_000
            until { decoder.playing }
            ok("""{"id":"$id","clock_id":"$boot","phase":"ended"}""")
            room = requireNotNull(room).copy(members = setOf(file, boot))
            until { !story.open }
            job.join()
            assertFalse(decoder.playing)
            assertEquals(1, decoder.plays)
            assertFalse(lease.current())
            assertEquals("""{"action":"leave","id":"$id"}""", request().body.readUtf8())
        }
    }

    @Test fun aWithdrawnVoteCannotAuthorizeAnUnexpectedStart() = runBlocking {
        visit { story ->
            story.show()
            val loading = """{"id":"$id","clock_id":"$boot","phase":"loading","reel":$reel}"""
            ok(loading)
            story.preview(StoryMode.Recap)
            until { !story.busy }
            request()
            val lease = requireNotNull(story.reader)
            val decoder = Decoder(0)
            ok(loading)
            val job = launch { story.synchronize(lease, decoder.player) }
            until { server.requestCount == 3 }
            assertEquals("""{"action":"ready","id":"$id"}""", request().body.readUtf8())
            decoder.prepared = false
            ok("""{"id":"$id","clock_id":"$boot","phase":"playing","reel":$reel,"start_us":49000000}""")
            ok("""{"id":"$id","clock_id":"$boot","phase":"ended"}""")
            until { !lease.current() }
            job.join()
            assertEquals("""{"action":"poll","id":"$id"}""", request().body.readUtf8())
            assertEquals("""{"action":"leave","id":"$id"}""", request().body.readUtf8())
            assertEquals(0, decoder.plays)
        }
    }

    @Test fun losingTheLoginRetiresTheLeaseWithoutDispatchingUnderAnotherLogin() = runBlocking {
        visit { story ->
            story.show()
            ok("""{"id":"$id","clock_id":"$boot","phase":"loading","reel":$reel}""")
            story.preview(StoryMode.Recap)
            until { !story.busy }
            val lease = requireNotNull(story.reader)
            current = false
            until { !story.open }
            assertFalse(lease.current())
            assertEquals(2, server.requestCount)
        }
    }
}
