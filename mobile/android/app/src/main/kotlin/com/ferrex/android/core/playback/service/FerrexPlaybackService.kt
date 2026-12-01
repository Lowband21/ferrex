@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.net.Uri
import android.os.Looper
import android.os.Bundle
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import androidx.media3.session.SessionCommands
import androidx.media3.session.SessionResult
import androidx.media3.session.SessionError
import androidx.media3.session.SessionCommand
import androidx.media3.session.CommandButton
import com.ferrex.android.core.companion.CompanionDisplayedCommand
import com.ferrex.android.core.companion.CompanionCommand
import com.ferrex.android.core.companion.CompanionNext
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.playback.FencedPlaybackPlayer
import com.ferrex.android.core.playback.PlaybackArtwork
import com.ferrex.android.core.playback.PlaybackArtworkController
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel

/** The only Android MediaSession host. Local playback remains owned while remote controls are selected. */
class FerrexPlaybackService : MediaSessionService() {
    private var host: PlaybackSessionHost? = null
    private var session: MediaSession? = null
    private var idle: ExoPlayer? = null
    private var delegated: Player? = null
    private var sessionPlayer: ArtworkSessionPlayer? = null
    private val artworkScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val artwork = PlaybackArtworkController(artworkScope) { updateNotification() }
    private var foreground = false
        set(value) { field=value; PlaybackServiceConnection.isForeground=value }
    private data class NotificationState(val generation: Long, val launch: Long, val title: String?, val subtitle: String?,
        val wanted: Boolean, val state: Int?, val loaded: Boolean, val playing: Boolean,
        val controls: Boolean, val remote: Boolean, val next: CompanionDisplayedCommand?, val artwork: PlaybackArtwork?)
    private var lastNotification: NotificationState? = null
    private var foregroundState: Boolean? = null
    private var notificationNonce = java.util.UUID.randomUUID().toString()
    private var notificationFence: Pair<Long, Long>? = null
    private var nextAction: CompanionDisplayedCommand? = null
    // A possible foreground start is answered in onStartCommand, so no self-stop may come before it.
    private var startHandled = false
    private val notificationListener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) { updateNotification() }
    }

    override fun onCreate() {
        super.onCreate()
        // Created first: a foreground start must be answered even when no owner exists.
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW))
        // A system/cold service start cannot restore an executable route or a remote selection.
        // It is answered and stopped in onStartCommand instead of here.
        val owner = PlaybackServiceConnection.current() ?: return
        host = owner
        val empty = ExoPlayer.Builder(this).build().also { idle = it }
        session = MediaSession.Builder(this, decorated(empty))
            .setBitmapLoader(ArtworkSessionBitmapLoader { artwork.value })
            .setCallback(object : MediaSession.Callback {
                override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
                    if (controller.packageName != packageName && !controller.isTrusted) return MediaSession.ConnectionResult.reject()
                    return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                        .setAvailableSessionCommands(allowedSessionCommands())
                        .setAvailablePlayerCommands(allowedCommands(session.player))
                        .build()
                }
                @Suppress("DEPRECATION")
                override fun onPlayerCommandRequest(session: MediaSession, controller: MediaSession.ControllerInfo, playerCommand: Int): Int =
                    if (owner.notificationControlsCurrent && session.player.isCommandAvailable(playerCommand)) SessionResult.RESULT_SUCCESS
                    else SessionError.ERROR_INVALID_STATE
                override fun onCustomCommand(session: MediaSession, controller: MediaSession.ControllerInfo, customCommand: SessionCommand, args: Bundle): ListenableFuture<SessionResult> {
                    val displayed = nextAction
                    if (displayed == null || customCommand.customAction != nextSessionCommand().customAction || !owner.notificationControlsCurrent)
                        return Futures.immediateFuture(SessionResult(SessionError.ERROR_INVALID_STATE))
                    val sent = owner.requestRemote(displayed, owner.controlGeneration)
                    val result = Futures.transform(sent, { SessionResult(SessionResult.RESULT_SUCCESS) }, MoreExecutors.directExecutor())
                    return Futures.catching(result, Throwable::class.java, { SessionResult(SessionError.ERROR_INVALID_STATE) }, MoreExecutors.directExecutor())
                }
            })
            .build().also(::addSession)
        owner.onLocalPlayerChanged = { selectSessionPlayer() }
        owner.onPlaybackChanged = { updateNotification() }
        selectSessionPlayer()
        owner.serviceAttached()
    }

    private fun nextSessionCommand() = SessionCommand(NEXT_CUSTOM_PREFIX + notificationNonce, Bundle.EMPTY)
    private fun allowedSessionCommands(): SessionCommands = if (nextAction != null && host?.notificationControlsCurrent == true)
        SessionCommands.Builder().add(nextSessionCommand()).build() else SessionCommands.EMPTY
    private fun nextLabel(displayed: CompanionDisplayedCommand) = when ((displayed.command as CompanionCommand.Next).kind) {
        CompanionNext.Episode -> "Next episode"
        CompanionNext.Item -> "Next item"
        CompanionNext.Turn -> "Next turn"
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

    private fun guarded(player: Player): Player {
        require(player.applicationLooper == Looper.getMainLooper()) { "All session delegates must use the main looper" }
        return object : FencedPlaybackPlayer(player, { host?.notificationControlsCurrent == true }, { control ->
            val owner = host
            if (owner != null && owner.player === player) {
                owner.dispatchControl(control, stillCurrent = { owner.player === player && owner.notificationControlsCurrent })
            } else if (control.supportedBy(player)) {
                control.applyTo(player) // The remote Player maps the same input into its selected session.
            }
        }, replay = { host?.takeIf { it.player === player }?.requestReplay(expectedPlayer = player) == true }) {
            override fun getAvailableCommands() = allowedCommands(player)
            override fun isCommandAvailable(command: Int) = availableCommands.contains(command)
        }
    }

    private fun decorated(player: Player): ArtworkSessionPlayer = ArtworkSessionPlayer(guarded(player)) {
        artwork.value?.encoded
    }.also { sessionPlayer = it }

    private fun selectSessionPlayer() {
        val owner = host ?: return
        val selected = owner.notificationPlayer ?: idle ?: return
        if (delegated === selected) return
        delegated?.removeListener(notificationListener)
        val previous = sessionPlayer
        artwork.select(null)
        delegated = selected
        session?.setPlayer(decorated(selected))
        previous?.close()
        selected.addListener(notificationListener)
        session?.let { mediaSession ->
            mediaSession.connectedControllers.forEach { controller ->
                mediaSession.setAvailableCommands(controller, allowedSessionCommands(), allowedCommands(selected))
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
        if (owner == null) {
            answerForegroundStart()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        startHandled = true
        if (!foreground && intent?.action == Intent.ACTION_MEDIA_BUTTON) {
            // A platform media-button start of the exported service is a foreground start.
            answerForegroundStart()
            lastNotification = null; foregroundState = null
            updateNotification()
        } else if (!foreground && owner.hasRetainedPlace) {
            // The retained-place self-stop deferred from onCreate happens here, after this start is handled.
            lastNotification = null
            updateNotification()
        }
        if (intent != null && (intent.action == ACTION_TOGGLE || intent.action == ACTION_NEXT) && owner != null &&
            intent.getLongExtra(EXTRA_GENERATION, -1) == owner.controlGeneration &&
            intent.getLongExtra(EXTRA_LAUNCH, -1) == owner.launchId &&
            intent.getStringExtra(EXTRA_NONCE) == notificationNonce && owner.notificationControlsCurrent) {
            if (intent.action == ACTION_NEXT) nextAction?.let { owner.requestRemote(it, owner.controlGeneration) }
            else owner.notificationPlayer?.takeIf { it.isCommandAvailable(Player.COMMAND_PLAY_PAUSE) }?.let {
                guarded(it).playWhenReady = intent.getBooleanExtra(EXTRA_PLAY, false)
            }
        }
        return START_NOT_STICKY
    }

    /** A foreground start (for example a remembered media button after process death) must reach
     * startForeground before the service stops or ignores it, or the platform kills the process. */
    private fun answerForegroundStart() {
        val placeholder = Notification.Builder(this, CHANNEL).setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle("Ferrex").build()
        if (runCatching { startForeground(NOTIFICATION_ID, placeholder) }.isSuccess) stopForeground(STOP_FOREGROUND_REMOVE)
    }

    /** Default Media3 foreground handling only follows the delegated player, overlooking the local one. */
    override fun onUpdateNotification(session: MediaSession, startInForegroundRequired: Boolean) {
        updateNotification()
    }

    private fun ongoing(player: Player?): Boolean = player?.let {
        it.playWhenReady && (it.playbackState == Player.STATE_READY || it.playbackState == Player.STATE_BUFFERING)
    } == true

    // Every notification below is MediaStyle with the active platform MediaSession token.
    // Media session notifications are exempt from POST_NOTIFICATIONS (Android 13+):
    // https://developer.android.com/develop/ui/views/notifications/notification-permission#media-sessions
    @android.annotation.SuppressLint("NotificationPermission")
    private fun updateNotification() {
        val mediaSession = session ?: return
        val owner = host ?: return
        val selected = owner.notificationPlayer
        artwork.select(if (selected?.currentMediaItem != null) owner.notificationArtwork() else null)
        sessionPlayer?.refreshArtwork()
        val loaded = owner.activeRoute != null && owner.player?.currentMediaItem != null
        val playing = ongoing(owner.player) || ongoing(selected)
        val displayedNext = owner.captureRemoteNext(owner.controlGeneration)
        val current = NotificationState(owner.controlGeneration, owner.launchId, selected?.mediaMetadata?.title?.toString(),
            selected?.mediaMetadata?.subtitle?.toString(), selected?.playWhenReady == true, selected?.playbackState,
            loaded, playing, owner.notificationControlsCurrent, owner.remoteControlSelected, displayedNext, artwork.value)
        if (lastNotification == current) return
        val previousPlaying = lastNotification?.playing == true
        lastNotification = current
        val fence = owner.controlGeneration to owner.launchId
        if (notificationFence != fence || nextAction != displayedNext) {
            notificationFence = fence
            notificationNonce = java.util.UUID.randomUUID().toString()
        }
        nextAction = displayedNext
        mediaSession.connectedControllers.forEach { controller ->
            mediaSession.setAvailableCommands(controller, allowedSessionCommands(), allowedCommands(delegated ?: return@forEach))
        }
        @Suppress("DEPRECATION")
        val nextLayout = displayedNext?.let {
            listOf(CommandButton.Builder().setDisplayName(nextLabel(it)).setIconResId(android.R.drawable.ic_media_next)
                .setSessionCommand(nextSessionCommand()).build())
        } ?: emptyList()
        mediaSession.setCustomLayout(nextLayout)
        val needsForeground = playing || loaded
        val manager = getSystemService(NotificationManager::class.java)
        if (selected?.currentMediaItem == null && !needsForeground) {
            if (foreground) stopForeground(STOP_FOREGROUND_REMOVE)
            foreground = false
            foregroundState = false
            manager.cancel(NOTIFICATION_ID)
            if (owner.hasRetainedPlace && startHandled) stopSelf()
            return
        }
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(selected?.mediaMetadata?.title ?: "Ferrex")
            .setLargeIcon(current.artwork?.bitmap)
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
                .setData(Uri.parse("ferrex-playback://control/${owner.controlGeneration}/${owner.launchId}/$notificationNonce/toggle"))
                .putExtra(EXTRA_GENERATION, owner.controlGeneration).putExtra(EXTRA_LAUNCH, owner.launchId)
                .putExtra(EXTRA_NONCE, notificationNonce).putExtra(EXTRA_PLAY, !selected.playWhenReady)
            val pending = PendingIntent.getService(this, 0, action, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            notification.addAction(Notification.Action.Builder(
                android.graphics.drawable.Icon.createWithResource(this,
                    if (selected.playWhenReady) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play),
                if (selected.playWhenReady) "Pause" else "Play", pending,
            ).build())
        }
        if (displayedNext != null && owner.notificationControlsCurrent) {
            val action = Intent(this, FerrexPlaybackService::class.java).setAction(ACTION_NEXT)
                .setData(Uri.parse("ferrex-playback://control/${owner.controlGeneration}/${owner.launchId}/$notificationNonce/next"))
                .putExtra(EXTRA_GENERATION, owner.controlGeneration).putExtra(EXTRA_LAUNCH, owner.launchId).putExtra(EXTRA_NONCE, notificationNonce)
            val pending = PendingIntent.getService(this, 1, action, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            notification.addAction(Notification.Action.Builder(android.graphics.drawable.Icon.createWithResource(this, android.R.drawable.ic_media_next),
                nextLabel(displayedNext), pending).build())
        }
        val built = notification.build()
        // The platform may demote paused media services. Events can update the notification;
        // only a transition into loaded/playing is allowed to request foreground again.
        val foregroundTransition = foregroundState != needsForeground || needsForeground && current.playing && !previousPlaying
        foregroundState = needsForeground
        if (needsForeground && foregroundTransition) {
            try {
                startForeground(NOTIFICATION_ID, built)
                foreground = true
                return
            } catch (denied: IllegalStateException) {
                com.ferrex.android.core.playback.PlaybackDiagnosticLog.warn("PlaybackService", "foreground_start_denied fallback=notification class=${denied.javaClass.simpleName}")
                foreground = false
            } catch (denied: SecurityException) {
                com.ferrex.android.core.playback.PlaybackDiagnosticLog.warn("PlaybackService", "foreground_permission_denied fallback=notification")
                foreground = false
            }
        }
        if (!needsForeground && foreground) { stopForeground(STOP_FOREGROUND_DETACH); foreground = false }
        runCatching { manager.notify(NOTIFICATION_ID, built) }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        if (!foreground) stopSelf()
    }

    override fun onDestroy() {
        foreground=false
        artwork.close()
        artworkScope.cancel()
        delegated?.removeListener(notificationListener)
        delegated = null
        nextAction = null
        session?.release()
        sessionPlayer?.close()
        sessionPlayer = null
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
        private const val ACTION_NEXT = "com.ferrex.android.playback.NEXT"
        private const val NEXT_CUSTOM_PREFIX = "com.ferrex.android.playback.NEXT."
        private const val EXTRA_GENERATION = "controlGeneration"
        private const val EXTRA_LAUNCH = "launchId"
        private const val EXTRA_NONCE = "notificationNonce"
        private const val EXTRA_PLAY = "play"
    }
}
