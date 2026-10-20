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

/** Measured editing budget, including the existing labelled field and both layers of stage padding. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun phoneSearchNeedsCompactEditing(availableWidth: Dp, availableHeight: Dp): Boolean {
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
        line + maxOf(padding.calculateTopPadding(), label / 2) + padding.calculateBottomPadding()) + label / 2
    val stage = FerrexStageDensityFamily.forViewport(
        TheaterPlateViewport.fromLogicalSize(availableWidth.value, availableHeight.value.coerceAtLeast(0f)))
    val normalEditingHeight = field + stage.tokens().outerPaddingVertical * 2 + PhoneSearchListVerticalPadding * 2
    return WindowInsets.isImeVisible && availableHeight < normalEditingHeight
}
