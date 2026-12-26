@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSpec
import java.io.IOException

/** One in-memory window. The player sees a fixed URI without a source
 * path, credential, account or reel id and cannot follow another URI. */
internal class StoryDataSource(private val reader: StoryReader) : BaseDataSource(true) {
    private var open = false
    private var position = 0L
    private var end = 0L
    private var window = ByteArray(0)
    private var cursor = 0

    override fun getUri(): Uri? = if (open) URI else null

    override fun open(dataSpec: DataSpec): Long {
        val total = reader.reel.bytes
        if (open || dataSpec.uri != URI || dataSpec.httpMethod != DataSpec.HTTP_METHOD_GET ||
            !reader.current() || dataSpec.position !in 0..total
        ) throw IOException("Story replay unavailable")
        transferInitializing(dataSpec)
        position = dataSpec.position
        val available = total - position
        val size = if (dataSpec.length == C.LENGTH_UNSET.toLong()) available else minOf(dataSpec.length, available)
        if (size < 0) throw IOException("Invalid replay length")
        end = position + size
        open = true
        transferStarted(dataSpec)
        return size
    }

    override fun read(target: ByteArray, offset: Int, length: Int): Int {
        if (!open || !reader.current()) throw IOException("Story replay unavailable")
        if (length == 0) return 0
        if (position == end) return C.RESULT_END_OF_INPUT
        if (cursor == window.size) {
            val count = minOf(end - position, STORY_READ_SIZE)
            window = try { reader.range(position, position + count - 1) }
                catch (_: Exception) { throw IOException("Story replay unavailable") }
            cursor = 0
        }
        val count = minOf(length, window.size - cursor)
        window.copyInto(target, offset, cursor, cursor + count)
        cursor += count
        position += count
        bytesTransferred(count)
        return count
    }

    override fun close() {
        if (!open) return
        open = false
        window = ByteArray(0)
        cursor = 0
        transferEnded()
    }

    companion object {
        val URI: Uri = Uri.parse("ferrex-story://current/replay")
    }
}
