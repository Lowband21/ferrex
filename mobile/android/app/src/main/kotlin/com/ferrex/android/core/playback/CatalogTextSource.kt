@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.source.SingleSampleMediaSource
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import com.ferrex.android.core.browse.CatalogFailure
import com.ferrex.android.core.browse.CatalogInput
import com.ferrex.android.core.browse.CatalogText

/** A fixed input per track. No decoder URI, query or custom header can change
 * the bytes admitted for the currently playing part. */
private class TextSource(private val stream: CatalogInput, private val track: CatalogText) : BaseDataSource(true) {
    private var buffer: ByteArray? = null
    private var cursor = 0
    private var end = 0

    override fun getUri(): Uri? = if (buffer == null) null else LOCAL

    override fun open(spec: DataSpec): Long {
        if (buffer != null || spec.uri != LOCAL || !stream.current() ||
            spec.httpMethod != DataSpec.HTTP_METHOD_GET) throw CatalogFailure(403)
        transferInitializing(spec)
        val bytes = try { stream.textFile(track) }
            catch (_: Exception) { throw CatalogFailure() }
        if (!stream.current() || bytes.isEmpty() || spec.position !in 0..bytes.size.toLong()) throw CatalogFailure()
        cursor = spec.position.toInt()
        end = if (spec.length == C.LENGTH_UNSET.toLong()) bytes.size else
            cursor + minOf(bytes.size.toLong() - cursor, spec.length).toInt()
        if (end < cursor) throw CatalogFailure()
        buffer = bytes
        transferStarted(spec)
        bytesTransferred(bytes.size)
        return (end - cursor).toLong()
    }

    override fun read(target: ByteArray, offset: Int, length: Int): Int {
        val bytes = buffer ?: throw CatalogFailure()
        if (!stream.current()) throw CatalogFailure(403)
        if (length == 0) return 0
        if (cursor >= end) return C.RESULT_END_OF_INPUT
        val count = minOf(length, end - cursor)
        bytes.copyInto(target, offset, cursor, cursor + count)
        cursor += count
        return count
    }

    override fun close() {
        if (buffer == null) return
        buffer = null
        transferEnded()
    }
}

private val LOCAL = Uri.parse("ferrex-catalog://current/subtitles")

/** Merge before clipping so the subtitles share the original movie's clock. */
internal fun withCatalogText(stream: CatalogInput, main: MediaSource): MediaSource {
    if (!stream.playback.video || stream.textTracks.isEmpty()) return main
    val added = stream.textTracks.mapIndexed { index, track ->
        val mime = when (track.format) {
            "ass", "ssa" -> MimeTypes.TEXT_SSA
            "srt" -> MimeTypes.APPLICATION_SUBRIP
            else -> MimeTypes.TEXT_VTT
        }
        val config = MediaItem.SubtitleConfiguration.Builder(LOCAL).setId("catalog-file-$index")
            .setMimeType(mime).setLanguage(track.language).setLabel(track.title)
            .setSelectionFlags((if (track.preferred) C.SELECTION_FLAG_DEFAULT else 0) or
                (if (track.forced) C.SELECTION_FLAG_FORCED else 0))
            .setRoleFlags((if (track.sdh) C.ROLE_FLAG_DESCRIBES_MUSIC_AND_SOUND else 0) or
                (if (track.commentary) C.ROLE_FLAG_COMMENTARY else 0)).build()
        SingleSampleMediaSource.Factory(DataSource.Factory { TextSource(stream, track) })
            .setLoadErrorHandlingPolicy(DefaultLoadErrorHandlingPolicy(1)).createMediaSource(config, C.TIME_UNSET)
    }
    return MergingMediaSource(main, *added.toTypedArray())
}
