@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player

import android.app.Activity
import android.app.AppOpsManager
import android.app.PendingIntent
import android.app.PictureInPictureParams
import android.app.RemoteAction
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.graphics.Rect
import android.graphics.drawable.Icon
import android.os.Build
import android.util.Rational
import android.view.View
import androidx.annotation.RequiresApi
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.core.content.ContextCompat
import androidx.media3.common.Player
import androidx.media3.common.VideoSize
import androidx.media3.ui.PlayerView
import androidx.media3.ui.R as Media3R
import com.ferrex.android.core.playback.PlaybackSessionHost
import java.util.UUID
import kotlin.math.roundToInt

internal val LocalPhonePictureInPicture = staticCompositionLocalOf<PhonePictureInPicture?> { null }

/** Owns the window transition. The playback host keeps the player and its progress. */
internal class PhonePictureInPicture(private val activity: Activity) {
    private data class Visit(val host: PlaybackSessionHost, val token: PlaybackSessionHost.PresentationVisit) {
        fun isCurrent() = host.presentationVisit === token && !host.remoteControlSelected && host.playbackAuthorityCurrent
    }
    private var view: PlayerView? = null
    private var player: Player? = null
    private var surfaceCurrent: () -> Boolean = { false }
    private var visit: Visit? = null
    private var pinned: Visit? = null
    private var closed = false
    private var activityResumed = false
    private data class Window(val eligible: Boolean, val bounds: Rect?, val aspect: Rational?)
    private var published: Window? = null
    var canEnter by mutableStateOf(false)
        private set
    var videoOnly by mutableStateOf(false)
        private set

    private val supported = activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)
    private val layout = View.OnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> update() }
    private val listener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) = update()
    }
    private val closeReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (!activity.isInPictureInPictureMode || !videoOnly) return
            pauseAndSave()
            activity.finish()
        }
    }
    private val closeIntent = if (supported && Build.VERSION.SDK_INT >= 33) {
        val action = "${activity.packageName}.PIP_CLOSE.${UUID.randomUUID()}"
        ContextCompat.registerReceiver(activity, closeReceiver, IntentFilter(action), ContextCompat.RECEIVER_NOT_EXPORTED)
        PendingIntent.getBroadcast(activity, 0, Intent(action).setPackage(activity.packageName), PendingIntent.FLAG_IMMUTABLE)
    } else null

    fun bind(view: PlayerView, player: Player, host: PlaybackSessionHost, current: () -> Boolean) {
        if (!supported || closed) return
        if (this.view !== view || this.player !== player) {
            removeListeners()
            this.view = view
            this.player = player
            view.addOnLayoutChangeListener(layout)
            val frame = view.findViewById<View>(Media3R.id.exo_content_frame)
            frame?.addOnLayoutChangeListener(layout)
            player.addListener(listener)
        }
        surfaceCurrent = current
        visit = host.presentationVisit?.let { Visit(host, it) }
        update()
    }

    fun unbind(view: PlayerView) {
        if (this.view !== view) return
        removeListeners()
        this.view = null
        player = null
        visit = null
        update()
    }

    private fun removeListeners() {
        view?.removeOnLayoutChangeListener(layout)
        view?.findViewById<View>(Media3R.id.exo_content_frame)?.removeOnLayoutChangeListener(layout)
        player?.removeListener(listener)
    }

    @Suppress("DEPRECATION")
    private fun allowedByUser(): Boolean {
        val ops = activity.getSystemService(AppOpsManager::class.java)
        val mode = ops?.checkOpNoThrow(AppOpsManager.OPSTR_PICTURE_IN_PICTURE,
            android.os.Process.myUid(), activity.packageName)
        return mode == null || mode == AppOpsManager.MODE_ALLOWED || mode == AppOpsManager.MODE_DEFAULT
    }

    private fun window(): Window {
        val surface = view?.findViewById<View>(Media3R.id.exo_content_frame) ?: view
        val bounds = Rect().takeIf { surface?.getGlobalVisibleRect(it) == true && !it.isEmpty }
        val aspect = player?.videoSize?.let(::pictureAspect)
        val visiblePlayback = visit?.isCurrent() == true && surfaceCurrent() && player?.isPlaying == true
        return Window(visiblePlayback && bounds != null && aspect != null && allowedByUser(), bounds, aspect)
    }

    private fun update() {
        if (!supported || closed || activity.isFinishing) return
        val active = pinned
        if (active != null && !active.isCurrent() && videoOnly) {
            pinned = null
            activity.finish()
            return
        }
        val window = window()
        canEnter = window.eligible && !videoOnly
        if (published == window) return
        published = window
        activity.setPictureInPictureParams(parameters(window))
    }

    private fun parameters(window: Window): PictureInPictureParams = PictureInPictureParams.Builder().apply {
        if (!videoOnly && window.eligible) window.bounds?.let(::setSourceRectHint)
        if (window.eligible || videoOnly) window.aspect?.let(::setAspectRatio)
        if (Build.VERSION.SDK_INT >= 31) {
            setAutoEnterEnabled(window.eligible)
            setSeamlessResizeEnabled(true)
        }
        if (Build.VERSION.SDK_INT >= 33) applyCloseAction(this)
    }.build()

    @RequiresApi(33)
    private fun applyCloseAction(builder: PictureInPictureParams.Builder) {
        closeIntent?.let {
            builder.setCloseAction(RemoteAction(Icon.createWithResource(activity, android.R.drawable.ic_menu_close_clear_cancel),
                "Close picture-in-picture", "Close picture-in-picture", it))
        }
    }

    fun enter() {
        if (!supported || activity.isInPictureInPictureMode || activity.isFinishing) return
        val window = window()
        if (!window.eligible) return
        val params = parameters(window)
        startTransition()
        val entered = try { activity.enterPictureInPictureMode(params) }
        catch (_: IllegalStateException) { false }
        if (!entered) {
            pinned = null
            videoOnly = false
            view?.useController = true
            update()
        }
    }

    fun userLeave() {
        if (Build.VERSION.SDK_INT < 31) enter()
    }

    fun startTransition() {
        if (pinned == null) pinned = visit
        videoOnly = true
        canEnter = false
        view?.hideController()
        view?.useController = false
        view?.findViewById<View>(Media3R.id.exo_buffering)?.visibility = View.GONE
    }

    fun modeChanged(inPicture: Boolean) {
        if (inPicture) {
            if (pinned == null) startTransition()
            if (pinned?.isCurrent() != true) activity.finish()
        } else if (activityResumed || pinned == null) {
            expanded()
        }
    }

    fun paused() { activityResumed = false }

    fun resumed() {
        activityResumed = true
        if (!activity.isInPictureInPictureMode) expanded()
    }

    private fun expanded() {
        pinned = null
        videoOnly = false
        published = null
        update()
    }

    fun hostChanged() = update()

    private fun pauseAndSave() {
        val owner = pinned
        pinned = null
        if (owner?.isCurrent() == true) owner.host.pauseDismissedPicture(owner.token)
    }

    fun destroy() {
        closed = true
        if (!activity.isChangingConfigurations) pauseAndSave()
        closeIntent?.let {
            activity.unregisterReceiver(closeReceiver)
            it.cancel()
        }
        removeListeners()
        view = null
        player = null
        visit = null
    }
}

private fun pictureAspect(size: VideoSize): Rational? {
    if (size.width <= 0 || size.height <= 0) return null
    val ratio = size.width.toFloat() * size.pixelWidthHeightRatio / size.height
    if (!ratio.isFinite() || ratio <= 0f) return null
    if (ratio <= 1f / 2.39f) return Rational(100, 239)
    if (ratio >= 2.39f) return Rational(239, 100)
    return Rational((ratio * 10_000).roundToInt().coerceIn(4185, 23900), 10_000)
}
