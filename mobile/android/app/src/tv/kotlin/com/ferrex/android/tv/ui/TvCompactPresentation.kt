package com.ferrex.android.tv.ui

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.sp
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.tv.ui.foundation.TvControlPresentation
import com.ferrex.android.ui.components.statusTone
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Native TV geometry: edge-to-edge screens, internal gaps, and inward focus decoration. */
internal object TvCompactGeometry {
    val horizontalMargin = 0.dp
    val verticalMargin = 0.dp
    val contentPadding = PaddingValues(horizontal = horizontalMargin, vertical = verticalMargin)
    val controlHeight = 32.dp
    val gridGap = 12.dp
    val gridSideInset = 12.dp
    val pageSideInset = 24.dp
    val pageVerticalInset = 16.dp
    val homeRailStart = 24.dp
    val homeRailEnd = 16.dp
    val homeRailPadding = PaddingValues(start = homeRailStart, end = homeRailEnd)
    val homeLabelPadding = PaddingValues(start = homeRailStart, end = pageSideInset)
    val homeHeadingGap = 4.dp
    val homeShelfGap = 8.dp
    val focusGutter = 0.dp
    val focusViewportInset = 0.dp
    val artShape = RoundedCornerShape(4.dp)
    const val posterColumns = 10
    const val wideColumns = 4
    const val continueColumns = 3
    const val directoryPreviewColumns = 2
    val directoryWidth = 260.dp
    val directoryGap = 28.dp
    val wideBackdropHeight = 112.dp
    val continueWidth = 200.dp
}

/** Optional authored QA receipt; layout size is distinct from minimum accessibility hit bounds. */
internal data class TvCompactControlLayout(val sizePixels: IntSize, val boundsPixels: Rect)
internal val LocalTvCompactControlBoundsObserver =
    staticCompositionLocalOf<((String, TvCompactControlLayout?) -> Unit)?> { null }

internal enum class TvCompactTextRole(val size: Int, val lineHeight: Int, val weight: FontWeight) {
    Heading(18, 24, FontWeight.SemiBold),
    Section(16, 22, FontWeight.SemiBold),
    CardTitle(12, 16, FontWeight(550)),
    ContinueTitle(13, 18, FontWeight(550)),
    WideTitle(14, 18, FontWeight.SemiBold),
    Body(11, 16, FontWeight.Normal),
    Metadata(10, 15, FontWeight.Normal),
    Control(12, 16, FontWeight.Normal),
}

@Composable
internal fun tvCompactTextStyle(role: TvCompactTextRole): TextStyle {
    val size = role.flooredSp(LocalTvUiScale.current)
    return MaterialTheme.typography.bodySmall.copy(
        fontSize = size.sp,
        lineHeight = role.flooredLineSp(LocalTvUiScale.current).sp,
        fontWeight = role.weight,
    )
}

/** The authored size, raised when the app draws smaller ([tvUiScale] < 1) so the drawn text keeps the role's floor. */
internal fun TvCompactTextRole.flooredSp(uiScale: Float): Float = maxOf(size.toFloat(), floorSp / uiScale)

internal fun TvCompactTextRole.flooredLineSp(uiScale: Float): Float = flooredSp(uiScale) * lineHeight / size

/** A role's style at the Home row scale: the size shrinks with the rows choice down to the role's floor. */
@Composable
internal fun tvRowTextStyle(metrics: TvRowMetrics, role: TvCompactTextRole): TextStyle =
    tvCompactTextStyle(role).copy(fontSize = metrics.textSp(role).sp, lineHeight = metrics.lineSp(role).sp)

/** Exact physical pixels from [TvRowMetrics] as Dp in the current density. */
@Composable
internal fun Int.tvPx(): Dp = with(LocalDensity.current) { this@tvPx.toDp() }

/** Keep the authored density when a complete year/runtime fits at the actual native text size. */
@Composable
internal fun tvPosterColumns(
    availableWidth: Dp,
    maximum: Int = tvScaledColumnCap(TvCompactGeometry.posterColumns, LocalTvUiScale.current),
): Int {
    val measurer = rememberTextMeasurer()
    val metadata = measurer.measure("2000 • 180 min", tvCompactTextStyle(TvCompactTextRole.Metadata), softWrap = false)
    val minimumWidth = maxOf(76.dp, with(LocalDensity.current) { metadata.size.width.toDp() })
    val gap = TvCompactGeometry.gridGap
    val inset = (TvCompactGeometry.focusGutter + TvCompactGeometry.focusViewportInset) * 2
    return ((availableWidth - inset + gap) / (minimumWidth + gap)).toInt().coerceIn(1, maximum)
}

@Composable
internal fun tvWideColumns(
    availableWidth: Dp,
    maximum: Int = tvScaledColumnCap(TvCompactGeometry.wideColumns, LocalTvUiScale.current),
): Int {
    val sample = rememberTextMeasurer().measure(
        "Wide artwork", tvCompactTextStyle(TvCompactTextRole.WideTitle), softWrap = false,
    )
    // The title sits beside a 44dp poster, a 10dp gap, and 20dp of card padding.
    val minimumWidth = maxOf(192.dp, with(LocalDensity.current) { sample.size.width.toDp() } + 74.dp)
    val gap = TvCompactGeometry.gridGap
    return ((availableWidth + gap) / (minimumWidth + gap)).toInt().coerceIn(1, maximum)
}

@Composable
internal fun TvCompactText(
    text: String,
    role: TvCompactTextRole = TvCompactTextRole.Body,
    modifier: Modifier = Modifier,
    maxLines: Int = Int.MAX_VALUE,
    color: Color? = null,
    minLines: Int = 1,
) {
    Text(
        text = text,
        modifier = modifier,
        style = tvCompactTextStyle(role),
        color = color ?: if (role == TvCompactTextRole.Metadata || role == TvCompactTextRole.Body) {
            ModernBrowseTheme.Muted
        } else ModernBrowseTheme.Text,
        maxLines = maxLines,
        minLines = minLines,
        overflow = TextOverflow.Ellipsis,
    )
}

@Composable
internal fun TvCompactText(
    text: androidx.compose.ui.text.AnnotatedString,
    role: TvCompactTextRole = TvCompactTextRole.Body,
    modifier: Modifier = Modifier,
    maxLines: Int = Int.MAX_VALUE,
    color: Color? = null,
    minLines: Int = 1,
) {
    Text(
        text = text,
        modifier = modifier,
        style = tvCompactTextStyle(role),
        color = color ?: if (role == TvCompactTextRole.Metadata || role == TvCompactTextRole.Body) {
            ModernBrowseTheme.Muted
        } else ModernBrowseTheme.Text,
        maxLines = maxLines,
        minLines = minLines,
        overflow = TextOverflow.Ellipsis,
    )
}

/** Keeps the shared activation, accessibility and focus service; only this leaf's geometry differs. */
@Composable
internal fun TvCompactButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    role: TvActionRole = TvActionRole.Cache,
    focusRequester: FocusRequester? = null,
    contentDescription: String = label,
    testTag: String? = null,
    onFocused: () -> Unit = {},
    selected: Boolean = false,
    containerColor: Color? = null,
    contentColor: Color? = null,
    containerShape: Shape? = null,
    presentation: TvControlPresentation = TvControlPresentation.Compact,
    content: @Composable RowScope.() -> Unit = { TvCompactText(label, TvCompactTextRole.Control, maxLines = 1, color = LocalContentColor.current) },
) {
    val observer = LocalTvCompactControlBoundsObserver.current
    val currentObserver = rememberUpdatedState(observer)
    val measurement = if (observer != null && testTag != null) {
        DisposableEffect(testTag) {
            onDispose { currentObserver.value?.invoke(testTag, null) }
        }
        Modifier.onGloballyPositioned {
            currentObserver.value?.invoke(testTag, TvCompactControlLayout(it.size, it.boundsInWindow()))
        }
    } else Modifier
    TvFocusableSurface(
        onClick = onClick,
        semanticLabel = contentDescription,
        modifier = modifier.then(measurement),
        enabled = enabled,
        style = role.toFocusableStyle(),
        tone = role.sharedActionRole.statusTone(),
        focusRequester = focusRequester,
        minHeight = TvCompactGeometry.controlHeight,
        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 6.dp),
        testTag = testTag,
        onFocused = onFocused,
        presentation = presentation,
        selected = selected,
        containerColor = containerColor,
        contentColor = contentColor,
        containerShape = containerShape,
        content = content,
    )
}
