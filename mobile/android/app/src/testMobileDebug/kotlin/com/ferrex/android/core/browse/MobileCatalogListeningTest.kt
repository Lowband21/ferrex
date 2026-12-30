package com.ferrex.android.core.browse

import android.app.Application
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSpec
import com.ferrex.android.core.playback.CatalogDataSource
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okio.Buffer
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSystemClock

/** Native catalog, normal transport, Media3 input and the service's detached
 * queue. The test supplies the rendering clock and transition explicitly. */
@UnstableApi
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class MobileCatalogListeningTest {
    private class Recordings : Dispatcher() {
        private val library = INDEX039_LIBRARY
        private val entries = listOf(indexMovie(4), indexMovie(14))
        private val scope = """{"account_id":"$INDEX_ACCOUNT","server_id":"$INDEX_SERVER","policy_revision":1,"corpus_revision":1}"""
        private val version = "x-ferrex-catalog-version"
        private val path = "/api/v1/catalog/"
        val reads = CopyOnWriteArrayList<Int>()
        val slots = CopyOnWriteArrayList<Int>()
        val completed = CopyOnWriteArrayList<Int>()
        val errors = CopyOnWriteArrayList<String>()
        private val revisions = intArrayOf(0, 0)
        private val samples = ByteBuffer.allocate(44 + 4 * 48_000 * 4).order(ByteOrder.LITTLE_ENDIAN).apply {
            put("RIFF".toByteArray()).putInt(capacity() - 8).put("WAVEfmt ".toByteArray())
            putInt(16).putShort(1).putShort(2).putInt(48_000).putInt(192_000).putShort(4).putShort(16)
            put("data".toByteArray()).putInt(capacity() - 44)
        }.array()

        private fun id(index: Int, offset: Int) = indexMovie(10 * index + offset)
        private fun lease(index: Int) = id(index, 9)
        private fun row(index: Int): String {
            val title = if (index == 0) "First" else "Second"
            return """{"target":{"library":"$library","item":"${entries[index]}"},"kind":"music.recording","title":"$title","revision":1,"available":true}"""
        }
        private fun json(value: String) = MockResponse().setHeader(version, "1")
            .setHeader("Content-Type", "application/json")
            .setBody("""{"status":"success","data":{"version":"1","scope":$scope,"value":$value}}""")

        override fun dispatch(request: RecordedRequest): MockResponse = try {
            answer(request)
        } catch (error: Exception) {
            errors.add("${request.path}: ${error.message}")
            MockResponse().setResponseCode(400)
        }

        private fun answer(request: RecordedRequest): MockResponse {
            check(request.getHeader(version) == "1")
            check(request.getHeader("Authorization") == "Bearer fixture")
            fun body() = JSONObject(request.body.readUtf8())
            fun index(target: JSONObject): Int {
                check(target.getString("library") == library)
                return entries.indexOf(target.getString("item")).also { check(it >= 0) }
            }
            return when (val route = request.path) {
                path + "libraries" -> {
                    val access = JSONObject(scope).apply {
                        put("permitted_library_ids", org.json.JSONArray().put(library))
                        put("verified_at", "2026-01-01T00:00:00Z")
                        put("expires_at", "2026-01-02T00:00:00Z")
                    }
                    json("""{"access":$access,"controls":{"create":false,"scan":false,"owned":[],"presets":[],"resume_queue":true},
                        "libraries":[{"id":"$library","family":"music","name":"Test","enabled":true,"private":false}]}""")
                }
                path + "page" -> json("""{"library":"$library","revision":1,"entries":[${row(0)},${row(1)}]}""")
                path + "detail" -> {
                    val i = index(body())
                    json("""{"summary":${row(i)},"renditions":[{"edition":"${id(i, 5)}","rendition":"${id(i, 6)}",
                        "content":"audio","available":true,"whole_file":true}],"media":{"music":{"artists":["Fixture"],
                        "sample_rate":48000,"channels":2,"bits_per_sample":16,"codec":"pcm_s16le","duration_ms":4000}},
                        "orderings":[],"artwork":[],"credits":[],"more_credits":false}""")
                }
                path + "open" -> {
                    val input = body()
                    val i = index(input.getJSONObject("target"))
                    check(input.getString("presentation") == "audio")
                    json("""{"manifest":{"target":{"library":"$library","item":"${entries[i]}"},"kind":"music.recording",
                        "edition":"${id(i, 5)}","rendition":"${id(i, 6)}","content":"audio","revision":1,
                        "parts":[{"id":"${id(i, 7)}","asset":"${id(i, 8)}","asset_revision":1,"extent":{"kind":"whole"},"duration_ms":4000}]},
                        "presentation":"audio","delivery":"catalog_resource","lease":{"id":"${lease(i)}","expires_at":"2099-01-01T00:00:00Z"}}""")
                }
                path + "play-queue?listening=1" -> {
                    val order = body().getJSONObject("action").getJSONObject("remember")
                    val i = order.getInt("at")
                    check(order.getString("lease") == lease(i))
                    slots.add(i)
                    json("""{"stored":{"id":"${order.getString("id")}","sequence":${order.getLong("sequence")}}}""")
                }
                path + "position" -> {
                    val input = body()
                    val command = input.getJSONObject("command")
                    val evidence = input.getJSONObject("evidence")
                    val i = entries.indices.single { lease(it) == evidence.getString("lease") }
                    check(command.getInt("expected_revision") == revisions[i])
                    if (evidence.optBoolean("finished")) completed.add(i)
                    revisions[i]++
                    json("""{"operation_id":"${command.getString("operation_id")}","revision":${revisions[i]}}""")
                }
                else -> {
                    val i = entries.indices.single { route == "$path$library/${entries[it]}/${id(it, 5)}/${id(it, 6)}/${id(it, 7)}/1/1" }
                    check(request.getHeader("x-ferrex-catalog-lease") == lease(i))
                    val (at, end) = requireNotNull(request.getHeader("Range")).removePrefix("bytes=").split("-").map { it.toInt() }
                    check(at in 0..end && end < samples.size)
                    reads.add(i)
                    MockResponse().setResponseCode(206).setHeader(version, "1")
                        .setHeader("Content-Type", "audio/wav").setHeader("Content-Range", "bytes $at-$end/${samples.size}")
                        .setBody(Buffer().write(samples, at, end - at + 1))
                }
            }
        }
    }

    private fun probe(stream: CatalogStream) {
        val source = CatalogDataSource(stream)
        try {
            val length = source.open(DataSpec(CatalogDataSource.URI))
            assertEquals(44L + 4L * 48_000 * 4, length)
            val first = ByteArray(44)
            assertEquals(44, source.read(first, 0, first.size))
            assertEquals("WAVE", first.decodeToString(8, 12))
        } finally {
            source.close()
        }
    }

    @Test fun preparedMusicReadsWithoutAdvancingTheDetachedOrderOrWritingHistory() = runBlocking {
        val recordings = Recordings()
        val online = AtomicBoolean(true)
        val server = MockWebServer()
        server.dispatcher = recordings
        server.start()
        val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("fixture") { online.get() } }
        val network = CatalogNetwork(indexBinding(server.url("/").toString()), transport)
        val browser = CatalogBrowser(network, {}, { _, _, _, _ -> false }, {})
        var detached: CatalogBrowser? = null
        suspend fun station(stream: CatalogStream) = withTimeout(5_000) {
            while (stream.deviceStation() == null) {
                check(recordings.errors.isEmpty()) { recordings.errors.toString() }
                delay(10)
            }
            requireNotNull(stream.deviceStation())
        }
        try {
            browser.start()
            browser.select(browser.state.value.browseLibraries.single())
            browser.act(browser.state.value.visit, CatalogCommand.Browse("songs", ""))
            val shelf = browser.state.value
            val first = requireNotNull(shelf.page).titles.first()
            browser.show(shelf.visit, first, play = true)
            val current = requireNotNull(browser.state.value.playback)
            val output = requireNotNull(browser.detachMusic(current))
            detached = output
            browser.close()
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { probe(current) }
            ShadowSystemClock.advanceBy(Duration.ofMillis(1100))
            current.observe(0)
            current.observe(500)
            val before = station(current)

            val prepared = requireNotNull(output.prepareRecording())
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { probe(prepared.stream) }
            assertEquals(setOf(0, 1), recordings.reads.toSet())
            assertTrue(recordings.completed.isEmpty())
            assertNull(prepared.stream.deviceStation())
            assertEquals(listOf(0), recordings.slots.toList())
            assertEquals(0, requireNotNull(output.state.value.order).index.toInt())
            assertEquals("First", output.state.value.detail?.summary?.title)
            assertSame(current, output.state.value.playback)

            assertTrue(output.commitRecording(prepared))
            assertFalse(output.commitRecording(prepared))
            current.finished()
            assertTrue(current.save(true))
            current.stop()
            val next = prepared.stream
            assertSame(next, output.state.value.playback)
            assertEquals("Second", output.state.value.detail?.summary?.title)
            assertEquals(1, requireNotNull(output.state.value.order).index.toInt())
            next.observe(300)
            assertNotEquals(before, station(next))
            assertEquals(listOf(0, 1), recordings.slots.toList())
            assertTrue(next.save(true))
            assertEquals(listOf(0), recordings.completed.toList())
            assertTrue(recordings.errors.toString(), recordings.errors.isEmpty())
            online.set(false)
            assertNull(next.deviceStation())
            assertFalse(next.current())
            val priorReads = recordings.reads.size
            assertThrows(CatalogFailure::class.java) { probe(next) }
            assertEquals(priorReads, recordings.reads.size)
        } finally {
            detached?.close()
            browser.close()
            server.shutdown()
        }
    }
}
