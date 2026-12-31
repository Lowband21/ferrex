package com.ferrex.android.ui.broadcast

import android.os.SystemClock
import android.view.FocusFinder
import android.view.View
import android.view.WindowManager
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.ui.PlayerView
import androidx.media3.ui.R as Media3R
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.ui.channels.ChannelKeepButton
import com.ferrex.android.ui.channels.channelFocus
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexFeedbackHost
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive

/**
 * Media3 and the Compose header are separate focus trees. Let the seek bar and the settings
 * controls navigate within Media3 before leaving at the top.
 */
@androidx.annotation.OptIn(UnstableApi::class)
internal class LiveVideoView(context: android.content.Context) : PlayerView(context) {
    var enterHeader: (() -> Unit)? = null

    override fun dispatchKeyEvent(event: android.view.KeyEvent): Boolean {
        val enter = enterHeader
        if (
            event.action == android.view.KeyEvent.ACTION_DOWN &&
                event.keyCode == android.view.KeyEvent.KEYCODE_DPAD_UP &&
                enter != null &&
                isControllerFullyVisible
        ) {
            val focused = findFocus()
            val atTop =
                focused == null ||
                    focused === this ||
                    findViewById<View>(Media3R.id.exo_center_controls)?.hasFocus() == true ||
                    FocusFinder.getInstance().findNextFocus(this, focused, View.FOCUS_UP) == null
            if (atTop) {
                enter()
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }

    fun focusTransport(): Boolean {
        showController()
        return findViewById<View>(Media3R.id.exo_play_pause)?.requestFocus() == true ||
            requestFocus()
    }
}

/**
 * A temporary local player is disposed on exit, account change or leaving the foreground.
 * Publication later uses ordinary shared playback.
 */
@androidx.annotation.OptIn(UnstableApi::class)
@Composable
internal fun LivePlayer(
    session: BroadcastTransport.Session,
    ticket: ScreenTicket,
    title: String,
    switch: ((Int) -> Unit)?,
    television: Boolean,
    issue: String?,
    dismissIssue: () -> Unit,
    consumeNotice: () -> Unit,
    tuning: String?,
    busy: Boolean,
    notice: String?,
    command: (RecordingDraft) -> Unit,
    finish: () -> Unit,
    failure: (String) -> Unit,
) {
    val latestFinish by rememberUpdatedState(finish)
    val latestConsume by rememberUpdatedState(consumeNotice)
    val latestFailure by rememberUpdatedState(failure)
    val latestSwitch by rememberUpdatedState(switch)
    val latestTuning by rememberUpdatedState(tuning)
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    // A channel change may close the old stream just before the replacement
    // arrives. Keep a decoder error only if the viewer stays on this ticket.
    var decoderProblem by remember(ticket) { mutableStateOf<String?>(null) }
    LaunchedEffect(ticket, tuning, decoderProblem) {
        if (tuning == null) decoderProblem?.let { latestFailure(it) }
    }
    var visible by remember(ticket) { mutableStateOf(true) }
    var lag by remember(ticket) { mutableLongStateOf(0) }
    var problem by remember(ticket) { mutableStateOf<String?>(null) }
    var ended by remember(ticket) { mutableStateOf(false) }
    var signal by remember(ticket) { mutableStateOf<Signal?>(null) }
    var received by remember(ticket) { mutableLongStateOf(0L) }
    var at by remember(ticket) { mutableStateOf<Long?>(null) }
    var liveAiring by remember(ticket) { mutableStateOf<AirTime?>(null) }
    var confirm by remember(ticket) { mutableStateOf(false) }
    var expected by remember(ticket) { mutableStateOf<AirTime?>(null) }
    var changed by remember(ticket) { mutableStateOf(false) }
    LaunchedEffect(tuning) {
        if (tuning != null) confirm = false
    }
    LaunchedEffect(changed) {
        if (changed) {
            delay(6500)
            changed = false
        }
    }
    var capture by remember(ticket) { mutableStateOf<RecordingDraft?>(null) }
    var submitting by remember(ticket) { mutableStateOf(false) }
    var controlsFocused by remember(ticket) { mutableStateOf(false) }
    var feedback by remember(ticket) { mutableStateOf<String?>(null) }
    LaunchedEffect(ticket, notice) {
        feedback = notice
        if (notice != null) {
            capture = null
            submitting = false
            delay(6500)
            feedback = null
            latestConsume()
        }
    }
    val player =
        remember(ticket) {
            val decoder = runCatching { session.decoder(ticket) }.getOrNull()
            decoder?.let {
                ExoPlayer.Builder(context)
                    .setSeekBackIncrementMs(15_000)
                    .setSeekForwardIncrementMs(15_000)
                    .build()
                    .apply {
                        setAudioAttributes(androidx.media3.common.AudioAttributes.DEFAULT, true)
                        setHandleAudioBecomingNoisy(true)
                        openBroadcast(it, ticket)
                    }
            }
        }
    DisposableEffect(player, lifecycle, ticket) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                player?.pause()
                latestFinish()
            }
        }
        val listener =
            object : Player.Listener {
                override fun onPlayerError(error: PlaybackException) {
                    if (error.errorCode == PlaybackException.ERROR_CODE_BEHIND_LIVE_WINDOW) {
                        player?.seekToDefaultPosition()
                        player?.prepare()
                        problem = "The oldest buffered video expired. Returned to live."
                    } else
                        decoderProblem =
                            "The signal stopped or this device cannot play the broadcast. Retry or use compatible mode."
                }

                override fun onPlaybackStateChanged(playbackState: Int) {
                    if (playbackState == Player.STATE_ENDED) {
                        if (ticket.start_at_beginning) latestFinish()
                        else {
                            ended = true
                            problem =
                                "This live stream ended. Choose another channel or replay the buffer."
                        }
                    }
                }
            }
        lifecycle.addObserver(observer)
        player?.addListener(listener)
        player?.prepare()
        player?.play()
        onDispose {
            lifecycle.removeObserver(observer)
            player?.removeListener(listener)
            val played = player?.growingPosition()
            player?.release()
            session.close(ticket, played)
        }
    }
    LaunchedEffect(ticket) {
        if (player == null) {
            latestFailure("The connection to the server has changed.")
            return@LaunchedEffect
        }
        var failures = 0
        while (isActive) {
            try {
                val update = session.renew(ticket, player.growingPosition())
                failures = 0
                received = SystemClock.elapsedRealtime()
                signal = update
                if (update.air?.own_recording == true) capture = null
                if (
                    update.ended ||
                        update.air?.can_record != true ||
                        update.air.own_recording != false
                )
                    confirm = false
                ended = update.ended
                problem = update.problem
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // A successful channel change retires the old ticket before the new
                // player is installed. Do not dismiss the incoming player with it.
                if (
                    latestTuning != null &&
                        session.current() &&
                        (e as? BroadcastFailure)?.status in setOf(404, 410)
                ) {
                    delay(500)
                    continue
                }
                if (
                    ++failures >= 3 ||
                        !session.current() ||
                        (e as? BroadcastFailure)?.status in setOf(401, 403, 404, 410)
                ) {
                    latestFailure(e.liveReason())
                    return@LaunchedEffect
                }
            }
            delay(if (failures > 0) 3000L else 15_000L)
        }
    }
    if (player == null) return
    LaunchedEffect(player) {
        while (isActive) {
            lag = player.secondsBehindLive()
            val elapsed = (SystemClock.elapsedRealtime() - received).coerceAtLeast(0)
            at = signal?.playhead(player.presentationMs(), lag, elapsed)
            liveAiring = signal?.air?.let { it.playing(it.now + elapsed / 1000) }
            delay(500)
        }
    }
    Dialog(
        onDismissRequest = finish,
        properties =
            DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        val window = (LocalView.current.parent as? DialogWindowProvider)?.window
        DisposableEffect(window) {
            window?.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            onDispose { window?.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) }
        }
        // A held remote key repeats down events and sends only one up event.
        // Keep the preview readable as it moves through a long lineup.
        var lastStep by remember { mutableLongStateOf(0L) }
        val back = android.view.KeyEvent.KEYCODE_CHANNEL_DOWN
        val next = android.view.KeyEvent.KEYCODE_CHANNEL_UP
        Box(
            Modifier.fillMaxSize().background(Color.Black).onPreviewKeyEvent { event ->
                val code = event.nativeKeyEvent.keyCode
                if (code != back && code != next || latestSwitch == null) false
                else {
                    val key = event.nativeKeyEvent
                    if (
                        event.type == KeyEventType.KeyDown &&
                            (key.repeatCount == 0 || key.eventTime - lastStep >= 120L)
                    ) {
                        lastStep = key.eventTime
                        latestSwitch?.invoke(if (code == next) 1 else -1)
                    }
                    true
                }
            }
        ) {
            var video by remember(ticket) { mutableStateOf<LiveVideoView?>(null) }
            val decoderPlayer = player
            key(ticket) {
                AndroidView(
                    modifier = Modifier.fillMaxSize(),
                    factory = { ctx ->
                        LiveVideoView(ctx).apply {
                            video = this
                            this.player = decoderPlayer
                            useController = true
                            setShowSubtitleButton(true)
                            setShowNextButton(false)
                            setShowPreviousButton(false)
                            setControllerVisibilityListener(
                                PlayerView.ControllerVisibilityListener {
                                    visible = it == View.VISIBLE
                                }
                            )
                            isFocusable = true
                            requestFocus()
                        }
                    },
                    onRelease = {
                        it.enterHeader = null
                        it.player = null
                        if (video === it) video = null
                    },
                )
            }
            val air = signal?.air
            val canRecord =
                tuning == null &&
                    air != null &&
                    air.can_record &&
                    air.own_recording == false &&
                    !ticket.start_at_beginning &&
                    !ended
            if (
                visible ||
                    controlsFocused ||
                    tuning != null ||
                    confirm ||
                    changed ||
                    feedback != null ||
                    ended
            ) {
                LiveBanner(
                    info =
                        LiveReadout(
                            title = title,
                            air = air,
                            at = at,
                            liveAiring = liveAiring,
                            lag = lag,
                            ended = ended,
                            growing = ticket.start_at_beginning,
                            tuning = tuning,
                            message =
                                if (changed)
                                    "The listing changed. Choose Record now to review the new programme."
                                else feedback,
                        ),
                    busy = busy,
                    recordEnabled = !busy && feedback == null,
                    retry = capture != null && capture?.expectedAiring == liveAiring,
                    jump = { player.jumpToLive(ticket) },
                    beginning = {
                        player.seekTo(0L)
                        player.play()
                    },
                    switch = switch,
                    record =
                        if (canRecord) {
                            {
                                expected =
                                    air.playing(
                                        air.now +
                                            (SystemClock.elapsedRealtime() - received)
                                                .coerceAtLeast(0) / 1000
                                    )
                                changed = false
                                confirm = true
                            }
                        } else null,
                    dismiss = finish,
                    onFocus = { controlsFocused = it },
                    video = video,
                    modifier = Modifier.align(Alignment.TopCenter),
                )
            }
            // A transient renewal failure is silent. A failed recording keeps its
            // retry action. Channel warnings do not bring back hidden controls.
            // Keep the review button clear of the close button in the header.
            (issue ?: problem)?.let { message ->
                Box(
                    Modifier.matchParentSize().padding(end = if (television) 80.dp else 56.dp),
                    propagateMinConstraints = true,
                ) {
                    FerrexFeedbackHost(tv = television) {
                        if (issue != null && submitting) {
                            FerrexFeedback(
                                "Couldn’t start recording",
                                issue,
                                onDismiss = {
                                    submitting = false
                                    dismissIssue()
                                },
                            )
                        } else {
                            FerrexFeedback(
                                "Live TV",
                                message,
                                FeedbackKind.WarningToast,
                                toastAlignment = Alignment.TopCenter,
                            )
                        }
                    }
                }
            }
            if (confirm && canRecord) {
                val onAir = expected
                AlertDialog(
                    onDismissRequest = { confirm = false },
                    title = { Text("Record " + (onAir?.label ?: air.station) + "?") },
                    text = {
                        Text(
                            if (onAir == null)
                                "Recording starts live and continues for one hour without a listing."
                            else
                                "Recording starts live and runs until " +
                                    endTime(onAir.start, onAir.end, onAir.end_inferred) +
                                    ". Earlier buffered video won’t be saved."
                        )
                    },
                    confirmButton = {
                        Button(
                            accept@{
                                val liveTime =
                                    air.now +
                                        (SystemClock.elapsedRealtime() - received).coerceAtLeast(
                                            0
                                        ) / 1000
                                if (air.playing(liveTime) != expected) {
                                    changed = true
                                    confirm = false
                                    return@accept
                                }
                                val d =
                                    capture?.takeIf { it.expectedAiring == onAir }
                                        ?: RecordingDraft(
                                            "",
                                            air.channel,
                                            air.station,
                                            "now",
                                            false,
                                            expectedAiring = onAir,
                                        )
                                capture = d
                                submitting = true
                                confirm = false
                                command(d)
                            },
                            modifier = Modifier.channelFocus(),
                            enabled = !busy,
                        ) {
                            Text("Start recording")
                        }
                    },
                    dismissButton = {
                        ChannelKeepButton("Cancel") { confirm = false }
                    },
                )
            }
        }
    }
}
