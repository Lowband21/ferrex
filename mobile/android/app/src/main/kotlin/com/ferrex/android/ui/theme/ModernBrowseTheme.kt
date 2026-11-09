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
import com.ferrex.android.ui.theme.generated.FerrexTokens as Tokens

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
    val Canvas = Color(Tokens.ColorBrowseCanvas)
    val Drawer = Color(Tokens.ColorBrowseDrawer)
    val Text = Color(Tokens.ColorBrowseText)
    val Muted = Color(Tokens.ColorBrowseMuted)
    val Teal get() = FerrexDesignTokens.Palette.SignalCyan
    val PlayAction = Color(Tokens.ColorBrowsePlayAction)
    val DetailsAction = Color(Tokens.ColorBrowseDetailsAction)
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
