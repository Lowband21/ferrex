@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.net.Uri
import android.os.Looper
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import androidx.media3.session.SessionCommands
import androidx.media3.session.SessionResult
import com.ferrex.android.core.playback.PlaybackSessionHost

/** The only Android MediaSession host. Local playback remains owned while remote controls are selected. */
class FerrexPlaybackService : MediaSessionService() {
    private var host: PlaybackSessionHost? = null
    private var session: MediaSession? = null
    private var idle: ExoPlayer? = null
    private var delegated: Player? = null
    private var foreground = false
    private var notificationNonce = java.util.UUID.randomUUID().toString()
    private var notificationFence: Pair<Long, Long>? = null
    private val notificationListener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) { updateNotification() }
    }

    override fun onCreate() {
        super.onCreate()
        val owner = PlaybackServiceConnection.current()
        if (owner == null) {
            // A system/cold service start cannot restore an executable route or a remote selection.
            stopSelf()
            return
        }
        host = owner
        val empty = ExoPlayer.Builder(this).build().also { idle = it }
        session = MediaSession.Builder(this, guarded(empty))
            .setCallback(object : MediaSession.Callback {
                override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
                    if (controller.packageName != packageName && !controller.isTrusted) return MediaSession.ConnectionResult.reject()
                    return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                        .setAvailableSessionCommands(SessionCommands.EMPTY)
                        .setAvailablePlayerCommands(allowedCommands(session.player))
                        .build()
                }
                @Suppress("DEPRECATION")
                override fun onPlayerCommandRequest(session: MediaSession, controller: MediaSession.ControllerInfo, playerCommand: Int): Int =
                    if (owner.notificationControlsCurrent && session.player.isCommandAvailable(playerCommand)) SessionResult.RESULT_SUCCESS
                    else SessionResult.RESULT_ERROR_INVALID_STATE
            })
            .build().also(::addSession)
        owner.onLocalPlayerChanged = { selectSessionPlayer() }
        owner.onPlaybackChanged = { updateNotification() }
        selectSessionPlayer()
        owner.serviceAttached()
    }

    private fun allowedCommands(player: Player): Player.Commands {
        val controlsCurrent = host?.notificationControlsCurrent == true
        val readable = listOf(Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_GET_METADATA,
            Player.COMMAND_GET_TIMELINE, Player.COMMAND_GET_TRACKS, Player.COMMAND_GET_TEXT,
            Player.COMMAND_GET_AUDIO_ATTRIBUTES, Player.COMMAND_GET_VOLUME)
        val writable = listOf(Player.COMMAND_PLAY_PAUSE, Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
            Player.COMMAND_SEEK_BACK, Player.COMMAND_SEEK_FORWARD, Player.COMMAND_SET_VOLUME,
            Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS)
        return Player.Commands.Builder().apply {
            readable.forEach { if (player.isCommandAvailable(it)) add(it) }
            if (controlsCurrent) writable.forEach { if (player.isCommandAvailable(it)) add(it) }
        }.build()
    }

    private fun mutateLocal(player: Player, effect: () -> Unit) {
        val owner = host ?: return
        if (!owner.notificationControlsCurrent) return
        if (owner.player === player) owner.beforeLocalMutation()
        effect()
    }

    private fun guarded(player: Player): Player {
        require(player.applicationLooper == Looper.getMainLooper()) { "All session delegates must use the main looper" }
        return object : ForwardingPlayer(player) {
            override fun getAvailableCommands() = allowedCommands(player)
            override fun isCommandAvailable(command: Int) = availableCommands.contains(command)
            override fun play() = mutateLocal(player) { player.play() }
            override fun pause() = mutateLocal(player) { player.pause() }
            override fun setPlayWhenReady(playWhenReady: Boolean) {
                mutateLocal(player) { player.playWhenReady = playWhenReady }
            }
            override fun seekTo(positionMs: Long) {
                if (player.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)) mutateLocal(player) { player.seekTo(positionMs) }
            }
            override fun seekTo(mediaItemIndex: Int, positionMs: Long) {
                if (mediaItemIndex == player.currentMediaItemIndex) seekTo(positionMs)
            }
            override fun seekBack() = mutateLocal(player) { player.seekBack() }
            override fun seekForward() = mutateLocal(player) { player.seekForward() }
            override fun setTrackSelectionParameters(parameters: androidx.media3.common.TrackSelectionParameters) {
                if (player.isCommandAvailable(Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS)) mutateLocal(player) { player.trackSelectionParameters = parameters }
            }
            override fun setVolume(volume: Float) {
                if (player.isCommandAvailable(Player.COMMAND_SET_VOLUME)) mutateLocal(player) {
                    if (host?.player === player) host?.setVolume(volume) else player.volume = volume
                }
            }
        }
    }

    private fun selectSessionPlayer() {
        val owner = host ?: return
        val selected = owner.notificationPlayer ?: idle ?: return
        if (delegated === selected) return
        delegated?.removeListener(notificationListener)
        delegated = selected
        session?.setPlayer(guarded(selected))
        selected.addListener(notificationListener)
        session?.let { mediaSession ->
            mediaSession.connectedControllers.forEach { controller ->
                mediaSession.setAvailableCommands(controller, SessionCommands.EMPTY, allowedCommands(selected))
            }
        }
        updateNotification()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? = session

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // The exported service accepts Binder controllers through onConnect. Raw service intents
        // are not authenticated controllers and cannot become a media-button load/control path.
        super.onStartCommand(null, flags, startId)
        val owner = host
        if (intent?.action == ACTION_TOGGLE && owner != null &&
            intent.getLongExtra(EXTRA_GENERATION, -1) == owner.controlGeneration &&
            intent.getLongExtra(EXTRA_LAUNCH, -1) == owner.launchId &&
            intent.getStringExtra(EXTRA_NONCE) == notificationNonce && owner.notificationControlsCurrent) {
            owner.notificationPlayer?.takeIf { it.isCommandAvailable(Player.COMMAND_PLAY_PAUSE) }?.let {
                mutateLocal(it) { it.playWhenReady = intent.getBooleanExtra(EXTRA_PLAY, false) }
            }
        }
        return START_NOT_STICKY
    }

    /** Default Media3 foreground handling only follows the delegated player, overlooking the local one. */
    override fun onUpdateNotification(session: MediaSession, startInForegroundRequired: Boolean) {
        updateNotification()
    }

    private fun ongoing(player: Player?): Boolean = player?.let {
        it.playWhenReady && (it.playbackState == Player.STATE_READY || it.playbackState == Player.STATE_BUFFERING)
    } == true

    private fun updateNotification() {
        val mediaSession = session ?: return
        val owner = host ?: return
        val selected = owner.notificationPlayer
        mediaSession.connectedControllers.forEach { controller ->
            mediaSession.setAvailableCommands(controller, SessionCommands.EMPTY, allowedCommands(delegated ?: return@forEach))
        }
        val fence = owner.controlGeneration to owner.launchId
        if (notificationFence != fence) {
            notificationFence = fence
            notificationNonce = java.util.UUID.randomUUID().toString()
        }
        val needsForeground = ongoing(owner.player) || ongoing(selected)
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW))
        if (selected?.currentMediaItem == null && !needsForeground) {
            if (foreground) stopForeground(STOP_FOREGROUND_REMOVE)
            foreground = false
            manager.cancel(NOTIFICATION_ID)
            return
        }
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(selected?.mediaMetadata?.title ?: "Ferrex")
            .setContentText(if (owner.remoteControlSelected) selected?.mediaMetadata?.subtitle
                ?.takeIf { it.isNotBlank() }?.let { "Controls on $it" } ?: "Remote playback controls" else "Playback")
            .setStyle(Notification.MediaStyle().setMediaSession(mediaSession.platformToken))
            .setOnlyAlertOnce(true)
            .setOngoing(needsForeground)
        packageManager.getLaunchIntentForPackage(packageName)?.let {
            notification.setContentIntent(PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
        }
        if (owner.notificationControlsCurrent && selected?.isCommandAvailable(Player.COMMAND_PLAY_PAUSE) == true) {
            val action = Intent(this, FerrexPlaybackService::class.java).setAction(ACTION_TOGGLE)
                .setData(Uri.parse("ferrex-playback://control/${owner.controlGeneration}/${owner.launchId}"))
                .putExtra(EXTRA_GENERATION, owner.controlGeneration).putExtra(EXTRA_LAUNCH, owner.launchId)
                .putExtra(EXTRA_NONCE, notificationNonce).putExtra(EXTRA_PLAY, !selected.playWhenReady)
            val pending = PendingIntent.getService(this, 0, action, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            notification.addAction(Notification.Action.Builder(
                android.graphics.drawable.Icon.createWithResource(this,
                    if (selected.playWhenReady) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play),
                if (selected.playWhenReady) "Pause" else "Play", pending,
            ).build())
        }
        if (needsForeground) {
            startForeground(NOTIFICATION_ID, notification.build())
            foreground = true
        } else {
            if (foreground) stopForeground(STOP_FOREGROUND_DETACH)
            foreground = false
            manager.notify(NOTIFICATION_ID, notification.build())
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        if (!foreground) stopSelf()
    }

    override fun onDestroy() {
        delegated?.removeListener(notificationListener)
        delegated = null
        session?.release()
        session = null
        host?.serviceDetached()
        host = null
        idle?.release()
        idle = null
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL = "ferrex-playback"
        private const val NOTIFICATION_ID = 1001
        private const val ACTION_TOGGLE = "com.ferrex.android.playback.TOGGLE"
        private const val EXTRA_GENERATION = "controlGeneration"
        private const val EXTRA_LAUNCH = "launchId"
        private const val EXTRA_NONCE = "notificationNonce"
        private const val EXTRA_PLAY = "play"
    }
}
