@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.view.View
import androidx.media3.common.Player
import androidx.media3.ui.PlayerView
import androidx.media3.ui.R as Media3R

/** Keep Media3's native phone indicator only during a real, policy-visible interruption. */
internal class PhoneBufferingIndicator {
    private var view: PlayerView? = null
    private var player: Player? = null
    private var visible = false
    private val listener = object : Player.Listener {
        // Native recovery clears the spinner immediately, even before Compose observes it.
        override fun onEvents(player: Player, events: Player.Events) = applyVisibility()
    }

    fun bind(view: PlayerView, player: Player, visible: Boolean) {
        if (this.view !== view || this.player !== player) {
            this.view?.let(::unbind)
            this.view = view
            this.player = player
            player.addListener(listener)
        }
        this.visible = visible
        view.setShowBuffering(PlayerView.SHOW_BUFFERING_NEVER)
        applyVisibility()
    }

    private fun applyVisibility() {
        val stalled = player?.let { it.playWhenReady && it.playbackState == Player.STATE_BUFFERING && !it.isPlaying } == true
        view?.findViewById<View>(Media3R.id.exo_buffering)?.visibility = if (visible && stalled) View.VISIBLE else View.GONE
    }

    fun unbind(view: PlayerView) {
        if (this.view !== view) return
        visible = false
        applyVisibility()
        player?.removeListener(listener)
        player = null
        this.view = null
    }
}
