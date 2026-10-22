@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.util.Log
import android.view.SurfaceView
import androidx.core.view.doOnAttach
import androidx.core.view.doOnPreDraw
import androidx.media3.common.Player
import androidx.media3.ui.PlayerView

/** PlayerView/Media3 own SurfaceHolder creation and destruction. Never clear output to refresh a
 * paused frame: a synchronous callback can invalidate the input fence while the output is detached.
 */
internal fun PlayerView.bindPlaybackPlayer(player: Player, current: () -> Boolean) {
    if (!current() || this.player === player) return
    this.player = player
    fun record(phase: String) {
        if (this.player !== player) return
        val surface = videoSurfaceView as? SurfaceView
        Log.i("FerrexVideoOutput", "view_$phase current=${current()} attached=$isAttachedToWindow surface_valid=${surface?.holder?.surface?.isValid == true}" +
            " size=${surface?.width ?: 0}x${surface?.height ?: 0} state=${player.playbackState} playing=${player.isPlaying}")
    }
    record("bound")
    doOnAttach { record("attached") }
    doOnPreDraw { record("predraw") }
}
