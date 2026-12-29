package com.ferrex.android.tv.ui

import com.ferrex.android.ui.components.FerrexFeedbackHost
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import androidx.compose.ui.Alignment
import androidx.compose.ui.unit.IntOffset
import kotlin.math.roundToInt

/**
 * The signed-in TV app follows the Rows on Home choice. The rows the owner calibrated on the 77"
 * (3) draw everything at its authored size; other choices scale it with Home's own text scale,
 * so N=2 is about 34% larger and N=4 about 12% smaller. Home sizes itself from [tvRowMetrics] in
 * whole pixels and runs at the display's density ([TvUnscaled]).
 */
internal fun tvUiScale(rows: Int): Float =
    TvRowDensity.of(rows).scale / TvRowDensity.of(TvUiScaleReferenceRows).scale

/** The rows choice at which the app keeps its authored size (owner, 2026-12-04). */
internal const val TvUiScaleReferenceRows = 3

/** The app's scale under [TvUiScaled]; 1 outside it and under [TvUnscaled]. */
internal val LocalTvUiScale = compositionLocalOf { 1f }

/** The display's own density while [TvUiScaled] overrides [LocalDensity]; null outside it. */
internal val LocalTvBaseDensity = staticCompositionLocalOf<Density?> { null }

/** Draws [content] at [tvUiScale] for [rows]: dp and sp grow or shrink together, the font scale is kept. */
@Composable
internal fun TvUiScaled(rows: Int, content: @Composable () -> Unit) {
    val base = LocalTvBaseDensity.current ?: LocalDensity.current
    val scale = tvUiScale(rows)
    CompositionLocalProvider(
        LocalTvBaseDensity provides base,
        LocalTvUiScale provides scale,
        LocalDensity provides Density(base.density * scale, base.fontScale),
        content = content,
    )
}

/** Restores the display's density, for surfaces that size themselves from the rows choice (Home). */
@Composable
internal fun TvUnscaled(content: @Composable () -> Unit) {
    val base = LocalTvBaseDensity.current
    if (base == null) content() else CompositionLocalProvider(
        LocalDensity provides base,
        LocalTvUiScale provides 1f,
        content = content,
    )
}

/**
 * A dialog at the app's scale. Each dialog window re-provides [LocalDensity] from its own view, which
 * drops [TvUiScaled]; this carries the caller's density, scale and base into the window.
 */
@Composable
internal fun TvScaledDialog(
    onDismissRequest: () -> Unit,
    properties: DialogProperties = DialogProperties(),
    content: @Composable () -> Unit,
) {
    val carry = rememberTvScaleCarry()
    Dialog(onDismissRequest = onDismissRequest, properties = properties) {
        carry { FerrexFeedbackHost(tv = true, content = content) }
    }
}

/** A popup at the app's scale; see [TvScaledDialog]. */
@Composable
internal fun TvScaledPopup(
    alignment: Alignment = Alignment.TopStart,
    offset: IntOffset = IntOffset(0, 0),
    onDismissRequest: (() -> Unit)? = null,
    properties: PopupProperties = PopupProperties(),
    content: @Composable () -> Unit,
) {
    val carry = rememberTvScaleCarry()
    Popup(alignment = alignment, offset = offset, onDismissRequest = onDismissRequest, properties = properties) { carry(content) }
}

@Composable
private fun rememberTvScaleCarry(): @Composable (@Composable () -> Unit) -> Unit {
    val density = LocalDensity.current
    val scale = LocalTvUiScale.current
    val base = LocalTvBaseDensity.current
    return { content ->
        CompositionLocalProvider(
            LocalDensity provides density,
            LocalTvUiScale provides scale,
            LocalTvBaseDensity provides base,
            content = content,
        )
    }
}

/**
 * A column cap authored at the reference size, scaled so the cap keeps its physical width: fewer
 * columns when the app draws larger, more when it draws smaller.
 */
internal fun tvScaledColumnCap(authored: Int, scale: Float): Int = (authored / scale).roundToInt().coerceAtLeast(1)
