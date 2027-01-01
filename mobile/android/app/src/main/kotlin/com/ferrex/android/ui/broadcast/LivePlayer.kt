package com.ferrex.android.ui.broadcast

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
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.ui.channels.channelFocus
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexFeedbackHost
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive

/**
 * A temporary local player is disposed on exit, account change or leaving the foreground.
 * Publication later uses ordinary shared playback.
 */
@androidx.annotation.OptIn(UnstableApi::class)
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun LivePlayer(
    session: BroadcastTransport.Session,
    ticket: ScreenTicket,
    title: String,
    switch: ((Int) -> Unit)?,
    television: Boolean,
    issue: String?,
    finish: () -> Unit,
    failure: (String) -> Unit,
) {
    val latestFinish by rememberUpdatedState(finish)
    val latestFailure by rememberUpdatedState(failure)
    val latestSwitch by rememberUpdatedState(switch)
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var visible by remember(ticket) { mutableStateOf(true) }
    var lag by remember(ticket) { mutableLongStateOf(0) }
    var problem by remember(ticket) { mutableStateOf<String?>(null) }
    var ended by remember(ticket) { mutableStateOf(false) }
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
                        latestFailure(
                            "The signal stopped or this device cannot play the broadcast. Retry or use compatible mode."
                        )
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
            delay(15_000)
            try {
                val update = session.renew(ticket, player.growingPosition())
                failures = 0
                ended = update.ended
                problem = update.problem
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (++failures >= 3 || !session.current()) {
                    latestFailure(e.liveReason())
                    return@LaunchedEffect
                }
            }
        }
    }
    if (player == null) return
    LaunchedEffect(player) {
        while (isActive) {
            lag = player.secondsBehindLive()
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
        val back = android.view.KeyEvent.KEYCODE_CHANNEL_DOWN
        val next = android.view.KeyEvent.KEYCODE_CHANNEL_UP
        Box(
            Modifier.fillMaxSize().background(Color.Black).onPreviewKeyEvent { event ->
                val code = event.nativeKeyEvent.keyCode
                if (code != back && code != next || latestSwitch == null) false
                else {
                    if (event.type == KeyEventType.KeyUp)
                        latestSwitch?.invoke(if (code == next) 1 else -1)
                    true
                }
            }
        ) {
            val decoderPlayer = player
            key(ticket) {
                AndroidView(
                    modifier = Modifier.fillMaxSize(),
                    factory = { ctx ->
                        PlayerView(ctx).apply {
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
                    onRelease = { it.player = null },
                )
            }
            if (visible || ended) {
                Column(
                    Modifier.fillMaxWidth()
                        .align(Alignment.TopCenter)
                        .background(Color.Black.copy(alpha = .76f))
                        .safeDrawingPadding()
                        .padding(horizontal = 18.dp, vertical = 8.dp)
                ) {
                    Text(title, color = Color.White, maxLines = 1)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text(
                            when {
                                ended ->
                                    if (ticket.start_at_beginning) "Recording finished"
                                    else "Buffered video"
                                lag <= 6 -> "LIVE"
                                else ->
                                    String.format(
                                        Locale.ROOT,
                                        "%d:%02d behind live",
                                        lag / 60,
                                        lag % 60,
                                    )
                            },
                            color = Color.White,
                            modifier = Modifier.padding(vertical = 13.dp),
                        )
                        if (!ended)
                            Button(
                                { player.jumpToLive(ticket) },
                                Modifier.channelFocus(),
                            ) {
                                Text("Jump to live")
                            }
                        if (ticket.start_at_beginning)
                            Button(
                                {
                                    player.seekTo(0L)
                                    player.play()
                                },
                                Modifier.channelFocus(),
                            ) {
                                Text("Beginning")
                            }
                        if (switch != null) {
                            Button({ switch(-1) }, Modifier.channelFocus()) { Text("Channel −") }
                            Button({ switch(1) }, Modifier.channelFocus()) { Text("Channel +") }
                        }
                        Button(finish, Modifier.channelFocus()) { Text("Close") }
                    }
                }
            }
            // The player owns a separate window. Keep controls and focus in
            // place when a channel switch fails but playback continues.
            (issue ?: problem)?.let { message ->
                Box(Modifier.matchParentSize(), propagateMinConstraints = true) {
                    FerrexFeedbackHost(tv = television) {
                        FerrexFeedback("Live TV", message, FeedbackKind.WarningToast,
                            toastAlignment = Alignment.TopCenter)
                    }
                }
            }
        }
    }
}
