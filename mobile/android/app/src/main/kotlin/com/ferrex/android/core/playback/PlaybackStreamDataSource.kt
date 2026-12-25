@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.net.Uri
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.TransferListener
import androidx.media3.datasource.okhttp.OkHttpDataSource
import okhttp3.Call
import okhttp3.Request
import java.util.concurrent.ConcurrentHashMap

/**
 * Media3's OkHttpDataSource for playback streams, without two per-read and per-seek costs.
 *
 * Close: OkHttpDataSource.close() only closes the response body, and okhttp 4.12's
 * FixedLengthSource.close() first drains an unfinished body for up to 100 ms. Stream ranges are
 * open-ended, so every Matroska internal seek, and every seek or stop made while the loader was
 * paused on a full buffer, paid that before its next request (a cancel that interrupts an active
 * read already made the drain fail). Cancelling the call first closes the socket and the drain
 * fails at once (discard and closeQuietly swallow the IOException; transferEnded still runs
 * once). A body read to its end has already released its exchange, so the cancel changes nothing
 * and the connection is still reused.
 *
 * Read: MatroskaExtractor parses EBML with reads of a few bytes, each going through okio and every
 * transfer listener. Reads shorter than [SEGMENT_BYTES] are served from one upstream read into a
 * buffer of that size. One OkHttp read returns at most one okio segment (8 KiB) of bytes that have
 * already arrived, so the first bytes never wait; a larger buffer would need repeated reads, that
 * is waiting, to fill.
 */
internal class PlaybackStreamDataSource(
    private val upstream: DataSource,
    private val cancelOpenCall: () -> Unit = {},
) : DataSource {
    private val ahead = ByteArray(SEGMENT_BYTES)
    private var aheadStart = 0
    private var aheadEnd = 0

    override fun addTransferListener(transferListener: TransferListener) = upstream.addTransferListener(transferListener)

    override fun open(dataSpec: DataSpec): Long {
        aheadStart = 0; aheadEnd = 0
        return upstream.open(dataSpec)
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (length == 0) return 0
        if (aheadStart == aheadEnd) {
            if (length >= SEGMENT_BYTES) return upstream.read(buffer, offset, length)
            val read = upstream.read(ahead, 0, ahead.size)
            if (read <= 0) return read // C.RESULT_END_OF_INPUT
            aheadStart = 0; aheadEnd = read
        }
        val copied = minOf(length, aheadEnd - aheadStart)
        System.arraycopy(ahead, aheadStart, buffer, offset, copied)
        aheadStart += copied
        return copied
    }

    override fun getUri(): Uri? = upstream.uri

    override fun getResponseHeaders(): Map<String, List<String>> = upstream.responseHeaders

    override fun close() {
        aheadStart = 0; aheadEnd = 0
        try { cancelOpenCall() } finally { upstream.close() }
    }

    /** One OkHttpDataSource per Media3 data source, so close() cancels exactly the call it opened. */
    class Factory(private val client: Call.Factory) : DataSource.Factory {
        private val open: MutableSet<Call> = ConcurrentHashMap.newKeySet()
        private var userAgent: String? = null
        private var listener: TransferListener? = null
        private var requestProperties = emptyMap<String, String>()
        fun setUserAgent(value: String) = apply { userAgent = value }
        fun setTransferListener(value: TransferListener) = apply { listener = value }
        fun setDefaultRequestProperties(value: Map<String, String>) = apply { requestProperties = value }

        /**
         * Ends what is being read. Media3 only interrupts its loader, which goes unnoticed while no byte comes. OkHttp's
         * dispatcher no longer knows a call that has been answered.
         */
        fun cancelReads() = open.forEach(Call::cancel)

        override fun createDataSource(): DataSource {
            val calls = OpenedCall(client, open)
            val http = OkHttpDataSource.Factory(calls).setUserAgent(userAgent).setTransferListener(listener)
                .setDefaultRequestProperties(requestProperties).createDataSource()
            return PlaybackStreamDataSource(http, calls::cancel)
        }
    }

    /** Media3 opens, reads and closes one data source on its loader thread. */
    private class OpenedCall(private val client: Call.Factory, private val open: MutableSet<Call>) : Call.Factory {
        private var call: Call? = null
        override fun newCall(request: Request): Call = client.newCall(request).also { call = it; open += it }
        fun cancel() { call?.let { open -= it; it.cancel() }; call = null }
    }

    private companion object {
        const val SEGMENT_BYTES = 8 * 1024
    }
}
