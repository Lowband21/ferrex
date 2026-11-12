@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.view.View
import androidx.media3.common.Player
import androidx.media3.ui.PlayerView
import androidx.media3.ui.R as Media3R

/** Keep Media3's native phone indicator, with visibility owned by the shared feedback policy.
 * Media3 otherwise hides it on READY before the policy's minimum dwell has elapsed. */
internal class PhoneBufferingIndicator {
    private var view: PlayerView? = null
    private var player: Player? = null
    private var visible = false
    private val listener = object : Player.Listener {
        // onEvents follows the native widget's individual state callbacks; restore the policy
        // decision before drawing, including BUFFERING -> READY while dwell remains.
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
        view?.findViewById<View>(Media3R.id.exo_buffering)?.visibility = if (visible) View.VISIBLE else View.GONE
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
