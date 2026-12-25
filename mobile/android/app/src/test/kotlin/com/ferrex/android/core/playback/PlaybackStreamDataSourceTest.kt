@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.net.Uri
import androidx.media3.common.C
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.HttpDataSource
import androidx.media3.datasource.TransferListener
import java.io.ByteArrayOutputStream
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import okhttp3.Call
import okhttp3.EventListener
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.SocketPolicy
import okio.Buffer
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PlaybackStreamDataSourceTest {
    private val server = MockWebServer()
    private var cancelled = 0
    private val client = OkHttpClient.Builder().eventListener(object : EventListener() {
        override fun canceled(call: Call) { cancelled++ }
    }).build()
    private val transfers = mutableListOf<String>()
    private val listener = object : TransferListener {
        override fun onTransferInitializing(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) = Unit
        override fun onTransferStart(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) { transfers += "start" }
        override fun onBytesTransferred(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean, bytesTransferred: Int) = Unit
        override fun onTransferEnd(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) { transfers += "end" }
    }

    @Before fun start() = server.start()
    @After fun stop() = server.shutdown()

    private fun stream() = PlaybackStreamDataSource.Factory(client).setUserAgent("test").setTransferListener(listener).createDataSource()
    private fun spec(path: String) = DataSpec(Uri.parse(server.url(path).toString()))

    @Test fun `closing an unfinished range cancels its call instead of draining it`() {
        // Throttled so okhttp's 100 ms discard could never finish the body.
        server.enqueue(MockResponse().setBody(Buffer().write(ByteArray(4 shl 20))).throttleBody(64 * 1024, 1, TimeUnit.SECONDS))
        server.enqueue(MockResponse().setBody("next"))
        val source = stream()
        source.open(spec("/stream"))
        assertTrue(source.read(ByteArray(16), 0, 16) > 0)
        source.close()
        assertEquals(1, cancelled)
        assertEquals(listOf("start", "end"), transfers)

        source.open(spec("/stream"))
        assertEquals("next", String(source.readAll()))
        source.close()
        assertEquals(listOf("start", "end", "start", "end"), transfers)
    }

    @Test fun `a read on a silent connection ends when it is told to`() {
        server.enqueue(MockResponse().setBody("first").setHeader("Content-Length", 1_000_000).setSocketPolicy(SocketPolicy.KEEP_OPEN))
        val factory = PlaybackStreamDataSource.Factory(client).setUserAgent("test")
        val source = factory.createDataSource()
        source.open(spec("/film"))
        assertEquals(5, source.read(ByteArray(16), 0, 16))
        val started = System.nanoTime()
        val ended = CompletableFuture.supplyAsync { runCatching { source.read(ByteArray(16), 0, 16) } }
        Thread.sleep(200)
        assertFalse(ended.isDone)
        factory.cancelReads()
        assertTrue(ended.get(5, TimeUnit.SECONDS).isFailure)
        assertTrue("OkHttp by itself waits ten seconds", System.nanoTime() - started < 5_000_000_000)
        source.close()
        assertEquals(1, cancelled)
    }

    @Test fun `a film comes at the pace that is asked for and at once when none is`() {
        server.enqueue(MockResponse().setBody(Buffer().write(ByteArray(2 shl 20))))
        var pace: Long? = 4L shl 20
        val source = PlaybackStreamDataSource.Factory(client).setUserAgent("test").setPace { pace }.createDataSource()
        source.open(spec("/film"))
        fun read(bytes: Int): Long {
            val started = System.nanoTime()
            val part = ByteArray(16 * 1024)
            var left = bytes
            while (left > 0) left -= source.read(part, 0, minOf(part.size, left)).also { assertTrue(it > 0) }
            return (System.nanoTime() - started) / 1_000_000
        }
        val paced = read(1 shl 20)
        assertTrue("A megabyte took $paced ms", paced >= 200)
        pace = null
        val free = read(1 shl 20)
        assertTrue("The next one took $free ms", free < paced)
        source.close()
    }

    @Test fun `a range read to its end leaves its connection for the next request`() {
        server.enqueue(MockResponse().setBody("first"))
        server.enqueue(MockResponse().setBody("second"))
        val source = stream()
        source.open(spec("/a")); assertEquals("first", String(source.readAll())); source.close()
        source.open(spec("/b")); assertEquals("second", String(source.readAll())); source.close()
        assertEquals(0, server.takeRequest().sequenceNumber)
        assertEquals(1, server.takeRequest().sequenceNumber)
    }

    @Test fun `an error status still reaches the load error policy as a response code`() {
        server.enqueue(MockResponse().setResponseCode(404))
        val source = stream()
        val error = assertThrows(HttpDataSource.InvalidResponseCodeException::class.java) { source.open(spec("/gone")) }
        assertEquals(404, error.responseCode)
        source.close()
    }

    @Test fun `short reads share one upstream read and keep stream order`() {
        val data = ByteArray(20_000) { it.toByte() }
        val upstream = SegmentedSource(data)
        val source = PlaybackStreamDataSource(upstream)
        source.open(DataSpec(Uri.EMPTY))
        assertArrayEquals(data, source.readAll(step = 3))
        assertEquals(4, upstream.reads.size) // three segments, then end of input
    }

    @Test fun `a long read drains buffered bytes first, then reads upstream directly`() {
        val data = ByteArray(40_000) { it.toByte() }
        val upstream = SegmentedSource(data)
        val source = PlaybackStreamDataSource(upstream)
        val out = ByteArray(32_768)
        source.open(DataSpec(Uri.EMPTY))
        assertEquals(3, source.read(out, 0, 3))
        assertEquals(SEGMENT - 3, source.read(out, 3, out.size - 3))
        assertEquals(1, upstream.reads.size)
        assertEquals(SEGMENT, source.read(out, SEGMENT, out.size - SEGMENT))
        assertEquals(out.size - SEGMENT, upstream.reads.last())
        assertArrayEquals(data.copyOf(2 * SEGMENT), out.copyOf(2 * SEGMENT))

        // Bytes buffered from the previous open never leak into the next one.
        assertEquals(1, source.read(out, 0, 1))
        source.close()
        source.open(DataSpec.Builder().setUri(Uri.EMPTY).setPosition(100).build())
        assertEquals(1, source.read(out, 0, 1))
        assertEquals(100.toByte(), out[0])
    }

    private fun DataSource.readAll(step: Int = 4096): ByteArray {
        val out = ByteArrayOutputStream()
        val chunk = ByteArray(step)
        while (true) {
            val read = read(chunk, 0, step)
            if (read == C.RESULT_END_OF_INPUT) return out.toByteArray()
            out.write(chunk, 0, read)
        }
    }

    /** Returns at most one okio segment per read, as OkHttpDataSource does. */
    private class SegmentedSource(private val data: ByteArray) : DataSource {
        val reads = mutableListOf<Int>()
        private var position = 0
        override fun addTransferListener(transferListener: TransferListener) = Unit
        override fun open(dataSpec: DataSpec): Long {
            position = dataSpec.position.toInt()
            return (data.size - position).toLong()
        }
        override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
            reads += length
            if (position == data.size) return C.RESULT_END_OF_INPUT
            val count = minOf(length, SEGMENT, data.size - position)
            data.copyInto(buffer, offset, position, position + count)
            position += count
            return count
        }
        override fun getUri(): Uri? = null
        override fun close() = Unit
    }

    private companion object { const val SEGMENT = 8192 }
}
