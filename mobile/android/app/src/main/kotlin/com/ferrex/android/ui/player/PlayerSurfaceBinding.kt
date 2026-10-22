@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.view.SurfaceView
import androidx.core.view.doOnPreDraw
import androidx.media3.common.Player
import androidx.media3.ui.PlayerView

/** A headless paused destination can be READY before its display exists. Refresh only that output
 * after layout, letting Media3 release its first frame without Play, Seek or progress commands.
 */
internal fun PlayerView.bindPlaybackPlayer(player: Player, current: () -> Boolean) {
    if (!current() || this.player === player) return
    this.player = player
    if (player.playWhenReady || player.playbackState != Player.STATE_READY) return
    val position = player.currentPosition
    doOnPreDraw {
        val surface = videoSurfaceView as? SurfaceView ?: return@doOnPreDraw
        fun valid() = current() && this.player === player && isAttachedToWindow && surface.holder.surface?.isValid == true &&
            player.playbackState == Player.STATE_READY && !player.playWhenReady && !player.isPlaying && player.currentPosition == position
        if (!valid()) return@doOnPreDraw
        player.clearVideoSurfaceView(surface)
        if (valid()) player.setVideoSurfaceView(surface)
    }
}
