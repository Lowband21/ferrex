@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.util.Log
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import androidx.core.view.doOnAttach
import androidx.core.view.doOnPreDraw
import androidx.media3.common.Player
import androidx.media3.ui.PlayerView
import androidx.media3.ui.R as Media3R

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

/** Bounded, view-owned output evidence. These callbacks never change playback or the surface. */
internal class PlayerOutputDiagnostics {
    private var view: PlayerView? = null
    private var player: Player? = null
    private var detach: (() -> Unit)? = null
    private var binding = 0L
    private var generation = 0L
    private var current: () -> Boolean = { false }

    fun bind(view: PlayerView, player: Player, generation: Long, current: () -> Boolean, output: (Boolean) -> Unit = {}) {
        if (this.view === view && this.player === player) {
            this.generation = generation
            this.current = current
            return
        }
        this.view?.let(::unbind)
        this.view = view
        this.player = player
        this.generation = generation
        this.current = current
        val captured = ++binding
        var remaining = 24
        val surface = view.videoSurfaceView as? SurfaceView
        fun record(phase: String) {
            if (binding != captured || this.view !== view || this.player !== player) return
            output(phase != "surface_destroyed" && surface?.holder?.surface?.isValid == true)
            if (remaining <= 0) return
            remaining--
            val shutter = view.findViewById<View>(Media3R.id.exo_shutter)
            Log.i("FerrexVideoOutput", "view_$phase generation=${this.generation} current=${this.current()}" +
                " player_bound=${view.player === player} attached=${view.isAttachedToWindow} shown=${view.isShown}" +
                " surface_reference=${surface?.holder?.surface?.let(System::identityHashCode)}" +
                " surface_valid=${surface?.holder?.surface?.isValid == true} surface_size=${surface?.width ?: 0}x${surface?.height ?: 0}" +
                " shutter_visibility=${shutter?.visibility} shutter_shown=${shutter?.isShown} shutter_alpha=${shutter?.alpha}" +
                " state=${player.playbackState} playing=${player.isPlaying}")
        }
        val listener = object : Player.Listener {
            override fun onRenderedFirstFrame() {
                record("listener_frame")
                // PlayerView's own listener and its requested layout run after this callback.
                view.post { record("listener_frame_settled") }
            }
            override fun onVideoSizeChanged(videoSize: androidx.media3.common.VideoSize) = record("listener_video_size")
            override fun onSurfaceSizeChanged(width: Int, height: Int) = record("listener_surface_size")
        }
        val holder = object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) = record("surface_created")
            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = record("surface_changed")
            override fun surfaceDestroyed(holder: SurfaceHolder) = record("surface_destroyed")
        }
        val layout = View.OnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> record("layout") }
        // Observe before setPlayer so immediate listener delivery cannot escape this evidence.
        player.addListener(listener)
        surface?.holder?.addCallback(holder)
        view.addOnLayoutChangeListener(layout)
        detach = {
            output(false)
            player.removeListener(listener)
            surface?.holder?.removeCallback(holder)
            view.removeOnLayoutChangeListener(layout)
        }
        record("observer_bound")
    }

    fun unbind(view: PlayerView) {
        if (this.view !== view) return
        binding++
        detach?.invoke()
        detach = null
        this.view = null
        player = null
        current = { false }
    }
}
