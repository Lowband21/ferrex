package com.ferrex.android.core.playback

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.exoplayer.hls.HlsMediaSource
import androidx.media3.exoplayer.source.MediaSource
import com.ferrex.android.core.browse.CatalogFailure
import com.ferrex.android.core.browse.CatalogStream

internal data class RenderedVideo(val height: Int, val audio: Int, val subtitles: Int) {
    val label: String get() = if (height == 0) "Adaptive" else "Up to ${height}p"
}

/** The HLS extractor sees only a local namespace. Neither a playlist nor a
 * decoder can select another server, header, account, stream, or file. */
@UnstableApi
internal class CatalogHls(
    private val stream: CatalogStream,
    private val choice: RenderedVideo,
) : BaseDataSource(true) {
    private var uri: Uri? = null
    private var cursor = 0
    private var end = 0
    private var buffer = ByteArray(0)

    override fun getUri(): Uri? = uri

    override fun open(dataSpec: DataSpec): Long {
        if (uri != null || !stream.current() || dataSpec.httpMethod != DataSpec.HTTP_METHOD_GET) throw CatalogFailure(403)
        val name = hlsName(dataSpec.uri.toString()) ?: throw CatalogFailure()
        transferInitializing(dataSpec)
        uri = dataSpec.uri
        transferStarted(dataSpec)
        try {
            val suffix = "${choice.height}/${choice.audio}/${choice.subtitles}/$name"
            val asset = stream.network.videoAsset(stream.plan, stream.playback.part, suffix)
            if (!stream.current()) throw CatalogFailure(403)
            if (dataSpec.position !in 0..asset.length) throw CatalogFailure()
            cursor = dataSpec.position.toInt()
            buffer = asset.bytes
            end = if (dataSpec.length == C.LENGTH_UNSET.toLong()) buffer.size
                else cursor + minOf(buffer.size.toLong() - cursor, dataSpec.length).toInt()
            if (cursor > end) throw CatalogFailure()
            bytesTransferred(buffer.size)
            return (end - cursor).toLong()
        } catch (failed: Exception) {
            close()
            if (failed is CatalogFailure && failed.status != 404) throw failed
            // A server without this optional renderer can still serve the
            // original. The direct heartbeat checks the lease independently.
            throw CatalogFailure()
        }
    }

    override fun read(target: ByteArray, offset: Int, length: Int): Int {
        if (uri == null || !stream.current()) throw CatalogFailure(403)
        if (length == 0) return 0
        if (cursor >= end) return C.RESULT_END_OF_INPUT
        val n = minOf(length, end - cursor)
        buffer.copyInto(target, offset, cursor, cursor + n)
        cursor += n
        return n
    }

    override fun close() {
        if (uri == null) return
        uri = null
        buffer = ByteArray(0)
        transferEnded()
    }

    companion object {
        fun source(stream: CatalogStream, choice: RenderedVideo, item: MediaItem): MediaSource {
            val factory = DataSource.Factory { CatalogHls(stream, choice) }
            val hls = HlsMediaSource.Factory(factory).createMediaSource(item.buildUpon().setUri(HLS + "main.m3u8").build())
            return CatalogDataSource.clip(stream, hls)
        }
    }
}

private const val HLS = "ferrex-catalog://current/hls/"
private val PIECE = Regex("""main[.]m3u8|[av][0-9]{1,3}([.]m3u8|[.]mp4|-[0-9]{1,8}[.]m4s)""")

internal fun hlsName(uri: String): String? {
    if (!uri.startsWith(HLS)) return null
    return uri.substring(HLS.length).takeIf(PIECE::matches)
}
