package com.ferrex.android.tv.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.tv.ui.channels.TvChannelPlayerPresentation
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlin.math.sqrt

/** Rendering only: the existing overlay owns visibility, remote input, attachment and every effect. */
@Composable
internal fun TvCompactPlayerControls(positionMs: Long, durationMs: Long, isPlaying: Boolean,
    audioSummary: String, subtitleSummary: String, safeFocus: FocusRequester,
    onBack: () -> Unit, onSeekBack: () -> Unit, onPlayPause: () -> Unit, onSeekForward: () -> Unit,
    onAudio: () -> Unit, onSubtitle: () -> Unit, channelNext: TvChannelPlayerPresentation? = null,
    modifier: Modifier = Modifier, queue: com.ferrex.presentation.core.Queue? = null,
    onPrevious: () -> Unit = {}, onNext: () -> Unit = {}, onQueue: () -> Unit = {}, bufferedPositionMs: Long = positionMs,
    onDevices: (() -> Unit)? = null, partyOpen: Boolean = false, inParty: Boolean = false,
    onQuality: (() -> Unit)? = null, onDetails: (() -> Unit)? = null, onStory: (() -> Unit)? = null,
    onExchange: (() -> Unit)? = null, choices: String = "Quality") {

    ModernBrowseTypography {
        // Allow room for Devices alongside quality, diagnostics and the
        // queue even at the largest TV scale. Each button keeps a full cell.
        val enlarged = LocalTvUiScale.current > 1.2f
        val gap = if (enlarged) 4 else 8
        val extras = listOfNotNull(onDevices, onQuality, onDetails, onStory, onExchange).size
        val navigation = if (queue != null) 2 else if (channelNext != null) 1 else 0
        val dividers = if (navigation > 0) 2 else 1
        val count = 7 + extras + navigation
        val rowWidth = (58 * count + 11 * dividers + (count + dividers - 1) * gap).dp
        Column(modifier.fillMaxWidth().height(92.dp).background(Brush.verticalGradient(
            listOf(Color.Transparent, ModernBrowseTheme.Canvas.copy(alpha = 0xD6 / 255f), ModernBrowseTheme.Canvas.copy(alpha = 0xED / 255f)))).padding(horizontal = if (enlarged) 20.dp else 48.dp),
            horizontalAlignment = Alignment.CenterHorizontally) {
            Spacer(Modifier.height(7.dp))
            val progress = if (durationMs > 0) (positionMs.toFloat() / durationMs).coerceIn(0f, 1f) else 0f
            Box(Modifier.fillMaxWidth().height(2.dp).background(Color.White.copy(alpha = .33f))) {
                val buffered = if (durationMs > 0) (bufferedPositionMs.toFloat() / durationMs).coerceIn(0f, 1f) else 0f
                Box(Modifier.fillMaxWidth(buffered).fillMaxHeight().background(Color.White.copy(alpha = .48f)))
                Box(Modifier.fillMaxWidth(progress).fillMaxHeight().background(ModernBrowseTheme.Progress))
            }
            Row(Modifier.fillMaxWidth().height(17.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                PlayerTime(playerTime(positionMs))
                PlayerTime(if (durationMs > 0) playerTime(durationMs) else "—:—")
            }
            Row(Modifier.width(rowWidth).height(58.dp), horizontalArrangement = Arrangement.spacedBy(gap.dp), verticalAlignment = Alignment.CenterVertically) {
                PlayerIconControl("back", "Back", onBack)
                PlayerIconControl("previous", queue?.previousLabel ?: "Previous episode", onPrevious, enabled = queue?.canPrevious == true)
                if (onExchange != null) PlayerIconControl("exchange", "Replay exchange · CC", onExchange)
                PlayerIconControl("backward", "Seek back 10 seconds", onSeekBack, seekSeconds = 10)
                PlayerIconControl(if (isPlaying) "pause" else "play", if (isPlaying) "Pause playback" else "Play playback", onPlayPause, safeFocus)
                PlayerIconControl("forward", "Seek forward 30 seconds", onSeekForward, seekSeconds = 30)
                PlayerDivider()
                PlayerIconControl("audio", "Audio track picker. Current audio: $audioSummary", onAudio)
                PlayerIconControl("subtitle", "Subtitle track picker. Current subtitles: $subtitleSummary", onSubtitle)
                if (onQuality != null) PlayerIconControl("quality", choices, onQuality)
                if (onDetails != null) PlayerIconControl("status", "About this playback", onDetails)
                if (onStory != null) PlayerIconControl("story", "Story replays", onStory)
                if (onDevices != null) {
                    val requester = remember { FocusRequester() }
                    var restore by remember { mutableStateOf(false) }
                    PlayerIconControl("devices", if (inParty) "Devices and watch party" else "Playback devices", {
                        restore = true
                        onDevices()
                    }, requester)
                    androidx.compose.runtime.LaunchedEffect(partyOpen) {
                        if (restore && !partyOpen) {
                            androidx.compose.runtime.withFrameNanos { }
                            requester.requestFocus()
                            restore = false
                        }
                    }
                }
                if (queue != null) {
                    PlayerDivider()
                    PlayerIconControl("next", queue.nextLabel, onNext, enabled = queue.canNext)
                    PlayerIconControl("queue", queue.upNextLabel, onQueue)
                } else channelNext?.let { next ->
                    PlayerDivider()
                    PlayerIconControl("next", next.nextLabel, next.next, enabled = next.nextEnabled)
                }
            }
        }
    }
}

@Composable
private fun PlayerTime(text: String) = androidx.compose.material3.Text(text,
    style = androidx.compose.material3.MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp), color = ModernBrowseTheme.Text.copy(alpha = 0xCF / 255f), maxLines = 1)

@Composable
private fun PlayerDivider() = Box(Modifier.padding(horizontal = 5.dp).width(1.dp).height(18.dp).background(ModernBrowseTheme.Text.copy(alpha = 0x33 / 255f)))

@Composable
private fun RowScope.PlayerIconControl(glyph: String, label: String, onClick: () -> Unit,
    focus: FocusRequester? = null, seekSeconds: Int? = null, enabled: Boolean = true) {
    var focused by remember { mutableStateOf(false) }
    Box(Modifier.weight(1f).height(58.dp), contentAlignment = Alignment.Center) {
        TvCompactButton(label, onClick, modifier = Modifier.fillMaxSize().onFocusChanged { focused = it.isFocused }, enabled = enabled,
            focusRequester = focus, contentDescription = label, testTag = "tv-player:$glyph",
            onFocused = { focused = true }, containerColor = Color.Transparent) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                if (seekSeconds != null || glyph == "exchange") {
                    PlayerSeekGlyph(seekSeconds?.toString() ?: "CC", forward = glyph == "forward", enabled = enabled)
                } else {
                    PlayerGlyph(glyph, enabled)
                }
            }
        }
        if (focused && enabled) Box(Modifier.offset(y = (-43).dp).wrapContentSize(unbounded = true).widthIn(max = 280.dp).background(ModernBrowseTheme.Canvas.copy(alpha = 0xE8 / 255f)).padding(horizontal = 6.dp, vertical = 3.dp)) {
            TvCompactText(label, TvCompactTextRole.Control, maxLines = 1, color = ModernBrowseTheme.Text)
        }
    }
}

@Composable
private fun PlayerSeekGlyph(label: String, forward: Boolean, enabled: Boolean) {
    val color = ModernBrowseTheme.Text.copy(alpha = if (enabled) 1f else .4f)
    // Keep the digits sized to the ring. The focus label uses normal text scaling.
    val digitSize = with(LocalDensity.current) { 11.dp.toSp() }
    val digits = rememberTextMeasurer().measure(
        text = label,
        style = androidx.compose.material3.MaterialTheme.typography.bodySmall.copy(
            fontSize = digitSize,
            lineHeight = digitSize,
            letterSpacing = 0.sp,
            fontWeight = FontWeight.SemiBold,
        ),
        maxLines = 1,
    )
    Canvas(Modifier.size(28.dp)) {
        val unit = size.width / 24f
        val radius = 9f * unit
        val diagonal = radius / sqrt(2f)
        val tip = center - Offset(diagonal, diagonal)
        val wing = 3.5f * unit
        val stroke = Stroke(width = 1.8f * unit, cap = StrokeCap.Round, join = StrokeJoin.Round)
        scale(scaleX = if (forward) -1f else 1f, scaleY = 1f) {
            drawArc(
                color = color,
                startAngle = 225f,
                sweepAngle = 290f,
                useCenter = false,
                topLeft = center - Offset(radius, radius),
                size = Size(2 * radius, 2 * radius),
                style = stroke,
            )
            drawPath(
                path = Path().apply {
                    moveTo(tip.x, tip.y - wing)
                    lineTo(tip.x, tip.y)
                    lineTo(tip.x + wing, tip.y)
                },
                color = color,
                style = stroke,
            )
        }
        drawText(
            textLayoutResult = digits,
            color = color,
            topLeft = center - Offset(digits.size.width / 2f, digits.size.height / 2f),
        )
    }
}

@Composable
private fun PlayerGlyph(kind: String, enabled: Boolean) {
    if (kind in listOf("devices", "quality", "status", "story")) {
        com.ferrex.android.ui.components.BrowseIcon(kind, size = 24.dp)
        return
    }
    Canvas(Modifier.size(24.dp)) {
        val c = ModernBrowseTheme.Text.copy(alpha = if (enabled) 1f else .4f)
        val scale = size.width / 24f
        fun point(x: Float, y: Float) = Offset(x * scale, y * scale)
        fun line(x: Float, y: Float, x2: Float, y2: Float) = drawLine(c, point(x,y), point(x2,y2), 2f * scale)
        fun triangle() = drawPath(Path().apply { moveTo(6f*scale,5f*scale);lineTo(16f*scale,12f*scale);lineTo(6f*scale,19f*scale);close() },c,style=Stroke(2f*scale))
        when (kind) {
            "back" -> { line(19f,12f,5f,12f);line(5f,12f,12f,5f);line(5f,12f,12f,19f) }
            "pause" -> { line(8f,5f,8f,19f);line(16f,5f,16f,19f) }
            "play" -> triangle()
            "next" -> { triangle();line(19f,5f,19f,19f) }
            "previous" -> {
                drawPath(Path().apply { moveTo(18f*scale,5f*scale);lineTo(8f*scale,12f*scale);lineTo(18f*scale,19f*scale);close() },c,style=Stroke(2f*scale))
                line(5f,5f,5f,19f)
            }
            "queue" -> { line(3f,5f,21f,5f);line(3f,11f,21f,11f);line(3f,17f,15f,17f) }
            "subtitle" -> { drawRect(c,point(3f,5f),Size(18f*scale,14f*scale),style=Stroke(2f*scale));line(6f,10f,11f,10f);line(13f,10f,18f,10f);line(6f,14f,9f,14f);line(11f,14f,18f,14f) }
            "audio" -> {
                drawPath(Path().apply {moveTo(3f*scale,9f*scale);lineTo(7f*scale,9f*scale);lineTo(12f*scale,5f*scale);lineTo(12f*scale,19f*scale);lineTo(7f*scale,15f*scale);lineTo(3f*scale,15f*scale);close()},c,style=Stroke(2f*scale))
                drawArc(c,-55f,110f,false,point(10f,4f),Size(10f*scale,16f*scale),style=Stroke(2f*scale))
                drawArc(c,-55f,110f,false,point(11f,1f),Size(12f*scale,22f*scale),style=Stroke(2f*scale))
            }
        }
    }
}

private fun playerTime(ms: Long): String {
    val total = ms.coerceAtLeast(0) / 1000
    return if (total >= 3600) "%d:%02d:%02d".format(total/3600,total/60%60,total%60)
        else "%d:%02d".format(total/60,total%60)
}
