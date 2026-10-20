package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.tokens
import com.ferrex.android.ui.theme.ModernBrowseTheme

internal val PhoneSearchListVerticalPadding = 12.dp
internal val PhoneDiscoveryRefinementPadding = 12.dp

/** Measured editing budget, including the existing labelled field and both layers of stage padding. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun phoneSearchNeedsCompactEditing(availableWidth: Dp, availableHeight: Dp): Boolean {
    return WindowInsets.isImeVisible && availableHeight < phoneSearchEditorBudget(availableWidth, availableHeight)
}

/** A refinement keeps its editing space when IME dismissal restores the shell header. */
@Composable
internal fun phoneDiscoveryNeedsCompactRefinement(availableWidth: Dp, availableHeight: Dp): Boolean =
    availableHeight < phoneSearchEditorBudget(availableWidth, availableHeight, refinement = true)

/** Keep all instruction text; its native multiline editor scrolls within the measured visible lines. */
@Composable
internal fun phoneDiscoveryVisibleLines(viewportHeight: Int): Int {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val line = measurer.measure("Ag", MaterialTheme.typography.bodyLarge.copy(fontFamily = ModernBrowseTheme.FontFamily)).size.height.coerceAtLeast(1)
    val padding = OutlinedTextFieldDefaults.contentPadding()
    val verticalPadding = with(density) { (padding.calculateTopPadding() + padding.calculateBottomPadding()).roundToPx() }
    return ((viewportHeight - verticalPadding) / line).coerceAtLeast(1)
}

@Composable
private fun phoneSearchEditorBudget(availableWidth: Dp, availableHeight: Dp, refinement: Boolean = false): Dp {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val typography = MaterialTheme.typography
    val line = with(density) {
        measurer.measure("Ag", typography.bodyLarge.copy(fontFamily = ModernBrowseTheme.FontFamily)).size.height.toDp()
    }
    val label = with(density) {
        measurer.measure("Search", typography.bodySmall.copy(fontFamily = ModernBrowseTheme.FontFamily)).size.height.toDp()
    }
    val padding = OutlinedTextFieldDefaults.contentPadding()
    val field = maxOf(OutlinedTextFieldDefaults.MinHeight,
        line * (if (refinement) 2 else 1) + maxOf(padding.calculateTopPadding(), label / 2) + padding.calculateBottomPadding()) + label / 2
    val stage = FerrexStageDensityFamily.forViewport(
        TheaterPlateViewport.fromLogicalSize(availableWidth.value, availableHeight.value.coerceAtLeast(0f)))
    // Material3 1.3.1 uses 4dp above its supporting-text line.
    val supporting = if (refinement) label + 4.dp + PhoneDiscoveryRefinementPadding * 2 else 0.dp
    return field + supporting + stage.tokens().outerPaddingVertical * 2 + PhoneSearchListVerticalPadding * 2
}
