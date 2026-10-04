package com.ferrex.android.ui.theme

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color

/**
 * Bounded native token seam. Only the debug preview host installs values, in its own Android
 * process. Production activities retain null overrides and the existing platform defaults.
 */
internal data class FerrexDesignPreviewValues(
    val colors: Map<String, Color> = emptyMap(),
    val dimensions: Map<String, Float> = emptyMap(),
    val durationsMs: Map<String, Int> = emptyMap(),
)

internal object FerrexDesignPreviewTokens {
    var values by mutableStateOf<FerrexDesignPreviewValues?>(null)

    fun color(name: String, fallback: Color): Color = values?.colors?.get(name) ?: fallback
    fun dimension(name: String, fallback: Float): Float = values?.dimensions?.get(name) ?: fallback
    fun duration(name: String, fallback: Int): Int = values?.durationsMs?.get(name) ?: fallback
}
