@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Bundle
import android.os.Looper
import android.view.KeyEvent
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.CommandButton
import androidx.media3.session.MediaSession
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaLibraryService.MediaLibrarySession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionCommands
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import com.ferrex.android.BuildConfig
import com.ferrex.android.core.companion.CompanionCommand
import com.ferrex.android.core.companion.CompanionDisplayedCommand
import com.ferrex.android.core.companion.CompanionNext
import com.ferrex.android.core.diagnostics.FerrexDiagnosticsApplication
import com.ferrex.android.core.di.AndroidConnectedPlaybackRoot
import com.ferrex.android.core.playback.FencedPlaybackPlayer
import com.ferrex.android.core.playback.PlaybackArtwork
import com.ferrex.android.core.playback.PlaybackArtworkController
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.playback.PlaybackDiagnosticLog
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.tellMoreThanLoading
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.SettableFuture
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel

/** The only Android MediaSession host. Local playback remains owned while remote controls are selected. */
class FerrexPlaybackService : MediaLibraryService() {
    private var host: PlaybackSessionHost? = null
    private var session: MediaLibrarySession? = null
    private var root: AndroidConnectedPlaybackRoot? = null
    private var resumeToken: Any? = null
    private var resumeItem: MediaItem? = null
    private var resumeArmed = false
    private data class CarChoice(val library: CarLibrary, val item: MediaItem)
    private var offered: CarChoice? = null
    private var armed: CarChoice? = null
    private var pausedRelease: Job? = null
    private var idle: ExoPlayer? = null
    private var delegated: Player? = null
    private var sessionPlayer: ArtworkSessionPlayer? = null
    private var controls: FencedPlaybackPlayer? = null
    private var contentIntent: PendingIntent? = null
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val artwork = PlaybackArtworkController(serviceScope) { updateNotification() }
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
        override fun onEvents(player: Player, events: Player.Events) { if (events.tellMoreThanLoading()) updateNotification() }
    }

    override fun onCreate() {
        super.onCreate()
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW))
        root = (application as? FerrexDiagnosticsApplication)?.playbackDependencies()?.connectedPlayback()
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
        session = MediaLibrarySession.Builder(this, decorated(empty), libraryCallback)
            .apply { contentIntent?.let(::setSessionActivity) }
            .setBitmapLoader(ArtworkSessionBitmapLoader { activeArtwork() })
            .build().also(::addSession)
        MusicOutput.changed = { selectSessionPlayer() }
        owner.onLocalPlayerChanged = { selectSessionPlayer() }
        owner.onPlaybackChanged = { updateNotification() }
        selectSessionPlayer()
        owner.serviceAttached()
    }

    private fun systemBrowser(info: MediaSession.ControllerInfo): Boolean =
        info.isTrusted && packageManager.checkSignatures("android", info.packageName) == PackageManager.SIGNATURE_MATCH

    private fun trustedResume(session: MediaSession, info: MediaSession.ControllerInfo): Boolean =
        info.packageName == packageName || systemBrowser(info) || session.isMediaNotificationController(info)

    private fun carLibrary(): CarLibrary? {
        val audio = MusicOutput.selected() as? MusicSession ?: return null
        if (BuildConfig.FLAVOR == "tv" || delegated !== audio.player || host?.activeRoute != null) return null
        return audio.carLibrary()
    }

    private fun carBrowser(info: MediaSession.ControllerInfo): CarLibrary? {
        if (!info.isTrusted || session?.isAutoCompanionController(info) != true) return null
        return carLibrary()
    }

    private val libraryCallback = object : MediaLibrarySession.Callback {
        @Suppress("DEPRECATION")
        override fun onMediaButtonEvent(
            session: MediaSession, controllerInfo: MediaSession.ControllerInfo, intent: Intent,
        ): Boolean {
            val owner = host ?: return false
            val story = owner.activeStory
            if (story == null && owner.cut.replay == null || intent.action != Intent.ACTION_MEDIA_BUTTON) return false
            val key = intent.getParcelableExtra<KeyEvent>(Intent.EXTRA_KEY_EVENT) ?: return false
            return story?.mediaKey(key) ?: owner.cut.mediaKey(key)
        }

        override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
            if (controller.packageName != packageName && !controller.isTrusted) return MediaSession.ConnectionResult.reject()
            val commands = session.player.availableCommands
            return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                .setAvailableSessionCommands(sessionCommands(commands, controller))
                .setAvailablePlayerCommands(commands)
                .build()
        }

        @Suppress("DEPRECATION")
        override fun onPlayerCommandRequest(session: MediaSession, controller: MediaSession.ControllerInfo, playerCommand: Int): Int {
            if (delegated === idle && playerCommand == Player.COMMAND_PLAY_PAUSE && !trustedResume(session, controller)) {
                return SessionError.ERROR_PERMISSION_DENIED
            }
            if (playerCommand == Player.COMMAND_SET_MEDIA_ITEM && carBrowser(controller) == null)
                return SessionError.ERROR_PERMISSION_DENIED
            return if (session.player.isCommandAvailable(playerCommand)) SessionResult.RESULT_SUCCESS else SessionError.ERROR_INVALID_STATE
        }

        override fun onCustomCommand(
            session: MediaSession, controller: MediaSession.ControllerInfo, customCommand: SessionCommand, args: Bundle,
        ): ListenableFuture<SessionResult> {
            val action = timeSkips.firstOrNull { customCommand == sessionCommand(it) }
            val accepted = action != null && runTransport(action)
            return Futures.immediateFuture(SessionResult(
                if (accepted) SessionResult.RESULT_SUCCESS else SessionError.ERROR_INVALID_STATE))
        }

        override fun onGetLibraryRoot(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> {
            carBrowser(browser)?.let { library ->
                return Futures.immediateFuture(LibraryResult.ofItem(library.root(), params))
            }
            if (params?.isRecent != true || !systemBrowser(browser)) {
                return Futures.immediateFuture(LibraryResult.ofError(SessionError.ERROR_PERMISSION_DENIED))
            }
            val metadata = MediaMetadata.Builder().setTitle("Recent playback").setIsBrowsable(true).setIsPlayable(false).build()
            val item = MediaItem.Builder().setMediaId(RECENT_ROOT).setMediaMetadata(metadata).build()
            return Futures.immediateFuture(LibraryResult.ofItem(item, params))
        }

        override fun onGetChildren(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, parentId: String,
            page: Int, pageSize: Int, params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> {
            carBrowser(browser)?.let { library ->
                val result = SettableFuture.create<LibraryResult<ImmutableList<MediaItem>>>()
                val job = serviceScope.launch {
                    try {
                        val items = library.children(parentId, page, pageSize)
                        if (library === carBrowser(browser)) result.set(LibraryResult.ofItemList(items, params))
                        else result.set(LibraryResult.ofError(SessionError.ERROR_PERMISSION_DENIED))
                    } catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { result.set(LibraryResult.ofError(SessionError.ERROR_BAD_VALUE)) }
                }
                job.invokeOnCompletion { if (it != null) result.cancel(false) }
                return result
            }
            if (parentId != RECENT_ROOT || !systemBrowser(browser)) {
                return Futures.immediateFuture(LibraryResult.ofError(SessionError.ERROR_PERMISSION_DENIED))
            }
            val result = SettableFuture.create<LibraryResult<ImmutableList<MediaItem>>>()
            val job = serviceScope.launch {
                val place = if (page == 0) root?.recentForSystem() else null
                val route = place?.playbackRoute()
                val items = if (place != null && route != null) {
                    val icon = Uri.parse("android.resource://$packageName/${com.ferrex.android.R.drawable.ic_launcher_foreground}")
                    val metadata = MediaMetadata.Builder()
                        .setTitle(place.title ?: "Continue watching")
                        .setSubtitle(place.subtitle ?: "Ferrex")
                        .setArtworkUri(icon)
                        .setIsBrowsable(false)
                        .setIsPlayable(true)
                        .apply {
                            place.durationMs?.takeIf { it > 0 }?.let { duration ->
                                val progress = (place.positionMs.toDouble() / duration).coerceIn(0.0, 1.0)
                                setExtras(Bundle().apply {
                                    putInt(MediaConstants.EXTRAS_KEY_COMPLETION_STATUS, when (progress) {
                                        0.0 -> MediaConstants.EXTRAS_VALUE_COMPLETION_STATUS_NOT_PLAYED
                                        1.0 -> MediaConstants.EXTRAS_VALUE_COMPLETION_STATUS_FULLY_PLAYED
                                        else -> MediaConstants.EXTRAS_VALUE_COMPLETION_STATUS_PARTIALLY_PLAYED
                                    })
                                    putDouble(MediaConstants.EXTRAS_KEY_COMPLETION_PERCENTAGE, progress)
                                })
                            }
                        }
                        .build()
                    listOf(MediaItem.Builder().setMediaId(route.logicalMediaId).setMediaMetadata(metadata).build())
                } else emptyList()
                result.set(LibraryResult.ofItemList(items, params))
            }
            job.invokeOnCompletion { if (it != null) result.cancel(false) }
            return result
        }

        override fun onSetMediaItems(
            mediaSession: MediaSession, controller: MediaSession.ControllerInfo,
            mediaItems: List<MediaItem>, startIndex: Int, startPositionMs: Long,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            val car = carBrowser(controller)
            val id = mediaItems.singleOrNull()?.mediaId
            if (car == null || id == null)
                return Futures.immediateFailedFuture(SecurityException("Music unavailable"))
            val result = SettableFuture.create<MediaSession.MediaItemsWithStartPosition>()
            val job = serviceScope.launch {
                try {
                    val item = car.resolve(id)
                    if (item == null || car !== carBrowser(controller) || result.isCancelled) {
                        result.setException(IllegalStateException("Selection expired"))
                    } else {
                        // Never accept controller-provided URLs, metadata, offsets or playlists.
                        offered = CarChoice(car, item)
                        result.set(MediaSession.MediaItemsWithStartPosition(listOf(item), 0, 0))
                    }
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { result.setException(IllegalStateException("Selection expired")) }
            }
            job.invokeOnCompletion { if (it != null) result.cancel(false) }
            return result
        }

        override fun onPlaybackResumption(
            mediaSession: MediaSession, controller: MediaSession.ControllerInfo,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            if (!trustedResume(mediaSession, controller) || !canResume() || resumeToken != null) {
                return Futures.immediateFailedFuture(IllegalStateException("There is no available local playback to resume"))
            }
            // Media3 supplies this exact in-memory item back to the idle adapter before Play.
            // The ordinary owner will resolve the saved position and prepare the actual stream.
            val item = MediaItem.Builder().setMediaId(RECENT_ROOT).build()
            resumeItem = item
            resumeArmed = false
            return Futures.immediateFuture(MediaSession.MediaItemsWithStartPosition(listOf(item), 0, 0))
        }
    }

    private fun canResume(): Boolean {
        val owner = host ?: return false
        return root != null && MusicOutput.selected() == null && delegated === idle && !owner.remoteControlSelected &&
            (owner.activeRoute == null || owner.hasRetainedPlace)
    }

    private val timeSkips = listOf(Transport.Back, Transport.Forward)

    private fun sessionCommand(action: Transport) =
        SessionCommand("com.ferrex.android.playback.${action.name}.$notificationNonce", Bundle.EMPTY)

    private fun sessionCommands(commands: Player.Commands, controller: MediaSession.ControllerInfo): SessionCommands = SessionCommands.Builder().apply {
        if (systemBrowser(controller) || carBrowser(controller) != null) {
            add(SessionCommand.COMMAND_CODE_LIBRARY_GET_LIBRARY_ROOT)
            add(SessionCommand.COMMAND_CODE_LIBRARY_GET_CHILDREN)
        }
        timeSkips.filter { commands.contains(it.command) }.forEach { add(sessionCommand(it)) }
    }.build()

    private fun music(player: Player) = MusicOutput.selected()?.takeIf {
        it.player === player && host?.activeRoute == null && it.current()
    }

    private fun canPause(player: Player) = music(player)?.controlAllowed() == true ||
        host?.let { it.notificationPlayer === player && it.notificationPauseCurrent } == true

    private fun commands(player: Player): Player.Commands {
        val owner = host
        val current = owner != null && owner.notificationPlayer === player && owner.notificationControlsCurrent
        val builder = Player.Commands.Builder()
        readCommands.filter(player::isCommandAvailable).forEach { builder.add(it) }
        music(player)?.let { output ->
            if (output.controlAllowed()) {
                writeCommands.filter(player::isCommandAvailable).forEach { builder.add(it) }
                if (carLibrary() != null) builder.add(Player.COMMAND_SET_MEDIA_ITEM)
                if (output.canStep(true)) builder.add(Player.COMMAND_SEEK_TO_PREVIOUS)
                    .add(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM)
                if (output.canStep(false)) builder.add(Player.COMMAND_SEEK_TO_NEXT)
                    .add(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
            }
            return builder.build()
        }
        if (player === idle && canResume()) {
            builder.add(Player.COMMAND_SET_MEDIA_ITEM).add(Player.COMMAND_PREPARE).add(Player.COMMAND_PLAY_PAUSE)
        }
        if (current && owner != null) {
            val queue = if (owner.remoteControlSelected) null else owner.screenPlayer
            val controls = if (owner.activeRoute?.channelOccurrence != null && queue != null) queue else player
            writeCommands.filter(controls::isCommandAvailable).forEach { builder.add(it) }
            queueCommands.filter { queue?.isCommandAvailable(it) == true }.forEach { builder.add(it) }
            if (owner.remoteControlSelected && owner.captureRemoteNext(owner.controlGeneration) != null) {
                builder.add(Player.COMMAND_SEEK_TO_NEXT).add(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
            }
        } else if (canPause(player) && player.isCommandAvailable(Player.COMMAND_PLAY_PAUSE)
            && (owner?.activeRoute?.channelOccurrence == null || owner.screenPlayer?.isCommandAvailable(Player.COMMAND_PLAY_PAUSE) == true)) {
            builder.add(Player.COMMAND_PLAY_PAUSE)
        }
        return builder.build()
    }

    private fun dispatch(expected: Player, control: PlaybackControl, displayedNext: CompanionDisplayedCommand? = nextAction): Boolean {
        val owner = host ?: return false
        music(expected)?.let { output ->
            if (control == PlaybackControl.SetPlaying(true) && !foreground &&
                !promoteForeground(postedNotification) && !owner.uiVisible) return false
            return output.command(control)
        }
        val generation = owner.controlGeneration
        val launch = owner.launchId
        fun same() = owner.notificationPlayer === expected && owner.controlGeneration == generation && owner.launchId == launch
        fun current() = same() && (if (control is PlaybackControl.SetPlaying) owner.notificationPauseCurrent else owner.notificationControlsCurrent)
        if (!current()) return false
        owner.activeStory?.let { return it.mediaControl(control) }
        owner.cut.mediaControl(control)?.let { return it }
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
        // Another title may have to wait for a server that is away. What plays can stop for it meanwhile, or end.
        val steers = control == PlaybackControl.Next || control == PlaybackControl.Previous
        return owner.dispatchControl(control, stillCurrent = { if (steers) same() else current() })
    }

    private fun activeArtwork(): PlaybackArtwork? {
        val owner = MusicOutput.selected() ?: return artwork.value
        return if (owner.current() && owner.player === delegated) owner.art.image.value else null
    }

    private fun decorated(player: Player): ArtworkSessionPlayer {
        require(player.applicationLooper == Looper.getMainLooper()) { "All session delegates must use the main looper" }
        val guarded = object : FencedPlaybackPlayer(
            player,
            canControl = { music(player)?.controlAllowed() == true ||
                host?.notificationPlayer === player && host?.notificationControlsCurrent == true },
            canPause = { canPause(player) },
            dispatch = { dispatch(player, it) },
            replay = { host?.takeIf { it.player === player && it.notificationPlayer === player }
                ?.requestReplay(expectedPlayer = player) == true },
            queueEnabled = {
                val command = if (it == PlaybackControl.Next) Transport.Next.command else Transport.Previous.command
                commands(player).contains(command)
            },
        ) {
            override fun getAvailableCommands() = commands(player)

            override fun setMediaItem(mediaItem: MediaItem, startPositionMs: Long) {
                if (player === idle && canResume() && mediaItem === resumeItem) resumeArmed = true
                armed = offered?.takeIf {
                    it.item === mediaItem && it.library === carLibrary() && delegated === player
                }
                offered = null
            }

            override fun play() {
                val choice = armed
                armed = null
                if (choice != null && delegated === player &&
                    choice.library === session?.controllerForCurrentRequest?.let(::carBrowser)) {
                    choice.library.play(choice.item.mediaId)
                } else if (player !== idle) {
                    super.play()
                } else if (resumeArmed && canResume()) {
                    resumeArmed = false
                    resumeItem = null
                    startResume()
                }
            }
        }
        controls = guarded
        return ArtworkSessionPlayer(guarded, { activeArtwork()?.encoded }, {
            host?.takeIf { it.notificationPlayer === player && !it.remoteControlSelected }?.notificationDisplay?.invoke()
        }).also { sessionPlayer = it }
    }

    private fun selectSessionPlayer() {
        if (offered?.library !== carLibrary()) offered = null
        if (armed?.library !== carLibrary()) armed = null
        val owner = host ?: return
        val listening = MusicOutput.selected()
        if (listening != null && owner.activeRoute != null) {
            MusicOutput.stop(listening)
            return
        }
        val selected = listening?.player ?: owner.notificationPlayer ?: idle ?: return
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

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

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
        if (intent != null && FerrexMediaButtonReceiver.forwarded(intent) && root != null) {
            when {
                resumeToken != null -> Unit
                canResume() -> startResume()
                !foreground -> {
                    if (promoteForeground(postedNotification ?: placeholder("Ferrex"))) runTransport(Transport.Play)
                }
                else -> runTransport(Transport.Play)
            }
            return START_NOT_STICKY
        }
        if (!foreground && intent?.action == Intent.ACTION_MEDIA_BUTTON) {
            answerForegroundStart()
            lastNotification = null
            updateNotification()
        } else if (owner.hasRetainedPlace && root == null) {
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

    private fun startResume() {
        val connected = root ?: return
        val owner = host ?: return
        if (!canResume() || resumeToken != null) return
        val token = Any()
        val generation = owner.controlGeneration
        if (!promoteForeground(placeholder("Resuming playback"))) {
            stopSelf()
            return
        }
        resumeToken = token
        val service = Intent(this, FerrexPlaybackService::class.java)
        val started = try { startService(service) != null } catch (_: IllegalStateException) { false }
        catch (_: SecurityException) { false }
        if (!started) {
            resumeToken = null
            retireFailedResume()
            return
        }
        serviceScope.launch {
            val resumed = try {
                connected.ordinaryPlayback.resumeForSystem {
                    resumeToken === token && owner.controlGeneration == generation && !owner.remoteControlSelected
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                PlaybackDiagnosticLog.warn("PlaybackService", "resume_failed class=${failure.javaClass.simpleName}")
                false
            } finally {
                if (resumeToken === token) resumeToken = null
            }
            if (!resumed) retireFailedResume()
            lastNotification = null
            updateNotification()
        }
    }

    private fun retireFailedResume() {
        val owner = host ?: return
        if (ongoing(owner.player) || ongoing(owner.notificationPlayer) || owner.activeRoute != null && !owner.hasRetainedPlace) return
        stopForeground(STOP_FOREGROUND_REMOVE)
        foreground = false
        stopSelf()
    }

    private fun placeholder(title: String): Notification = Notification.Builder(this, CHANNEL)
        .setSmallIcon(android.R.drawable.ic_media_play)
        .setContentTitle(title)
        .setContentIntent(contentIntent)
        .setOnlyAlertOnce(true)
        .apply { session?.let { setStyle(Notification.MediaStyle().setMediaSession(it.platformToken)) } }
        .build()

    /** A foreground start must reach startForeground even when there is no admitted playback. */
    private fun answerForegroundStart() {
        if (promoteForeground(placeholder("Ferrex"))) {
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
        val music = MusicOutput.selected()
        if (music != null && owner.activeRoute != null) {
            MusicOutput.stop(music)
            return
        }
        val selected = music?.player ?: owner.notificationPlayer
        artwork.select(if (music == null && selected?.currentMediaItem != null) owner.notificationArtwork() else null)
        sessionPlayer?.refreshMetadata()
        val metadata = sessionPlayer?.mediaMetadata
        val current = NotificationState(
            music?.let { -it.generation } ?: owner.controlGeneration, owner.launchId,
            metadata?.title?.toString(), metadata?.subtitle?.toString(),
            selected?.playWhenReady == true, selected?.currentMediaItem != null, ongoing(owner.player) || ongoing(selected),
            // Pictures of what has ended need no service. The device may sleep over them.
            music != null || owner.activeRoute != null || owner.presentationVisit != null && !owner.cut.resting,
            delegated?.let(::commands) ?: Player.Commands.EMPTY,
            music == null && owner.remoteControlSelected,
            if (music == null) owner.captureRemoteNext(owner.controlGeneration) else null, activeArtwork(),
        )
        schedulePausedRelease(owner, current)
        val previous = lastNotification
        if (previous == current) return
        lastNotification = current
        val targetChanged = previous == null || previous.generation != current.generation ||
            previous.launch != current.launch || previous.next != current.next
        if (targetChanged) notificationNonce = java.util.UUID.randomUUID().toString()
        nextAction = current.next
        if (targetChanged || previous?.commands != current.commands) {
            val recipients = (mediaSession.connectedControllers + listOfNotNull(mediaSession.mediaNotificationControllerInfo)).distinct()
            recipients.forEach { mediaSession.setAvailableCommands(it, sessionCommands(current.commands, it), current.commands) }
            mediaSession.setMediaButtonPreferences(platformButtons(current))
            controls?.refreshQueueCommands()
        }

        // An active foreground session also spans a pause or an authorized episode handoff.
        // A prepared paused item alone never starts a foreground service.
        val keepForeground = current.playing || foreground &&
            (music != null || current.localVisit && !owner.hasRetainedPlace || resumeToken != null)
        val manager = getSystemService(NotificationManager::class.java)
        if (!current.hasItem && !keepForeground) {
            if (foreground) stopForeground(STOP_FOREGROUND_REMOVE)
            foreground = false
            postedNotification = null
            manager.cancel(NOTIFICATION_ID)
            if (owner.hasRetainedPlace && startHandled && root == null) stopSelf()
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

    private fun schedulePausedRelease(owner: PlaybackSessionHost, state: NotificationState) {
        if (state.playing || resumeToken != null || (!foreground && (owner.uiVisible || !state.hasItem))) {
            pausedRelease?.cancel()
            pausedRelease = null
            return
        }
        if (pausedRelease != null) return
        pausedRelease = serviceScope.launch {
            delay(PAUSED_GRACE_MS)
            pausedRelease = null
            if (ongoing(owner.player) || ongoing(owner.notificationPlayer) ||
                ongoing(MusicOutput.selected()?.player) || resumeToken != null) return@launch
            if (!owner.uiVisible) MusicOutput.stop()
            owner.checkpointBackground()
            stopForeground(if (owner.uiVisible) STOP_FOREGROUND_DETACH else STOP_FOREGROUND_REMOVE)
            foreground = false
            if (!owner.uiVisible) {
                owner.releasePausedResources()
                stopSelf()
            } else {
                lastNotification = null
                updateNotification()
            }
        }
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
        if (resumeToken == null && !ongoing(owner?.player) && !ongoing(owner?.notificationPlayer) && !ongoing(MusicOutput.selected()?.player)) {
            MusicOutput.stop()
            owner?.releasePausedResources()
            stopSelf()
        }
    }

    override fun onDestroy() {
        MusicOutput.changed = null
        foreground = false
        artwork.close()
        serviceScope.cancel()
        delegated?.removeListener(notificationListener)
        delegated = null
        nextAction = null
        root = null
        resumeToken = null
        resumeItem = null
        session?.release()
        sessionPlayer?.close()
        sessionPlayer = null
        controls = null
        session = null
        MusicOutput.stop()
        host?.serviceDetached()
        host = null
        idle?.release()
        idle = null
        super.onDestroy()
    }

    companion object {
        internal const val ACTION_OPEN_PLAYBACK = "com.ferrex.android.playback.OPEN"
        private const val CHANNEL = "ferrex-playback"
        private const val RECENT_ROOT = "ferrex.recent"
        private const val PAUSED_GRACE_MS = 600_000L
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
