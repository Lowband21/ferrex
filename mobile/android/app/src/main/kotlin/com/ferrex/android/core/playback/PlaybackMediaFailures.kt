@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.ExoPlaybackException

internal inline fun <reified T : Throwable> Throwable.playbackCause(): T? {
    var node: Throwable? = this
    val visited = HashSet<Throwable>()
    while (node != null && visited.add(node)) {
        if (node is T) return node
        node = node.cause
    }
    return null
}

/** The server's own name for what it refused. */
internal fun HttpDataSource.InvalidResponseCodeException.mediaError(): String? =
    headerFields.entries.firstOrNull { it.key.equals("X-Media-Error", ignoreCase = true) }?.value?.firstOrNull()?.lowercase()

internal fun Throwable.streamFailure(): PlaybackFailure {
    playbackCause<HttpDataSource.InvalidResponseCodeException>()?.let { error ->
        return PlaybackFailureMapper.fromHttpStatus(error.responseCode, error.responseMessage, error.mediaError())
    }
    return if (playbackCause<java.net.SocketTimeoutException>() != null) PlaybackFailureMapper.timeout()
        else PlaybackFailureMapper.network()
}

internal fun PlaybackException.mediaFailure(): PlaybackFailure {
    if (playbackCause<HttpDataSource.InvalidResponseCodeException>() != null) return streamFailure()
    val renderer = this as? ExoPlaybackException
    val video = renderer?.rendererFormat?.sampleMimeType?.startsWith("video/") == true
    val audio = renderer?.rendererFormat?.sampleMimeType?.startsWith("audio/") == true
    val codec = renderer?.rendererFormat?.codecLabel()?.let { " ($it)" }.orEmpty()
    return when (errorCode) {
        PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED -> PlaybackFailureMapper.network()
        PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_TIMEOUT -> PlaybackFailureMapper.timeout()
        PlaybackException.ERROR_CODE_IO_FILE_NOT_FOUND -> PlaybackFailureMapper.fromHttpStatus(404)
        PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
        PlaybackException.ERROR_CODE_PARSING_CONTAINER_MALFORMED -> PlaybackFailure(
            PlaybackFailureKind.UnsupportedContainer, "This device cannot read this media container.", userRetryable = false)
        PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
        PlaybackException.ERROR_CODE_DECODING_FORMAT_EXCEEDS_CAPABILITIES -> PlaybackFailure(
            if (audio) PlaybackFailureKind.UnsupportedAudio else PlaybackFailureKind.UnsupportedVideo,
            if (audio) "No audio: this device cannot play this audio$codec." else "No picture: this device cannot play this video$codec.", userRetryable = false)
        PlaybackException.ERROR_CODE_DECODER_INIT_FAILED,
        PlaybackException.ERROR_CODE_DECODING_FAILED,
        PlaybackException.ERROR_CODE_DECODING_RESOURCES_RECLAIMED -> PlaybackFailure(
            if (video) PlaybackFailureKind.VideoDecoder else if (audio) PlaybackFailureKind.AudioDecoder else PlaybackFailureKind.Decoder,
            if (video) "The video decoder stopped$codec. Try playback again." else if (audio) "The audio decoder stopped$codec. Try playback again." else "The media decoder stopped. Try playback again.")
        in 5000..5999, in 7000..7999 -> PlaybackFailure(PlaybackFailureKind.Output, "The device could not open the media output. Try playback again.")
        // Anything else that cannot be read is wrong with the file, not with the way to the server.
        else -> if (playbackCause<HttpDataSource.HttpDataSourceException>() != null) streamFailure() else PlaybackFailureMapper.unknown()
    }
}

/**
 * Goes on with what the player has now if [error] only ended what it had before. That can happen at the very moment of the
 * change. The player then still seems to run from here, and its prepare() did nothing.
 */
internal fun Player.goOnAfter(error: PlaybackException): Boolean {
    val failed = (error as? ExoPlaybackException)?.mediaPeriodId ?: return false
    if (currentTimeline.getIndexOfPeriod(failed.periodUid) != C.INDEX_UNSET) return false
    PlaybackDiagnosticLog.info("Media3Playback", "What played before has failed. What replaced it goes on")
    prepare()
    return true
}

internal fun Format.codecLabel(): String = when (sampleMimeType) {
    "video/dolby-vision" -> "Dolby Vision"
    "video/hevc" -> "HEVC${if (codecs?.contains(".2.") == true) " 10-bit" else ""}"
    "video/avc" -> "H.264"
    "video/av01" -> "AV1"
    "audio/eac3", "audio/eac3-joc" -> "Dolby Digital Plus"
    "audio/true-hd" -> "Dolby TrueHD"
    else -> codecs ?: sampleMimeType ?: "unknown codec"
}

/** A supported audio group cannot hide an unsupported or deliberately unselected video group. */
internal fun Tracks.unplayableTrackFailure(): PlaybackFailure? {
    for (type in listOf(C.TRACK_TYPE_VIDEO, C.TRACK_TYPE_AUDIO)) {
        val groups = groups.filter { it.type == type && it.length > 0 }
        if (groups.isEmpty()) continue
        val supported = groups.any { group -> (0 until group.length).any { group.isTrackSupported(it, true) } }
        val selected = groups.any { it.isSelected }
        if (!supported || !selected) {
            val codec = groups.flatMap { group -> (0 until group.length).map { group.getTrackFormat(it).codecLabel() } }.distinct().joinToString(" / ")
            val video = type == C.TRACK_TYPE_VIDEO
            return PlaybackFailure(if (video) PlaybackFailureKind.UnsupportedVideo else PlaybackFailureKind.UnsupportedAudio,
                if (video) "No picture: this device can’t play this video ($codec)." else "No audio: this device can’t play this audio ($codec).",
                userRetryable = false)
        }
    }
    return null
}
