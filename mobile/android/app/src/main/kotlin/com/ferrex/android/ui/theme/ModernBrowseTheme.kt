package com.ferrex.android.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.ExperimentalTextApi
import com.ferrex.android.R

/** Shared approved Inter/teal identity; copper is reserved for explicit playback actions. */
@OptIn(ExperimentalTextApi::class)
object ModernBrowseTheme {
    // The resource-font overload without variationSettings registers labels only.
    // Set the actual variable-font axis instead of relying on weight synthesis.
    private fun inter(weight: FontWeight) = Font(R.font.inter_variable, weight,
        variationSettings = FontVariation.Settings(FontVariation.weight(weight.weight)))
    val FontFamily = FontFamily(
        inter(FontWeight.Normal),
        inter(FontWeight.Medium),
        inter(FontWeight(550)),
        inter(FontWeight.SemiBold),
        inter(FontWeight.Bold),
    )
    val Canvas = Color(0xFF0A1117)
    val Drawer = Color(0xFF102129)
    val Text = Color(0xFFF2F2EB)
    val Muted = Color(0xFFB3C0C2)
    val Teal get() = FerrexDesignTokens.Palette.SignalCyan
    val PlayAction = Color(0xFFB77A53)
    val DetailsAction = Color(0xFF1B343C)
    val Copper = PlayAction // Compatibility alias for the approved044 Play role.
}

@Composable
fun ModernBrowseTypography(enabled: Boolean = true, content: @Composable () -> Unit) {
    if (!enabled) { content(); return }
    val t = MaterialTheme.typography
    val f = ModernBrowseTheme.FontFamily
    MaterialTheme(typography = t.copy(
        displayLarge=t.displayLarge.copy(fontFamily=f), displayMedium=t.displayMedium.copy(fontFamily=f), displaySmall=t.displaySmall.copy(fontFamily=f),
        headlineLarge=t.headlineLarge.copy(fontFamily=f), headlineMedium=t.headlineMedium.copy(fontFamily=f), headlineSmall=t.headlineSmall.copy(fontFamily=f),
        titleLarge=t.titleLarge.copy(fontFamily=f), titleMedium=t.titleMedium.copy(fontFamily=f), titleSmall=t.titleSmall.copy(fontFamily=f),
        bodyLarge=t.bodyLarge.copy(fontFamily=f), bodyMedium=t.bodyMedium.copy(fontFamily=f), bodySmall=t.bodySmall.copy(fontFamily=f),
        labelLarge=t.labelLarge.copy(fontFamily=f), labelMedium=t.labelMedium.copy(fontFamily=f), labelSmall=t.labelSmall.copy(fontFamily=f),
    ), content=content)
}
