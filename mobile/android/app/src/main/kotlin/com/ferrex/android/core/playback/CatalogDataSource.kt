package com.ferrex.android.core.playback

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSpec
import com.ferrex.android.core.browse.CatalogFailure
import com.ferrex.android.core.browse.CatalogNetwork
import com.ferrex.connectivity.CatalogPlanHandle
import java.io.IOException

/** Progressive playback only. A decoder cannot select a different host, playlist
 * or companion URL. Its URI contains neither a bearer nor a private item ID. */
@UnstableApi
internal class CatalogDataSource(
    private val network: CatalogNetwork,
    private val plan: CatalogPlanHandle,
    private val part: String,
    private val total: Long,
    private val type: String,
    private val admitted: () -> Boolean,
) : BaseDataSource(true) {
    private var active = false
    private var offset = 0L
    private var end = 0L
    private var buffer = ByteArray(0)
    private var cursor = 0
    override fun getUri(): Uri? = if (active) URI else null
    override fun open(dataSpec: DataSpec): Long {
        if (active || dataSpec.uri != URI || !admitted() || !network.current() || dataSpec.position !in 0..total) {
            throw CatalogFailure(403)
        }
        transferInitializing(dataSpec)
        offset = dataSpec.position
        val length = if (dataSpec.length == C.LENGTH_UNSET.toLong()) total - offset
            else minOf(total - offset, dataSpec.length)
        if (length < 0) throw CatalogFailure()
        end = offset + length
        active = true
        transferStarted(dataSpec)
        return length
    }

    override fun read(target: ByteArray, start: Int, length: Int): Int {
        if (!active || !admitted() || !network.current()) throw CatalogFailure(403)
        if (length == 0) return 0
        if (offset >= end) return C.RESULT_END_OF_INPUT
        if (cursor >= buffer.size) {
            val last = offset + minOf(end - offset, 512L * 1024) - 1
            val result = try { network.range(plan, part, offset, last) }
                catch (e: IOException) { throw e }
                catch (_: Exception) { throw CatalogFailure() }
            if (!admitted() || result.length != total || result.type != type) throw CatalogFailure()
            buffer = result.bytes
            cursor = 0
        }
        val n = minOf(length, buffer.size - cursor)
        buffer.copyInto(target, start, cursor, cursor + n)
        offset += n
        cursor += n
        bytesTransferred(n)
        return n
    }

    override fun close() {
        if (!active) return
        active = false
        buffer = ByteArray(0)
        cursor = 0
        transferEnded()
    }

    companion object {
        val URI: Uri = Uri.parse("ferrex-catalog://current/resource")
    }
}
