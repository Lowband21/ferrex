@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Bundle
import android.os.Looper
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.CommandButton
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionCommands
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import com.ferrex.android.BuildConfig
import com.ferrex.android.core.companion.CompanionCommand
import com.ferrex.android.core.companion.CompanionDisplayedCommand
import com.ferrex.android.core.companion.CompanionNext
import com.ferrex.android.core.playback.FencedPlaybackPlayer
import com.ferrex.android.core.playback.PlaybackArtwork
import com.ferrex.android.core.playback.PlaybackArtworkController
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.playback.PlaybackDiagnosticLog
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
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
    private var controls: FencedPlaybackPlayer? = null
    private var contentIntent: PendingIntent? = null
    private val artworkScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val artwork = PlaybackArtworkController(artworkScope) { updateNotification() }
    private var foreground = false
        set(value) { field = value; PlaybackServiceConnection.isForeground = value }
    private data class NotificationState(
        val generation: Long, val launch: Long, val title: String?, val subtitle: String?,
        val wanted: Boolean, val hasItem: Boolean, val playing: Boolean, val localVisit: Boolean,
        val commands: Player.Commands, val remote: Boolean, val next: CompanionDisplayedCommand?,
        val artwork: PlaybackArtwork?,
    )
    private var lastNotification: NotificationState? = null
    private var postedNotification: Notification? = null
    private var notificationNonce = java.util.UUID.randomUUID().toString()
    private var nextAction: CompanionDisplayedCommand? = null
    private var startHandled = false

    private enum class Transport(val label: String, val icon: Int, val control: PlaybackControl, val command: Int) {
        Play("Play", android.R.drawable.ic_media_play, PlaybackControl.SetPlaying(true), Player.COMMAND_PLAY_PAUSE),
        Pause("Pause", android.R.drawable.ic_media_pause, PlaybackControl.SetPlaying(false), Player.COMMAND_PLAY_PAUSE),
        Previous("Previous", android.R.drawable.ic_media_previous, PlaybackControl.Previous, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM),
        Next("Next", android.R.drawable.ic_media_next, PlaybackControl.Next, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM),
        Back("Back 15 seconds", android.R.drawable.ic_media_rew, PlaybackControl.SeekBack, Player.COMMAND_SEEK_BACK),
        Forward("Forward 30 seconds", android.R.drawable.ic_media_ff, PlaybackControl.SeekForward, Player.COMMAND_SEEK_FORWARD),
    }

    private val notificationListener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) { updateNotification() }
    }

    override fun onCreate() {
        super.onCreate()
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW))
        val owner = PlaybackServiceConnection.current() ?: return
        host = owner
        val launch = if (BuildConfig.FLAVOR == "tv") packageManager.getLeanbackLaunchIntentForPackage(packageName)
            else packageManager.getLaunchIntentForPackage(packageName)
        contentIntent = launch?.let {
            it.action = ACTION_OPEN_PLAYBACK
            it.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        }
        val empty = ExoPlayer.Builder(this).build().also { idle = it }
        session = MediaSession.Builder(this, decorated(empty))
            .apply { contentIntent?.let(::setSessionActivity) }
            .setBitmapLoader(ArtworkSessionBitmapLoader { artwork.value })
            .setCallback(object : MediaSession.Callback {
                override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
                    if (controller.packageName != packageName && !controller.isTrusted) return MediaSession.ConnectionResult.reject()
                    val commands = session.player.availableCommands
                    return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                        .setAvailableSessionCommands(sessionCommands(commands))
                        .setAvailablePlayerCommands(commands)
                        .build()
                }

                @Suppress("DEPRECATION")
                override fun onPlayerCommandRequest(session: MediaSession, controller: MediaSession.ControllerInfo, playerCommand: Int): Int =
                    if (session.player.isCommandAvailable(playerCommand)) SessionResult.RESULT_SUCCESS else SessionError.ERROR_INVALID_STATE

                override fun onCustomCommand(
                    session: MediaSession, controller: MediaSession.ControllerInfo, customCommand: SessionCommand, args: Bundle,
                ): ListenableFuture<SessionResult> {
                    val action = timeSkips.firstOrNull { customCommand == sessionCommand(it) }
                    val accepted = action != null && runTransport(action)
                    return Futures.immediateFuture(SessionResult(
                        if (accepted) SessionResult.RESULT_SUCCESS else SessionError.ERROR_INVALID_STATE))
                }
            })
            .build().also(::addSession)
        owner.onLocalPlayerChanged = { selectSessionPlayer() }
        owner.onPlaybackChanged = { updateNotification() }
        selectSessionPlayer()
        owner.serviceAttached()
    }

    private val timeSkips = listOf(Transport.Back, Transport.Forward)

    private fun sessionCommand(action: Transport) =
        SessionCommand("com.ferrex.android.playback.${action.name}.$notificationNonce", Bundle.EMPTY)

    private fun sessionCommands(commands: Player.Commands): SessionCommands = SessionCommands.Builder().apply {
        timeSkips.filter { commands.contains(it.command) }.forEach { add(sessionCommand(it)) }
    }.build()

    private fun commands(player: Player): Player.Commands {
        val owner = host
        val current = owner != null && owner.notificationPlayer === player && owner.notificationControlsCurrent
        val builder = Player.Commands.Builder()
        readCommands.filter(player::isCommandAvailable).forEach { builder.add(it) }
        if (current && owner != null) {
            writeCommands.filter(player::isCommandAvailable).forEach { builder.add(it) }
            val queue = if (owner.remoteControlSelected) null else owner.screenPlayer
            queueCommands.filter { queue?.isCommandAvailable(it) == true }.forEach { builder.add(it) }
            if (owner.remoteControlSelected && owner.captureRemoteNext(owner.controlGeneration) != null) {
                builder.add(Player.COMMAND_SEEK_TO_NEXT).add(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
            }
        }
        return builder.build()
    }

    private fun dispatch(expected: Player, control: PlaybackControl, displayedNext: CompanionDisplayedCommand? = nextAction): Boolean {
        val owner = host ?: return false
        val generation = owner.controlGeneration
        val launch = owner.launchId
        fun current() = owner.notificationControlsCurrent && owner.notificationPlayer === expected &&
            owner.controlGeneration == generation && owner.launchId == launch
        if (!current()) return false
        if (owner.remoteControlSelected) {
            if (control == PlaybackControl.Next) {
                if (displayedNext == null || owner.captureRemoteNext(generation) != displayedNext) return false
                owner.requestRemote(displayedNext, generation)
                return true
            }
            if (!control.supportedBy(expected)) return false
            control.applyTo(expected)
            return true
        }
        if (control == PlaybackControl.SetPlaying(true) && !foreground &&
            !promoteForeground(postedNotification) && !owner.uiVisible) return false
        return owner.dispatchControl(control, stillCurrent = ::current)
    }

    private fun decorated(player: Player): ArtworkSessionPlayer {
        require(player.applicationLooper == Looper.getMainLooper()) { "All session delegates must use the main looper" }
        val guarded = object : FencedPlaybackPlayer(
            player,
            canControl = { host?.notificationPlayer === player && host?.notificationControlsCurrent == true },
            dispatch = { dispatch(player, it) },
            replay = { host?.takeIf { it.player === player && it.notificationPlayer === player }
                ?.requestReplay(expectedPlayer = player) == true },
            queueEnabled = {
                val command = if (it == PlaybackControl.Next) Transport.Next.command else Transport.Previous.command
                commands(player).contains(command)
            },
        ) {
            override fun getAvailableCommands() = commands(player)
        }
        controls = guarded
        return ArtworkSessionPlayer(guarded, { artwork.value?.encoded }, {
            host?.takeIf { it.notificationPlayer === player && !it.remoteControlSelected }?.notificationDisplay?.invoke()
        }).also { sessionPlayer = it }
    }

    private fun selectSessionPlayer() {
        val owner = host ?: return
        val selected = owner.notificationPlayer ?: idle ?: return
        if (delegated !== selected) {
            delegated?.removeListener(notificationListener)
            val previous = sessionPlayer
            delegated = selected
            artwork.select(null)
            session?.setPlayer(decorated(selected))
            previous?.close()
            selected.addListener(notificationListener)
        }
        updateNotification()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? = session

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // The exported service accepts Binder controllers through onConnect. Its explicit
        // notification intents also carry a per-item nonce created with the PendingIntent.
        super.onStartCommand(null, flags, startId)
        val owner = host
        if (owner == null) {
            answerForegroundStart()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        startHandled = true
        if (!foreground && intent?.action == Intent.ACTION_MEDIA_BUTTON) {
            answerForegroundStart()
            lastNotification = null
            updateNotification()
        } else if (owner.hasRetainedPlace) {
            lastNotification = null
            updateNotification()
        }
        if (intent?.action == ACTION_TRANSPORT && intent.getStringExtra(EXTRA_NONCE) == notificationNonce) {
            Transport.entries.firstOrNull { it.name == intent.getStringExtra(EXTRA_TRANSPORT) }?.let(::runTransport)
        }
        return START_NOT_STICKY
    }

    private fun runTransport(action: Transport): Boolean {
        val selected = delegated ?: return false
        if (!commands(selected).contains(action.command)) return false
        return dispatch(selected, action.control)
    }

    /** A foreground start must reach startForeground even when there is no admitted playback. */
    private fun answerForegroundStart() {
        val placeholder = Notification.Builder(this, CHANNEL).setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle("Ferrex").build()
        if (promoteForeground(placeholder)) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            foreground = false
        }
    }

    override fun onUpdateNotification(session: MediaSession, startInForegroundRequired: Boolean) {
        updateNotification()
    }

    private fun ongoing(player: Player?): Boolean = player?.let {
        it.playWhenReady && (it.playbackState == Player.STATE_READY || it.playbackState == Player.STATE_BUFFERING)
    } == true

    private fun transportLabel(action: Transport): String = if (BuildConfig.FLAVOR != "tv") action.label else when (action) {
        Transport.Back -> "Rewind"
        Transport.Forward -> "Fast forward"
        else -> action.label
    }

    private fun platformButtons(state: NotificationState): List<CommandButton> = timeSkips.mapNotNull { action ->
        if (!state.commands.contains(action.command)) return@mapNotNull null
        val back = action == Transport.Back
        val queueCommand = if (back) Transport.Previous.command else Transport.Next.command
        val slot = if (state.commands.contains(queueCommand)) CommandButton.SLOT_OVERFLOW
            else if (back) CommandButton.SLOT_BACK else CommandButton.SLOT_FORWARD
        val icon = if (BuildConfig.FLAVOR == "tv") {
            if (back) CommandButton.ICON_SKIP_BACK else CommandButton.ICON_SKIP_FORWARD
        } else if (back) CommandButton.ICON_SKIP_BACK_15 else CommandButton.ICON_SKIP_FORWARD_30
        CommandButton.Builder(icon)
            .setDisplayName(transportLabel(action))
            .setSlots(slot)
            .setSessionCommand(sessionCommand(action))
            .build()
    }

    private fun legacyButtons(state: NotificationState): List<Transport> {
        val available = Transport.entries.filter { it != Transport.Play && it != Transport.Pause && state.commands.contains(it.command) }
        val toggle = if (state.commands.contains(Player.COMMAND_PLAY_PAUSE)) {
            if (state.wanted) Transport.Pause else Transport.Play
        } else null
        val primary = listOfNotNull(
            available.firstOrNull { it == Transport.Previous || it == Transport.Back },
            toggle,
            available.firstOrNull { it == Transport.Next || it == Transport.Forward },
        )
        return primary + (available - primary.toSet())
    }

    @android.annotation.SuppressLint("NotificationPermission")
    private fun updateNotification() {
        val mediaSession = session ?: return
        val owner = host ?: return
        val selected = owner.notificationPlayer
        artwork.select(if (selected?.currentMediaItem != null) owner.notificationArtwork() else null)
        sessionPlayer?.refreshMetadata()
        val metadata = sessionPlayer?.mediaMetadata
        val current = NotificationState(
            owner.controlGeneration, owner.launchId, metadata?.title?.toString(), metadata?.subtitle?.toString(),
            selected?.playWhenReady == true, selected?.currentMediaItem != null, ongoing(owner.player) || ongoing(selected),
            owner.activeRoute != null || owner.presentationVisit != null, delegated?.let(::commands) ?: Player.Commands.EMPTY,
            owner.remoteControlSelected, owner.captureRemoteNext(owner.controlGeneration), artwork.value,
        )
        val previous = lastNotification
        if (previous == current) return
        lastNotification = current
        val targetChanged = previous == null || previous.generation != current.generation ||
            previous.launch != current.launch || previous.next != current.next
        if (targetChanged) notificationNonce = java.util.UUID.randomUUID().toString()
        nextAction = current.next
        if (targetChanged || previous?.commands != current.commands) {
            val recipients = (mediaSession.connectedControllers + listOfNotNull(mediaSession.mediaNotificationControllerInfo)).distinct()
            val sessionCommands = sessionCommands(current.commands)
            recipients.forEach { mediaSession.setAvailableCommands(it, sessionCommands, current.commands) }
            mediaSession.setMediaButtonPreferences(platformButtons(current))
            controls?.refreshQueueCommands()
        }

        // An active foreground session also spans a pause or an authorized episode handoff.
        // A prepared paused item alone never starts a foreground service.
        val keepForeground = current.playing || foreground && current.localVisit
        val manager = getSystemService(NotificationManager::class.java)
        if (!current.hasItem && !keepForeground) {
            if (foreground) stopForeground(STOP_FOREGROUND_REMOVE)
            foreground = false
            postedNotification = null
            manager.cancel(NOTIFICATION_ID)
            if (owner.hasRetainedPlace && startHandled) stopSelf()
            return
        }
        val buttons = legacyButtons(current)
        val style = Notification.MediaStyle().setMediaSession(mediaSession.platformToken)
        if (buttons.isNotEmpty()) style.setShowActionsInCompactView(*IntArray(minOf(3, buttons.size)) { it })
        val builder = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(current.title ?: "Ferrex")
            .setLargeIcon(current.artwork?.bitmap)
            .setContentText(current.subtitle ?: if (current.remote) "Remote playback controls" else "Playback")
            .setStyle(style)
            .setOnlyAlertOnce(true)
            .setOngoing(keepForeground)
            .setContentIntent(contentIntent)
        buttons.forEach { action ->
            val intent = Intent(this, FerrexPlaybackService::class.java).setAction(ACTION_TRANSPORT)
                .setData(Uri.parse("ferrex-playback://control/$notificationNonce/${action.name}"))
                .putExtra(EXTRA_NONCE, notificationNonce)
                .putExtra(EXTRA_TRANSPORT, action.name)
            val pending = PendingIntent.getService(this, action.ordinal, intent, PendingIntent.FLAG_IMMUTABLE)
            val label = if (action == Transport.Next && current.next != null) when ((current.next.command as CompanionCommand.Next).kind) {
                CompanionNext.Episode -> "Next episode"
                CompanionNext.Item -> "Next item"
                CompanionNext.Turn -> "Next turn"
            } else transportLabel(action)
            builder.addAction(Notification.Action.Builder(Icon.createWithResource(this, action.icon), label, pending).build())
        }
        val notification = builder.build()
        postedNotification = notification
        if (keepForeground && !foreground && previous?.playing != true && promoteForeground(notification)) return
        if (!keepForeground && foreground) {
            stopForeground(STOP_FOREGROUND_DETACH)
            foreground = false
        }
        runCatching { manager.notify(NOTIFICATION_ID, notification) }
    }

    private fun promoteForeground(notification: Notification?): Boolean {
        if (notification == null) return false
        return try {
            startForeground(NOTIFICATION_ID, notification)
            foreground = true
            true
        } catch (denied: IllegalStateException) {
            PlaybackDiagnosticLog.warn("PlaybackService", "foreground_start_denied class=${denied.javaClass.simpleName}")
            false
        } catch (_: SecurityException) {
            PlaybackDiagnosticLog.warn("PlaybackService", "foreground_permission_denied")
            false
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        val owner = host
        owner?.checkpointBackground()
        if (!ongoing(owner?.player) && !ongoing(owner?.notificationPlayer)) stopSelf()
    }

    override fun onDestroy() {
        foreground = false
        artwork.close()
        artworkScope.cancel()
        delegated?.removeListener(notificationListener)
        delegated = null
        nextAction = null
        session?.release()
        sessionPlayer?.close()
        sessionPlayer = null
        controls = null
        session = null
        host?.serviceDetached()
        host = null
        idle?.release()
        idle = null
        super.onDestroy()
    }

    companion object {
        internal const val ACTION_OPEN_PLAYBACK = "com.ferrex.android.playback.OPEN"
        private const val CHANNEL = "ferrex-playback"
        private const val NOTIFICATION_ID = 1001
        private const val ACTION_TRANSPORT = "com.ferrex.android.playback.TRANSPORT"
        private const val EXTRA_NONCE = "notificationNonce"
        private const val EXTRA_TRANSPORT = "transport"
        private val readCommands = listOf(
            Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_GET_METADATA, Player.COMMAND_GET_TIMELINE,
            Player.COMMAND_GET_TRACKS, Player.COMMAND_GET_TEXT, Player.COMMAND_GET_AUDIO_ATTRIBUTES, Player.COMMAND_GET_VOLUME,
        )
        private val writeCommands = listOf(
            Player.COMMAND_PLAY_PAUSE, Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM, Player.COMMAND_SEEK_BACK,
            Player.COMMAND_SEEK_FORWARD, Player.COMMAND_SET_VOLUME, Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS,
        )
        private val queueCommands = listOf(
            Player.COMMAND_SEEK_TO_PREVIOUS, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
            Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
        )
    }
}
