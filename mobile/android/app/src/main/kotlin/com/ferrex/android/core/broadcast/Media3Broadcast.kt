@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.broadcast

import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.hls.HlsMediaSource

/** Recording playlists grow from position zero. A live tune starts near the newest segment. */
internal fun ExoPlayer.openBroadcast(decoder: Decoder, ticket: ScreenTicket) {
    val item = MediaItem.Builder().setUri(decoder.url.toString())
    if (!ticket.start_at_beginning) {
        item.setLiveConfiguration(
            MediaItem.LiveConfiguration.Builder().setTargetOffsetMs(5_000).build()
        )
    }
    val media =
        HlsMediaSource.Factory(OkHttpDataSource.Factory(decoder.http))
            .createMediaSource(item.build())
    if (ticket.start_at_beginning) setMediaSource(media, 0L) else setMediaSource(media)
}

internal fun Player.jumpToLive(ticket: ScreenTicket) {
    // Seeking to the default on an EVENT would return to the first frame.
    val edge = ticket.livePosition(duration)
    if (edge != null) seekTo(edge) else seekToDefaultPosition()
    play()
}

/** Do not turn a pending seek into a resume point. */
internal fun Player.growingPosition(): Long? =
    when (playbackState) {
        Player.STATE_READY,
        Player.STATE_ENDED -> currentPosition.takeIf { it > 0L }
        else -> null
    }

internal fun Player.secondsBehindLive(): Long =
    when {
        duration != C.TIME_UNSET -> (duration - currentPosition).coerceAtLeast(0) / 1000
        currentLiveOffset != C.TIME_UNSET -> currentLiveOffset.coerceAtLeast(0) / 1000
        else -> 0
    }

internal fun Player.presentationMs(): Long? {
    val timeline = currentTimeline
    val index = currentMediaItemIndex
    if (index < 0 || index >= timeline.windowCount) return null
    val window = timeline.getWindow(index, androidx.media3.common.Timeline.Window())
    return window.windowStartTimeMs.takeIf { it != C.TIME_UNSET }?.plus(currentPosition)
}
