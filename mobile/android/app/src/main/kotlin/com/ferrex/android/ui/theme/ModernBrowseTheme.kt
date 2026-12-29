package com.ferrex.android.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.ExperimentalTextApi
import com.ferrex.android.R

/** Shared approved Inter/teal identity in the colors of the [Look]; copper is reserved for explicit playback actions. */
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
    val Canvas get() = Look.colors[ColorToken.BrowseCanvas]
    val Drawer get() = Look.colors[ColorToken.BrowseDrawer]
    val Text get() = Look.colors[ColorToken.BrowseText]
    val Muted get() = Look.colors[ColorToken.BrowseMuted]
    val Teal get() = FerrexDesignTokens.Palette.SignalCyan
    val PlayAction get() = Look.colors[ColorToken.BrowsePlayAction]
    val OnPlayAction get() = Look.colors[ColorToken.BrowseOnPlayAction]
    val DetailsAction get() = Look.colors[ColorToken.BrowseDetailsAction]
    val Copper get() = PlayAction // Compatibility alias for the approved044 Play role.

    /** How much and how far: progress bars and sliders. [Teal] is for what is chosen, focused or a link. */
    val Progress get() = Look.colors[ColorToken.BrowseProgress]
    val Track get() = Look.colors[ColorToken.BrowseTrack]

    val Card get() = Look.colors[ColorToken.BrowseCard]
    val CardLine get() = Look.colors[ColorToken.BrowseCardLine]
    val BadgeLine get() = Look.colors[ColorToken.BrowseBadgeLine]
    val Panel get() = Look.colors[ColorToken.BrowsePanel]
    val Raised get() = Look.colors[ColorToken.BrowseRaised]
    val Line get() = Look.colors[ColorToken.BrowseLine]
    val Unseen get() = Look.colors[ColorToken.BrowseUnseen]
    val SignIn get() = Look.colors[ColorToken.BrowseSignIn]
    val Header get() = Look.colors[ColorToken.BrowseHeader]
    val HeaderCell get() = Look.colors[ColorToken.BrowseHeaderCell]
    val HeaderChosen get() = Look.colors[ColorToken.BrowseHeaderChosen]
    val HeaderContext get() = Look.colors[ColorToken.BrowseHeaderContext]
    val HeaderRule get() = Look.colors[ColorToken.BrowseHeaderRule]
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
