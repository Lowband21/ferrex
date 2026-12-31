@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player.cut

import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.view.PixelCopy
import android.view.SurfaceView
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.ui.PlayerView
import com.ferrex.android.core.playback.ChannelExecutionContext
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.cut.FrameSource
import com.ferrex.android.core.playback.cut.MomentSampler
import com.ferrex.android.core.playback.cut.PlaybackCut
import com.ferrex.android.core.playback.cut.RunningFilm
import com.ferrex.android.core.playback.cut.copiesTruly
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import kotlin.coroutines.resume
import kotlin.coroutines.suspendCoroutine
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** The frame that the surface of a player shows, straight from the surface. */
internal class SurfaceFrames(private val view: () -> SurfaceView?) : FrameSource {
    private val answers = Handler(Looper.getMainLooper())

    override suspend fun copy(into: Bitmap): Boolean {
        val surface = withContext(Dispatchers.Main.immediate) { view()?.holder?.surface?.takeIf { it.isValid } } ?: return false
        // Nobody may take [into] back while the system still draws in it, so this waits for the answer in any case.
        return suspendCoroutine { waiter ->
            try { PixelCopy.request(surface, null, into, { waiter.resume(it == PixelCopy.SUCCESS) }, answers) }
            catch (_: IllegalArgumentException) { waiter.resume(false) } // It went away just now.
        }
    }
}

/**
 * What runs, for the pictures of it. The surface shows the whole frame, whatever part of it fits the screen. A film that
 * stands still for a while goes on where it was, and nobody has missed anything.
 */
private fun PlaybackSessionHost.running(launch: Long, large: Boolean): RunningFilm? {
    val player = player ?: return null
    if (launchId != launch || remoteControlSelected || cut.covers || !ordinaryRenderingObserved ||
        player.playbackState != Player.STATE_READY && player.playbackState != Player.STATE_BUFFERING) return null
    val size = player.videoSize
    val aspect = if (size.width > 0 && size.height > 0) size.width * size.pixelWidthHeightRatio / size.height else 0f
    return RunningFilm(player.currentPosition, player.duration, player.playbackParameters.speed, aspect.takeIf { it in .4f..4f } ?: (16f / 9),
        copies = large && player.isPlaying && aspect in .4f..4f && !sharedPlayback() && copiesTruly((player as? ExoPlayer)?.videoFormat?.colorInfo),
        file = playingFile)
}

/**
 * Tells the cut that somebody looks at this player, and collects a few pictures of what they see. A picture in a corner
 * counts as watched, but is too small to be worth one.
 */
@Composable
internal fun WatchForCut(host: PlaybackSessionHost, launch: Long, attachment: Long?, pinned: Boolean, view: () -> PlayerView?) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val frames = remember(host) { SurfaceFrames { view()?.videoSurfaceView as? SurfaceView } }
    fun here() = attachment?.let(host::attached) == true
    DisposableEffect(host, lifecycle, attachment, pinned) {
        val release = host.cut.watch({ !pinned && here() && lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) }, frames)
        onDispose(release)
    }
    LaunchedEffect(host, lifecycle, launch, attachment, pinned) {
        if (host.launchId != launch || host.context is ChannelExecutionContext || host.activeRoute?.channelOccurrence != null) return@LaunchedEffect
        MomentSampler(host.cut.sitting(launch), frames,
            film = {
                val seen = here() && lifecycle.currentState.isAtLeast(if (pinned) Lifecycle.State.STARTED else Lifecycle.State.RESUMED)
                if (seen) host.running(launch, large = !pinned) else null
            },
            creditsAtMs = { host.activeRoute?.let(host::episodeSequence)?.markers?.lastOrNull { it.kind == "ending" }?.startMs },
        ).run()
    }
}

/** What the camera takes away, and the bars of the system where they stay: on a screen that two apps share. */
@Composable
internal fun cutInsets(tv: Boolean): CutInsets {
    if (tv) return CutInsets.None
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val taken = WindowInsets.displayCutout.union(WindowInsets.systemBars)
    return with(density) {
        CutInsets(taken.getLeft(this, direction).toDp().value, taken.getTop(this).toDp().value,
            taken.getRight(this, direction).toDp().value, taken.getBottom(this).toDp().value)
    }
}

/** Whether the held episode shows on the surface it plays on. */
internal val PlaybackCut.holdsSurface get() = covers && heldAtMs != null && ending?.moments?.isNotEmpty() == true

/**
 * The player's own surface: the whole screen, or beside the picture of what was. It is never made anew in between, so the
 * frame that somebody left is the frame that they come back to.
 */
@Composable
internal fun Modifier.cutSurface(cut: PlaybackCut, insets: CutInsets): Modifier {
    val aside by animateFloatAsState(if (cut.holdsSurface) 1f else 0f, tween(CUT_MOVE_MS, easing = CutEasing), label = "cut")
    val picture = cut.ending?.moments?.lastOrNull()?.picture
    val aspect = picture?.let { it.width.toFloat() / it.height } ?: (16f / 9)
    return layout { measurable, constraints ->
        val width = constraints.maxWidth
        val height = constraints.maxHeight
        val part = aside
        val to = if (part == 0f) null else
            cutPlan(width / density, height / density, aspect, fontScale, insets).held.pixels(density)
        fun between(whole: Int, small: Int) = (whole + (small - whole) * part).roundToInt()
        val left = to?.let { between(0, it.left) } ?: 0
        val top = to?.let { between(0, it.top) } ?: 0
        val placed = measurable.measure(Constraints.fixed(to?.let { between(width, it.width) } ?: width, to?.let { between(height, it.height) } ?: height))
        layout(width, height) { placed.place(left, top) }
    }
}

/** Whether what plays is about to end, or its credits have begun. */
@Composable
internal fun nearEnd(host: PlaybackSessionHost, player: Player, asked: Boolean): Boolean {
    var near by remember(player) { mutableStateOf(false) }
    LaunchedEffect(host, player, asked) {
        while (asked) {
            val credits = host.activeRoute?.let(host::episodeSequence)?.markers?.lastOrNull { it.kind == "ending" }?.startMs
            val at = player.currentPosition
            near = player.duration > 0 && (player.duration - at <= NEAR_END_MS || credits != null && at >= credits)
            delay(500)
        }
    }
    return near && asked
}

private const val NEAR_END_MS = 300_000L

/** What a cut offers over the film. [chip] is null where it has nothing to say. */
internal enum class CutChip { Back, Stop }

@Composable
internal fun cutChip(cut: PlaybackCut, host: PlaybackSessionHost, player: Player, controlsVisible: Boolean, focused: Boolean = false): CutChip? {
    val near = nearEnd(host, player, controlsVisible)
    return when {
        cut.canGoBack && cut.offered -> CutChip.Back
        // Whoever is near the end of an episode thinks of the next one, and not of the one before.
        controlsVisible && near && cut.canStopHere -> CutChip.Stop
        cut.canGoBack && (controlsVisible || focused) -> CutChip.Back
        else -> null
    }
}

/** One quiet button over the film: back to the end of the last episode, or no further than this one. */
@Composable
internal fun CutChipButton(chip: CutChip, cut: PlaybackCut, modifier: Modifier = Modifier, press: () -> Unit) {
    val ending = cut.ending
    var lit by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(13.dp)
    val style = TextStyle(fontFamily = T.FontFamily, fontSize = 15.sp, fontWeight = FontWeight(550), color = T.Text)
    val frame = modifier.onFocusChanged { lit = it.isFocused }.clip(shape).background(T.Canvas.copy(alpha = .93f))
        .border(if (lit) 2.dp else 1.dp, if (lit) CutTone else Color.White.copy(alpha = .18f), shape)
    when (chip) {
        CutChip.Back -> {
            val said = remember(ending) { ending?.let(::CutWords) } ?: return
            Row(frame.heightIn(min = 54.dp).widthIn(max = 380.dp).testTag("cut:back").clickable(role = Role.Button, onClick = press)
                .semantics(mergeDescendants = true) { contentDescription = "${said.back}. ${said.pause}" }
                .padding(9.dp), horizontalArrangement = Arrangement.spacedBy(11.dp), verticalAlignment = Alignment.CenterVertically) {
                BrowseIcon("previous", size = 18.dp, tint = CutTone)
                ending?.moments?.lastOrNull()?.let {
                    Image(it.picture.asImageBitmap(), null, Modifier.size(76.dp, 43.dp).clip(RoundedCornerShape(6.dp)), contentScale = ContentScale.Crop)
                }
                Column(Modifier.clearAndSetSemantics { }.padding(end = 7.dp)) {
                    Text(said.back, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(said.pause, style = style.copy(fontSize = 12.sp, fontWeight = FontWeight(440), color = T.Muted), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        CutChip.Stop -> Row(frame.heightIn(min = 48.dp).testTag("cut:stop").clickable(role = Role.Checkbox, onClick = press)
            .semantics(mergeDescendants = true) { toggleableState = if (cut.stopsHere) ToggleableState.On else ToggleableState.Off }
            .padding(horizontal = 15.dp, vertical = 9.dp), horizontalArrangement = Arrangement.spacedBy(9.dp), verticalAlignment = Alignment.CenterVertically) {
            if (cut.stopsHere) BrowseIcon("check", size = 16.dp, tint = CutTone)
            Text("Stop after this episode", style = style, maxLines = 1)
        }
    }
}

internal fun PlaybackCut.press(chip: CutChip) { if (chip == CutChip.Back) goBack() else stopHere(!stopsHere) }
